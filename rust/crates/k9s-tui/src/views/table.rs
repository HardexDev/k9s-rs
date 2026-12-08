//! Le tableau d'une ressource (`internal/ui/table.go`, `select_table.go`, `table_helper.go`,
//! `padding.go`) : filtre, tri, colonnes masquées, curseur, deltas et dessin.
//!
//! Deux `TableData` : `data`, le modèle (lignes et deltas depuis le dernier rendu), et `shown`,
//! la copie filtrée et triée qui est dessinée. `shown` est recalculée à chaque changement
//! (données, filtre, tri, colonnes), jamais au dessin : [`TableView::render`] reste `&self`.
//!
//! Écart voulu avec le Go : le curseur suit l'identifiant de la ligne d'un rafraîchissement à
//! l'autre (tview garde l'indice de ligne) ; si la ligne disparaît, il garde son indice.

use std::cell::Cell;
use std::collections::BTreeSet;

use k9s_kube::{Gvr, is_cluster_wide, known};
use k9s_render::{
    Align, ContainerRenderer, FilterOpts, Header, HeaderColumn, NativeRenderer, PodRenderer,
    Renderer, RowEvent, RowStyle, SortColumn, TableData, default_colorer,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Widget};

use super::deltas::{CellDelta, deltas};
use super::ns::{NsState, decorate};
use crate::theme::{Theme, color, named};

/// `descIndicator`.
const DESC_INDICATOR: &str = "↓";
/// `ascIndicator`.
const ASC_INDICATOR: &str = "↑";
/// `maxTruncate` : longueur maximale du filtre dans le titre.
const MAX_TRUNCATE: usize = 50;
/// `faultsFilter` de la vue des événements (`view/event.go`) : Ctrl-Z n'y garde que ces lignes.
pub const FAULTS_FILTER: &str = "Warning|Error";

/// Le colorer des lignes (`ColorerFunc` du renderer de la ressource).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colorer {
    /// `model1.DefaultColorer`.
    Default,
    /// Colorer des pods (statut).
    Pod,
    /// Colorer des conteneurs (état).
    Container,
    /// `render.Context` : le contexte courant (`(*)`) en évidence.
    Context,
    /// Le colorer d'un renderer natif (deployments, namespaces, volumes…).
    Native(NativeRenderer),
}

impl Colorer {
    fn style(self, ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
        match self {
            Self::Default => default_colorer(ns, h, re),
            Self::Pod => PodRenderer::default().color(ns, h, re),
            Self::Container => ContainerRenderer::default().color(ns, h, re),
            Self::Native(n) => n.color(ns, h, re),
            Self::Context => {
                let c = default_colorer(ns, h, re);
                let name = re.row.fields.first().map_or("", |f| f.trim());
                if name.contains('*') {
                    RowStyle::Highlight
                } else {
                    c
                }
            }
        }
    }
}

/// Le tableau.
#[derive(Debug, Clone)]
pub struct TableView {
    data: TableData,
    shown: TableData,
    sort: SortColumn,
    manual_sort: bool,
    selected_col: usize,
    wide: bool,
    toast: bool,
    has_metrics: bool,
    filter: String,
    colorer: Colorer,
    /// Décoration de la vue des namespaces (`Namespace.decorate`), appliquée à chaque refresh.
    ns_marks: Option<NsState>,
    cursor: usize,
    selected: Option<String>,
    /// Les objets marqués (`SelectTable.marks`).
    marks: BTreeSet<String>,
    /// Largeur de chaque colonne de l'en-tête (masquées comprises), avant expansion.
    widths: Vec<usize>,
    offset: Cell<usize>,
    page: Cell<usize>,
}

impl TableView {
    /// Tableau vide de `gvr` dans `ns`. Le colorer par défaut cède la place à celui du renderer
    /// natif de `gvr` s'il y en a un ; les événements sont triés par `LAST SEEN` décroissant
    /// (`NewEvent`).
    #[must_use]
    pub fn new(gvr: Gvr, ns: &str, colorer: Colorer) -> Self {
        let colorer = match (colorer, NativeRenderer::for_gvr(&gvr)) {
            (Colorer::Default, Some(n)) => Colorer::Native(n),
            (c, _) => c,
        };
        let sort = if gvr.is(known::EV) {
            SortColumn::new("LAST SEEN", false)
        } else {
            SortColumn::new("", true)
        };
        let mut data = TableData::new(gvr);
        data.reset(ns);
        Self {
            shown: data.clone(),
            data,
            sort,
            manual_sort: false,
            selected_col: 0,
            wide: false,
            toast: false,
            has_metrics: false,
            filter: String::new(),
            colorer,
            ns_marks: None,
            cursor: 0,
            selected: None,
            marks: BTreeSet::new(),
            widths: Vec::new(),
            offset: Cell::new(0),
            page: Cell::new(1),
        }
    }

    /// Le modèle, pour y rendre de nouvelles lignes ; appeler [`Self::refresh`] ensuite.
    pub const fn data_mut(&mut self) -> &mut TableData {
        &mut self.data
    }

    /// Le modèle.
    #[must_use]
    pub const fn data(&self) -> &TableData {
        &self.data
    }

    /// Les lignes affichées, filtrées et triées (`GetFilteredData`).
    #[must_use]
    pub const fn shown(&self) -> &TableData {
        &self.shown
    }

    /// Le namespace du modèle.
    #[must_use]
    pub fn namespace(&self) -> &str {
        self.data.namespace()
    }

    /// `ClusterWide` : tous les namespaces (colonne `NAMESPACE` affichée).
    #[must_use]
    pub fn cluster_wide(&self) -> bool {
        is_cluster_wide(self.data.namespace())
    }

    /// La colonne de tri courante.
    #[must_use]
    pub const fn sort_col(&self) -> &SortColumn {
        &self.sort
    }

    /// `SetSortCol`.
    pub fn set_sort_col(&mut self, name: &str, asc: bool) {
        self.sort = SortColumn::new(name, asc);
    }

    /// Le texte du filtre `/`.
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Colonnes « wide » affichées.
    #[must_use]
    pub const fn is_wide(&self) -> bool {
        self.wide
    }

    /// Seules les lignes en faute sont affichées.
    #[must_use]
    pub const fn is_toast(&self) -> bool {
        self.toast
    }

    /// Le serveur a des métriques : colonnes `MX` affichées.
    pub const fn set_has_metrics(&mut self, b: bool) {
        self.has_metrics = b;
    }

    /// L'indice du curseur dans les lignes affichées.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// L'indice de la colonne choisie au clavier (Shift-Gauche/Droite).
    #[must_use]
    pub const fn selected_column(&self) -> usize {
        self.selected_col
    }

    /// `GetSelectedItem` : l'identifiant de la ligne sous le curseur.
    #[must_use]
    pub fn selected_item(&self) -> Option<&str> {
        self.shown.row_at(self.cursor).map(|re| re.row.id.as_str())
    }

    /// `GetSelectedItems` : les objets marqués (triés ; Go les rend dans le désordre d'un
    /// ensemble), sinon celui du curseur.
    #[must_use]
    pub fn selected_items(&self) -> Vec<String> {
        if self.marks.is_empty() {
            return self
                .selected_item()
                .map(str::to_owned)
                .into_iter()
                .collect();
        }
        self.marks.iter().cloned().collect()
    }

    /// `IsMarked`.
    #[must_use]
    pub fn is_marked(&self, id: &str) -> bool {
        self.marks.contains(id)
    }

    /// `ToggleMark` (Espace).
    pub fn toggle_mark(&mut self) {
        let Some(sel) = self.selected_item().map(str::to_owned) else {
            return;
        };
        if !self.marks.remove(&sel) {
            self.marks.insert(sel);
        }
    }

    /// `SpanMark` (Ctrl-Espace) : marque de la marque précédente jusqu'au curseur ; sans marque
    /// avant, de la ligne après le curseur jusqu'à la marque suivante (le curseur reste non
    /// marqué, comme en Go).
    pub fn span_mark(&mut self) {
        let id = |i: usize| self.shown.row_at(i).map(|re| re.row.id.clone());
        let cur = self.cursor;
        let back = (0..cur)
            .rev()
            .find(|&i| id(i).is_some_and(|x| self.marks.contains(&x)));
        let (from, to) = match back {
            Some(p) => (p + 1, cur),
            None => {
                let Some(next) = (cur..self.shown.row_count())
                    .find(|&i| id(i).is_some_and(|x| self.marks.contains(&x)))
                else {
                    return;
                };
                (cur + 1, next)
            }
        };
        let ids: Vec<String> = (from..=to).filter_map(id).collect();
        self.marks.extend(ids);
    }

    /// `ClearMarks` (Ctrl-\, changement de namespace).
    pub fn clear_marks(&mut self) {
        self.marks.clear();
    }

    /// `DeleteMark`.
    pub fn delete_mark(&mut self, id: &str) {
        self.marks.remove(id);
    }

    /// `countHiddenMarks` : les marques que le filtre `/` cache.
    #[must_use]
    pub fn hidden_marks(&self, ids: &[String]) -> usize {
        if self.filter.is_empty() {
            return 0;
        }
        ids.iter()
            .filter(|id| self.shown.row_events().find_index(id).is_none())
            .count()
    }

    /// Nombre de lignes affichées.
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.shown.row_count()
    }

    /// `shouldExcludeColumn`. Pas de scanner d'images (ADR-007) : `VS` toujours masquée.
    #[must_use]
    pub fn excluded(&self, h: &HeaderColumn) -> bool {
        let a = &h.attrs;
        a.hide
            || (!self.wide && a.wide)
            || (h.name == "NAMESPACE" && !self.cluster_wide())
            || (a.mx && !self.has_metrics)
            || a.vs
    }

    fn visible_columns(&self) -> Vec<usize> {
        self.shown
            .header()
            .columns()
            .iter()
            .enumerate()
            .filter(|(_, h)| !self.excluded(h))
            .map(|(i, _)| i)
            .collect()
    }

    /// `Filter` : nouveau filtre, curseur sur la première ligne.
    pub fn set_filter(&mut self, f: &str) {
        f.clone_into(&mut self.filter);
        self.refresh();
        self.select_first();
    }

    /// `SetDecorateFn` de la vue des namespaces : marques à appliquer, puis refresh.
    pub fn set_ns_marks(&mut self, marks: Option<NsState>) {
        self.ns_marks = marks;
        self.refresh();
    }

    /// `Refresh` / `UpdateUI` : décore (vue des namespaces), refiltre, recalcule la colonne de
    /// tri, trie, et replace le curseur sur la ligne qu'il désignait.
    pub fn refresh(&mut self) {
        let decorated = self.ns_marks.as_ref().map(|m| {
            let mut d = self.data.clone();
            decorate(&mut d, m);
            d
        });
        let mut f = decorated
            .as_ref()
            .unwrap_or(&self.data)
            .filter(&FilterOpts {
                toast: self.toast,
                filter: self.filter.clone(),
                invert: false,
            });
        let old = self.sort.name.clone();
        self.sort = f.compute_sort_col(None, &self.sort, self.manual_sort);
        if old != self.sort.name {
            self.init_selected_column(&f);
        }
        f.sort(&self.sort);
        self.shown = f;
        self.compute_widths();
        self.restore_cursor();
    }

    fn restore_cursor(&mut self) {
        let n = self.shown.row_count();
        if let Some(i) = self
            .selected
            .as_deref()
            .and_then(|id| self.shown.row_events().find_index(id))
        {
            self.cursor = i;
        } else {
            self.cursor = self.cursor.min(n.saturating_sub(1));
        }
        self.selected = self.selected_item().map(str::to_owned);
    }

    /// `SelectFirstRow`.
    pub fn select_first(&mut self) {
        self.move_to(0);
    }

    fn move_to(&mut self, i: usize) {
        let n = self.shown.row_count();
        self.cursor = i.min(n.saturating_sub(1));
        self.selected = self.selected_item().map(str::to_owned);
    }

    /// Curseur vers le haut de `n` lignes.
    pub fn up(&mut self, n: usize) {
        self.move_to(self.cursor.saturating_sub(n));
    }

    /// Curseur vers le bas de `n` lignes.
    pub fn down(&mut self, n: usize) {
        self.move_to(self.cursor.saturating_add(n));
    }

    /// Page précédente (hauteur du dernier dessin).
    pub fn page_up(&mut self) {
        self.up(self.page.get().max(1));
    }

    /// Page suivante.
    pub fn page_down(&mut self) {
        self.down(self.page.get().max(1));
    }

    /// Dernière ligne.
    pub fn bottom(&mut self) {
        self.move_to(usize::MAX);
    }

    /// `ToggleWide`.
    pub fn toggle_wide(&mut self) {
        self.wide = !self.wide;
        self.refresh();
    }

    /// `ToggleToast`.
    ///
    /// Sur les événements, Ctrl-Z bascule plutôt le filtre [`FAULTS_FILTER`]
    /// (`Event.toggleFaults`) ; le flash du Go n'est pas porté.
    pub fn toggle_toast(&mut self) {
        if self.data.gvr().is(known::EV) {
            let f = if self.filter == FAULTS_FILTER {
                ""
            } else {
                FAULTS_FILTER
            };
            self.set_filter(f);
            return;
        }
        self.toast = !self.toast;
        self.refresh();
    }

    /// `SortColCmd` : trie sur `name` ; inverse le sens si c'est déjà la colonne de tri.
    pub fn sort_by(&mut self, name: &str, asc: bool) {
        let mut sc = self.sort.clone();
        sc.asc = !sc.asc;
        if sc.name != name {
            sc.asc = asc;
        }
        name.clone_into(&mut sc.name);
        self.sort = sc;
        self.manual_sort = true;
        let shown = self.shown.clone();
        self.init_selected_column(&shown);
        self.refresh();
    }

    /// `SortSelectedColumn` (Shift-O).
    pub fn sort_selected_column(&mut self) {
        let Some(name) = self
            .visible_columns()
            .get(self.selected_col)
            .and_then(|&i| self.shown.header().get(i))
            .map(|h| h.name.clone())
        else {
            return;
        };
        let asc = if self.sort.name == name {
            !self.sort.asc
        } else {
            true
        };
        self.set_sort_col(&name, asc);
        self.manual_sort = true;
        self.refresh();
    }

    /// `SelectNextColumn` / `SelectPrevColumn` : déplace la colonne choisie, en boucle.
    pub fn move_selected_column(&mut self, forward: bool) {
        let n = self.visible_columns().len();
        if n == 0 {
            return;
        }
        self.selected_col = if forward {
            if self.selected_col + 1 >= n {
                0
            } else {
                self.selected_col + 1
            }
        } else if self.selected_col == 0 {
            n - 1
        } else {
            self.selected_col - 1
        };
    }

    /// `initSelectedColumn` : la colonne choisie suit la colonne de tri.
    fn init_selected_column(&mut self, data: &TableData) {
        self.selected_col = data
            .header()
            .columns()
            .iter()
            .filter(|h| !self.excluded(h))
            .position(|h| h.name == self.sort.name)
            .unwrap_or(0);
    }

    /// `ComputeMaxColumns` puis largeur des cellules telles que tview les mesure.
    fn compute_widths(&mut self) {
        let h = self.shown.header();
        let mut pads: Vec<usize> = h
            .columns()
            .iter()
            .map(|c| {
                let w = text_width(&c.name);
                if c.name == self.sort.name { w + 2 } else { w }
            })
            .collect();
        let mut cells = vec![0_usize; pads.len()];
        for re in self.shown.rows() {
            for (i, f) in re.row.fields.iter().enumerate().take(pads.len()) {
                let w = text_width(f);
                pads[i] = pads[i].max(w + 1);
                let d = cell_delta(h, re, i).map_or(0, |_| 1);
                cells[i] = cells[i].max(w + d);
            }
        }
        self.widths = h
            .columns()
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let header = text_width(&c.name) + usize::from(c.name == self.sort.name);
                let pad = if c.attrs.align == Align::Left {
                    pads[i]
                } else {
                    0
                };
                pad.max(header).max(cells[i])
            })
            .collect();
    }

    /// Largeurs finales des colonnes visibles dans `width` cellules (expansion de tview : le
    /// reste est réparti également, une cellule de séparation entre colonnes).
    fn layout(&self, cols: &[usize], width: usize) -> Vec<usize> {
        let mut ww: Vec<usize> = cols
            .iter()
            .map(|&i| self.widths.get(i).copied().unwrap_or(0))
            .collect();
        let total: usize = ww.iter().map(|w| w + 1).sum();
        if total < width {
            let mut rest = width - total;
            let mut left = ww.len();
            for w in &mut ww {
                let e = rest / left.max(1);
                *w += e;
                rest -= e;
                left -= 1;
            }
        }
        ww
    }

    /// Dessine le tableau et son cadre. `title` vient du navigateur (`styleTitle`).
    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme, title: Line<'static>) {
        let k = &theme.styles.k9s;
        let tbl = &k.views.table;
        let bg = color(&tbl.bg_color);
        let block = Block::bordered()
            .border_style(
                Style::new()
                    .fg(color(&k.frame.border.focus_color))
                    .add_modifier(Modifier::BOLD),
            )
            .title(title)
            .title_alignment(Alignment::Center)
            .style(Style::new().bg(bg));
        let inner = crate::widgets::pad_x(block.inner(area));
        block.render(area, buf);
        if inner.height == 0 || inner.width == 0 {
            return;
        }
        let h = self.shown.header();
        if h.is_empty() {
            return;
        }
        let cols = self.visible_columns();
        let ww = self.layout(&cols, usize::from(inner.width));

        let hdr = &tbl.header;
        let hdr_style = Style::new()
            .fg(color(&hdr.fg_color))
            .bg(color(&hdr.bg_color));
        buf.set_style(Rect { height: 1, ..inner }, hdr_style);
        let mut x = usize::from(inner.x);
        let right = usize::from(inner.right());
        for (vis, (&c, &w)) in cols.iter().zip(&ww).enumerate() {
            if x >= right {
                break;
            }
            let Some(col) = h.get(c) else { continue };
            let name_fg = if vis == self.selected_col {
                &hdr.selected_sort_column_color
            } else {
                &hdr.fg_color
            };
            let mut spans = vec![Span::styled(col.name.clone(), hdr_style.fg(color(name_fg)))];
            if col.name == self.sort.name {
                let ind = if self.sort.asc {
                    ASC_INDICATOR
                } else {
                    DESC_INDICATOR
                };
                spans.push(Span::styled(
                    ind,
                    hdr_style
                        .fg(color(&hdr.sorter_color))
                        .add_modifier(Modifier::BOLD),
                ));
            }
            draw_cell(
                buf,
                x,
                inner.y,
                w.min(right - x),
                &Line::from(spans),
                col.attrs.align,
            );
            x += w + 1;
        }

        let rows = usize::from(inner.height) - 1;
        self.page.set(rows);
        let mut off = self.offset.get();
        if self.cursor < off {
            off = self.cursor;
        } else if rows > 0 && self.cursor >= off + rows {
            off = self.cursor + 1 - rows;
        }
        off = off.min(self.shown.row_count().saturating_sub(rows));
        self.offset.set(off);

        let ns = self.data.namespace();
        for (r, re) in self.shown.rows().enumerate().skip(off).take(rows) {
            let y = inner.y + 1 + u16::try_from(r - off).unwrap_or(u16::MAX);
            // `buildRow` : une ligne marquée prend `markColor`.
            let row_color = if self.marks.contains(&re.row.id) {
                color(&tbl.mark_color)
            } else {
                theme.row_color(self.colorer.style(ns, h, re))
            };
            let selected = r == self.cursor;
            let style = if selected {
                Style::new()
                    .fg(color(&tbl.cursor_fg_color))
                    .bg(row_color)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(row_color).bg(bg)
            };
            buf.set_style(
                Rect {
                    y,
                    height: 1,
                    ..inner
                },
                style,
            );
            let mut x = usize::from(inner.x);
            for (&c, &w) in cols.iter().zip(&ww) {
                if x >= right {
                    break;
                }
                let Some(col) = h.get(c) else { continue };
                let field = re.row.fields.get(c).map_or("", String::as_str);
                let mut spans = vec![Span::styled(field.to_owned(), style)];
                if let Some(d) = cell_delta(h, re, c) {
                    let ds = match d {
                        CellDelta::Up => style.fg(named("red")).add_modifier(Modifier::BOLD),
                        CellDelta::Down => style.fg(named("green")).add_modifier(Modifier::BOLD),
                        CellDelta::Changed => style,
                    };
                    spans.push(Span::styled(d.symbol(), ds));
                }
                draw_cell(
                    buf,
                    x,
                    y,
                    w.min(right - x),
                    &Line::from(spans),
                    col.attrs.align,
                );
                x += w + 1;
            }
        }
    }
}

/// Le delta d'une cellule : seulement pour une ligne mise à jour, hors colonnes de temps.
fn cell_delta(h: &Header, re: &RowEvent, c: usize) -> Option<CellDelta> {
    if re.deltas.is_blank() || h.is_time_col(c) {
        return None;
    }
    let old = re.deltas.get(c)?;
    deltas(old, re.row.fields.get(c).map_or("", String::as_str))
}

/// Largeur affichée d'un texte.
#[must_use]
pub fn text_width(s: &str) -> usize {
    Span::raw(s).width()
}

fn draw_cell(buf: &mut Buffer, x: usize, y: u16, w: usize, line: &Line<'_>, align: Align) {
    let lw = line.width();
    let x = match align {
        Align::Right => x + w.saturating_sub(lw),
        Align::Center => x + w.saturating_sub(lw) / 2,
        Align::Left => x,
    };
    let x = u16::try_from(x).unwrap_or(u16::MAX);
    let w = u16::try_from(w).unwrap_or(u16::MAX);
    buf.set_line(x, y, line, w);
}

/// `render.AsThousands` : `1234567` → `1,234,567`.
#[must_use]
pub fn as_thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `render.Truncate` : coupe à `width` colonnes avec `…`.
#[must_use]
pub fn truncate(s: &str, width: usize) -> String {
    if text_width(s) <= width {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = text_width(c.encode_utf8(&mut [0; 4]));
        if w + cw + 1 > width {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// Les morceaux du titre d'un tableau (`styleTitle`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Title {
    /// Ressource (`gvr.R()`).
    pub resource: String,
    /// Namespace ou chemin affiché entre parenthèses ; `None` pour `TitleFmt`.
    pub ns: Option<String>,
    /// Nombre de lignes.
    pub count: usize,
    /// Filtre affiché après le titre.
    pub filter: Option<String>,
}

impl Title {
    /// `SkinTitle(NSTitleFmt | TitleFmt)` puis `SearchFmt`.
    #[must_use]
    pub fn line(&self, theme: &Theme) -> Line<'static> {
        let t = &theme.styles.k9s.frame.title;
        let base = Style::new().fg(color(&t.fg_color)).bg(color(&t.bg_color));
        let bold = base.add_modifier(Modifier::BOLD);
        let mut ss = vec![
            Span::styled(" ", base),
            Span::styled(self.resource.clone(), bold),
        ];
        if let Some(ns) = &self.ns {
            ss.push(Span::styled("(", bold));
            ss.push(Span::styled(ns.clone(), bold.fg(color(&t.highlight_color))));
            ss.push(Span::styled(")", base));
        }
        ss.push(Span::styled("[", base));
        ss.push(Span::styled(
            as_thousands(self.count),
            bold.fg(color(&t.counter_color)),
        ));
        ss.push(Span::styled("]", base));
        ss.push(Span::styled(" ", base));
        if let Some(f) = &self.filter {
            ss.push(Span::styled("<", base));
            ss.push(Span::styled(
                format!("/{f}"),
                base.fg(color(&t.filter_color))
                    .add_modifier(Modifier::REVERSED),
            ));
            ss.push(Span::styled("> ", base));
        }
        Line::from(ss)
    }

    /// Le texte brut du titre (tests).
    #[must_use]
    pub fn text(&self) -> String {
        self.line(&Theme::stock())
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect()
    }
}

/// Filtre affiché dans le titre (`styleTitle`) : le sélecteur normalisé d'un filtre de labels,
/// sinon le sélecteur courant du modèle, sinon le texte ; tronqué à 50 colonnes.
#[must_use]
pub fn title_filter(filter: &str, model_labels: Option<&str>) -> Option<String> {
    let s = if k9s_render::is_label_selector(filter) {
        k9s_render::extract_label_selector(filter)
            .map_or_else(|_| filter.to_owned(), |s| s.to_string())
    } else if let Some(l) = model_labels.filter(|l| !l.is_empty()) {
        l.to_owned()
    } else {
        filter.to_owned()
    };
    (!s.is_empty()).then(|| truncate(&s, MAX_TRUNCATE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn milliers() {
        assert_eq!(as_thousands(0), "0");
        assert_eq!(as_thousands(999), "999");
        assert_eq!(as_thousands(1000), "1,000");
        assert_eq!(as_thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn titres() {
        let t = Title {
            resource: "pods".into(),
            ns: Some("default".into()),
            count: 3,
            filter: None,
        };
        assert_eq!(t.text(), " pods(default)[3] ");
        let t = Title {
            resource: "nodes".into(),
            ns: None,
            count: 1200,
            filter: Some("app=x".into()),
        };
        assert_eq!(t.text(), " nodes[1,200] </app=x> ");
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(title_filter("-l b=2,a=1", None).as_deref(), Some("a=1,b=2"));
        assert_eq!(title_filter("", Some("app=x")).as_deref(), Some("app=x"));
        assert_eq!(title_filter("", None), None);
    }
}
