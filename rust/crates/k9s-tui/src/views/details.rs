//! Les vues YAML et describe (`view/live_view.go`, `view/yaml.go`, `model/yaml.go`,
//! `model/describe.go`) : un texte en lecture seule, coloré comme du YAML, avec recherche `/`.
//!
//! Le texte vient d'une [`DetailSource`] que le binaire fournit (objet relu sur le serveur, ou
//! `kubectl describe`) : la vue demande, puis relit le résultat à chaque `Msg::Tick`.
//!
//! Touches portées : Échap/`q`, Ctrl-S (sauvegarde), `f` (plein écran), `r` (rafraîchissement
//! auto toutes les 5 s), `n`/`N` (correspondance suivante/précédente), `m` (managedFields, YAML
//! seulement), `/`, déplacements de tview. Le retour à la ligne est toujours actif, comme en Go.
//! `e` (`editCmd`) : `kubectl edit` de l'objet, hors lecture seule. `c` (`cpCmd`) : le texte
//! affiché part au presse-papier. Non porté : `x` (décodage des secrets).
//!
//! Écarts voulus avec le Go :
//! - la recherche s'applique à chaque frappe (Go : à la validation) ;
//! - une erreur de lecture part en flash et s'affiche telle quelle (Go : la vache de `cowTalk`
//!   pour describe, un simple log pour le YAML) ;
//! - le rafraîchissement auto relance une lecture 5 s après la précédente, sans backoff.

use std::cell::Cell;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use k9s_config::paths::{ensure_full_path, sanitize_file_name};
use k9s_kube::Gvr;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Widget};
use regex::Regex;
use unicode_width::UnicodeWidthChar;

use crate::action::{KeyAction, KeyActions, MenuHint};
use crate::flash::FlashLevel;
use crate::key::Key;
use crate::theme::{Theme, color};
use crate::view::{Effect, KeyOutcome, View};

/// `defaultReaderRefreshRate` : période du rafraîchissement auto.
pub const REFRESH: Duration = Duration::from_secs(5);

/// `keyValRX` : `\s` et `\w` de Go sont ASCII.
static KEY_VAL_RX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A([\t\n\x0C\r ]*)([0-9A-Za-z_\-./\t\n\x0C\r ]+):[\t\n\x0C\r ](.+)\z")
        .expect("keyValRX")
});
/// `keyRX`.
static KEY_RX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A([\t\n\x0C\r ]*)([0-9A-Za-z_\-./\t\n\x0C\r ]+):[\t\n\x0C\r ]*\z").expect("keyRX")
});

/// Ce que montre la vue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailKind {
    /// `y` : l'objet en YAML.
    Yaml,
    /// `d` : `kubectl describe`.
    Describe,
}

impl DetailKind {
    /// Le titre de la vue (`yamlAction`, `"Describe"`).
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Yaml => "YAML",
            Self::Describe => "Describe",
        }
    }
}

/// Une demande de texte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailRequest {
    /// YAML ou describe.
    pub kind: DetailKind,
    /// La ressource.
    pub gvr: Gvr,
    /// `ns/nom`, ou `-/nom` pour une ressource sans namespace.
    pub path: String,
    /// `Kind` de la ressource (discovery), pour un objet relu sans `kind`.
    pub kind_name: String,
    /// Garder les `managedFields` (YAML).
    pub managed: bool,
}

/// Ce que la vue lit de la config k9s à l'ouverture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetailSettings {
    /// `k9s.ui.defaultsToFullScreen`.
    pub full_screen: bool,
    /// `k9s.liveViewAutoRefresh`.
    pub auto_refresh: bool,
    /// Dossier des screen dumps du contexte (`ContextScreenDumpDir`).
    pub dumps_dir: String,
    /// Lecture seule (`Config.IsReadOnly`) : pas de `e`.
    pub read_only: bool,
}

/// Le texte, ou le message d'erreur à afficher.
pub type DetailResult = Result<String, String>;

/// Un résultat à venir, posé par la source (depuis n'importe quel thread).
#[derive(Debug, Clone, Default)]
pub struct Pending(Arc<Mutex<Option<DetailResult>>>);

impl Pending {
    /// Un résultat pas encore arrivé.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Un résultat déjà là.
    #[must_use]
    pub fn ready(r: DetailResult) -> Self {
        let p = Self::new();
        p.set(r);
        p
    }

    /// Pose le résultat.
    pub fn set(&self, r: DetailResult) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(r);
    }

    /// Prend le résultat s'il est arrivé.
    #[must_use]
    pub fn take(&self) -> Option<DetailResult> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// D'où vient le texte (fourni par le binaire, faux en test).
pub trait DetailSource {
    /// Lance la lecture ; le résultat arrive dans le [`Pending`] rendu.
    fn fetch(&self, req: &DetailRequest) -> Pending;
}

/// Une correspondance de la recherche : ses morceaux `(ligne, début, fin)` en octets.
pub type Region = Vec<(usize, usize, usize)>;

/// `YAML.filter` / `Describe.filter` : `rxFilter` (`(?i)motif`, une région par occurrence) ou
/// `-f motif` (flou, une région par ligne, par score décroissant). Regex invalide : rien.
#[must_use]
pub fn search(q: &str, lines: &[String]) -> Vec<Region> {
    if q.is_empty() {
        return Vec::new();
    }
    if let Some(f) = k9s_render::is_fuzzy_selector(q) {
        return k9s_render::fuzzy_find(f.trim(), lines)
            .into_iter()
            .map(|m| continuous_ranges(m.index, &lines[m.index], &m.matched_indexes))
            .collect();
    }
    let Ok(rx) = Regex::new(&format!("(?i){q}")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        for m in rx.find_iter(l) {
            out.push(if m.is_empty() {
                Vec::new()
            } else {
                vec![(i, m.start(), m.end())]
            });
        }
    }
    out
}

/// `dao.ContinuousRanges` : positions consécutives regroupées, fin étendue au caractère entier.
fn continuous_ranges(line: usize, text: &str, idx: &[usize]) -> Region {
    let end_of = |i: usize| i + text[i..].chars().next().map_or(1, char::len_utf8);
    let mut out: Region = Vec::new();
    for &i in idx {
        match out.last_mut() {
            Some(r) if r.2 == i => r.2 = end_of(i),
            _ => out.push((line, i, end_of(i))),
        }
    }
    out
}

/// Les styles du colorieur (`views.yaml` du skin, sur le fond de l'application).
#[derive(Debug, Clone, Copy)]
struct Palette {
    base: Style,
    key: Style,
    colon: Style,
    value: Style,
}

impl Palette {
    fn new(theme: &Theme) -> Self {
        let y = &theme.styles.k9s.views.yaml;
        let base = theme.base();
        Self {
            base,
            key: base.fg(color(&y.key_color)).add_modifier(Modifier::BOLD),
            colon: base.fg(color(&y.colon_color)),
            value: base.fg(color(&y.value_color)),
        }
    }
}

/// `colorizeYAML` d'une ligne : le texte affiché et ses morceaux stylés `(début, fin, style)`.
/// `first_hit` : début de la première région de recherche de la ligne. En Go, les balises de
/// région insérées avant le colorieur cassent ses regex : une région dans la clé (ou sur une
/// ligne « clé seule ») rend toute la ligne en couleur de valeur.
fn colorize(
    line: &str,
    first_hit: Option<usize>,
    p: Palette,
) -> (String, Vec<(usize, usize, Style)>) {
    if let Some(c) = KEY_VAL_RX.captures(line)
        && let (Some(k), Some(v)) = (c.get(2), c.get(3))
        && first_hit.is_none_or(|h| h >= v.start())
    {
        // `%s[key::b]%s[colon::-]: [val::]%s` : le séparateur devient une espace.
        let mut text = line.to_owned();
        text.replace_range(k.end() + 1..v.start(), " ");
        let segs = vec![
            (0, k.start(), p.base),
            (k.start(), k.end(), p.key),
            (k.end(), v.start(), p.colon),
            (v.start(), v.end(), p.value),
        ];
        return (text, segs);
    }
    if first_hit.is_none()
        && let Some(k) = KEY_RX.captures(line).and_then(|c| c.get(2))
    {
        // `%s[key::b]%s[colon::-]:` : les blancs après `:` disparaissent.
        let text = line[..=k.end()].to_owned();
        let segs = vec![
            (0, k.start(), p.base),
            (k.start(), k.end(), p.key),
            (k.end(), k.end() + 1, p.colon),
        ];
        return (text, segs);
    }
    (line.to_owned(), vec![(0, line.len(), p.value)])
}

/// Style d'une région surlignée par tview : fond et texte échangés ; sans fond, le texte passe
/// en noir (l'éclaircissement des couleurs claires de tview n'est pas porté).
fn swap(st: Style, base: Style) -> Style {
    let fg = st.fg.or(base.fg).unwrap_or(Color::Reset);
    let bg = match st.bg.or(base.bg) {
        Some(Color::Reset) | None => Color::Black,
        Some(c) => c,
    };
    st.fg(bg).bg(fg)
}

/// Une rangée à l'écran : ses caractères stylés.
type ScreenRow = Vec<(char, Style)>;

/// Les actions clavier de la vue (`LiveView.bindKeys`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Filter,
    Back,
    Save,
    FullScreen,
    AutoRefresh,
    Next,
    Prev,
    Managed,
    Edit,
    Copy,
}

fn detail_actions(kind: DetailKind, read_only: bool) -> KeyActions<Act> {
    let mut aa: KeyActions<Act> = [
        (Key::Enter, KeyAction::shared("Filter", Act::Filter, false)),
        (Key::Esc, KeyAction::new("Back", Act::Back, false)),
        (Key::Char('q'), KeyAction::new("Back", Act::Back, false)),
        (Key::Ctrl('s'), KeyAction::new("Save", Act::Save, false)),
        (Key::Char('c'), KeyAction::new("Copy", Act::Copy, true)),
        (
            Key::Char('f'),
            KeyAction::new("Toggle FullScreen", Act::FullScreen, true),
        ),
        (
            Key::Char('r'),
            KeyAction::new("Toggle Auto-Refresh", Act::AutoRefresh, true),
        ),
        (
            Key::Char('n'),
            KeyAction::new("Next Match", Act::Next, true),
        ),
        (
            Key::Char('N'),
            KeyAction::new("Prev Match", Act::Prev, true),
        ),
    ]
    .into_iter()
    .collect();
    // `live_view.go:160` : `e` hors lecture seule.
    if !read_only {
        aa.add(Key::Char('e'), KeyAction::new("Edit", Act::Edit, true));
    }
    if kind == DetailKind::Yaml {
        aa.add(
            Key::Char('m'),
            KeyAction::new("Toggle ManagedFields", Act::Managed, true),
        );
    }
    aa
}

/// La vue YAML ou describe.
pub struct DetailsView {
    source: Rc<dyn DetailSource>,
    req: DetailRequest,
    settings: DetailSettings,
    actions: KeyActions<Act>,
    lines: Vec<String>,
    error: Option<String>,
    filter: String,
    regions: Vec<Region>,
    current: usize,
    full_screen: bool,
    auto_refresh: bool,
    pending: Option<Pending>,
    next_refresh: Option<Instant>,
    /// Première rangée affichée (avec retour à la ligne).
    top: Cell<usize>,
    /// Rangées visibles au dernier rendu, pour le défilement par page.
    height: Cell<usize>,
    /// `ScrollToHighlight` au prochain rendu.
    reveal: Cell<bool>,
}

impl std::fmt::Debug for DetailsView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DetailsView")
            .field("req", &self.req)
            .finish_non_exhaustive()
    }
}

impl DetailsView {
    /// `NewLiveView` + `Init`.
    #[must_use]
    pub fn new(req: DetailRequest, settings: DetailSettings, source: Rc<dyn DetailSource>) -> Self {
        Self {
            actions: detail_actions(req.kind, settings.read_only),
            full_screen: settings.full_screen,
            auto_refresh: settings.auto_refresh,
            source,
            req,
            settings,
            lines: Vec::new(),
            error: None,
            filter: String::new(),
            regions: Vec::new(),
            current: 0,
            pending: None,
            next_refresh: None,
            top: Cell::new(0),
            height: Cell::new(24),
            reveal: Cell::new(false),
        }
    }

    /// La demande courante.
    #[must_use]
    pub const fn request(&self) -> &DetailRequest {
        &self.req
    }

    /// Les lignes du texte reçu.
    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Nombre de correspondances, et l'indice de la courante.
    #[must_use]
    pub fn matches(&self) -> (usize, usize) {
        (self.regions.len(), self.current)
    }

    /// Première rangée affichée.
    #[must_use]
    pub fn top(&self) -> usize {
        self.top.get()
    }

    /// Lance une lecture, sauf si une est en cours (`inUpdate`).
    fn fetch(&mut self) {
        if self.pending.is_none() {
            self.pending = Some(self.source.fetch(&self.req));
        }
    }

    /// `ResourceChanged` : nouveau texte (seulement s'il a changé, comme `reconcile`).
    fn set_text(&mut self, text: &str) {
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        self.error = None;
        if lines == self.lines {
            return;
        }
        if self.lines.is_empty() {
            self.top.set(0);
        }
        self.lines = lines;
        self.research();
    }

    /// Recherche relancée : première correspondance surlignée et montrée.
    fn research(&mut self) {
        self.regions = search(&self.filter, &self.lines);
        self.current = 0;
        self.reveal.set(!self.regions.is_empty());
    }

    /// Le titre (`updateTitle`).
    #[must_use]
    pub fn title_line(&self, theme: &Theme) -> Line<'static> {
        let t = &theme.styles.k9s.frame.title;
        let base = Style::new().fg(color(&t.fg_color)).bg(color(&t.bg_color));
        let bold = base.add_modifier(Modifier::BOLD);
        let mut ss = vec![
            Span::styled(format!(" {}(", self.req.kind.title()), bold),
            Span::styled(self.req.path.clone(), bold.fg(color(&t.highlight_color))),
            Span::styled(")", base),
            Span::styled(" ", base),
        ];
        if !self.filter.is_empty() {
            let mut q = format!("/{}", self.filter);
            if !self.regions.is_empty() {
                q.push_str(&format!("[{}:{}]", self.current + 1, self.regions.len()));
            }
            ss.push(Span::styled("<", base));
            ss.push(Span::styled(
                q,
                base.fg(color(&t.filter_color))
                    .add_modifier(Modifier::REVERSED),
            ));
            ss.push(Span::styled("> ", base));
        }
        Line::from(ss)
    }

    /// Le texte affiché, tel qu'il est sauvé (`GetText(true)`).
    #[must_use]
    pub fn text(&self) -> String {
        let p = Palette {
            base: Style::new(),
            key: Style::new(),
            colon: Style::new(),
            value: Style::new(),
        };
        let mut hits = vec![None; self.lines.len()];
        for &(l, s, _) in self.regions.iter().flatten() {
            hits[l] = Some(hits[l].map_or(s, |h: usize| h.min(s)));
        }
        let out: Vec<String> = self
            .lines
            .iter()
            .zip(hits)
            .map(|(l, h)| colorize(l, h, p).0)
            .collect();
        out.join("\n")
    }

    /// `saveCmd` : `<path avec le premier / en ->--<titre>--<unix>.yaml` dans les screen dumps.
    fn save(&self) -> Effect {
        let name = format!(
            "{}--{}",
            self.req.path.replacen('/', "-", 1),
            self.req.kind.title().to_lowercase()
        );
        match self.save_to(&self.settings.dumps_dir, &name) {
            Ok(()) => Effect::Flash(
                FlashLevel::Info,
                format!("File {name:?} saved successfully!"),
            ),
            Err(e) => Effect::Flash(FlashLevel::Err, e.to_string()),
        }
    }

    fn save_to(&self, dir: &str, name: &str) -> std::io::Result<()> {
        ensure_full_path(dir, 0o744)?;
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let file = format!("{}--{secs}.yaml", sanitize_file_name(name));
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(Path::new(dir).join(file))?;
        f.write_all(self.text().as_bytes())
    }

    fn act(&mut self, a: Act) -> KeyOutcome {
        let fx = match a {
            Act::Filter => Vec::new(),
            Act::Back => vec![Effect::Pop],
            Act::Save => vec![self.save()],
            Act::FullScreen => {
                self.full_screen = !self.full_screen;
                Vec::new()
            }
            Act::AutoRefresh => {
                self.auto_refresh = !self.auto_refresh;
                self.next_refresh = None;
                let state = if self.auto_refresh {
                    "enabled"
                } else {
                    "disabled"
                };
                vec![Effect::Flash(
                    FlashLevel::Info,
                    format!("Auto-refresh is {state}"),
                )]
            }
            Act::Next | Act::Prev => {
                if self.filter.is_empty() {
                    return KeyOutcome::Ignored;
                }
                let n = self.regions.len();
                if n > 0 {
                    self.current = if a == Act::Next {
                        (self.current + 1) % n
                    } else {
                        (self.current + n - 1) % n
                    };
                    self.reveal.set(true);
                }
                Vec::new()
            }
            // `cpCmd` (`helpers.go:54`) : le texte affiché.
            Act::Copy => vec![Effect::Cmd(crate::app::Cmd::Copy(
                self.text(),
                "Content copied to clipboard...".to_owned(),
            ))],
            Act::Edit => vec![Effect::Cmd(crate::app::Cmd::Edit(
                self.req.gvr.clone(),
                self.req.path.clone(),
            ))],
            Act::Managed => {
                self.req.managed = !self.req.managed;
                // Une lecture en cours porte l'ancienne option : on relance.
                self.pending = None;
                self.fetch();
                vec![Effect::Flash(
                    FlashLevel::Info,
                    "toggled managed fields".to_owned(),
                )]
            }
        };
        KeyOutcome::Handled(fx)
    }

    /// Les déplacements du `TextView` de tview.
    fn navigate(&self, key: Key) -> bool {
        let page = self.height.get();
        let top = self.top.get();
        let to = match key {
            Key::Char('g') | Key::Home => 0,
            Key::Char('G') | Key::End => usize::MAX,
            Key::Char('j') | Key::Down => top.saturating_add(1),
            Key::Char('k') | Key::Up => top.saturating_sub(1),
            Key::PgDn | Key::Ctrl('f') => top.saturating_add(page),
            Key::PgUp | Key::Ctrl('b') => top.saturating_sub(page),
            Key::Ctrl('d') => top.saturating_add(page / 2),
            Key::Ctrl('u') => top.saturating_sub(page / 2),
            _ => return false,
        };
        self.top.set(to);
        self.reveal.set(false);
        true
    }

    /// Les rangées à l'écran (retour à la ligne par caractère, comme tview) et celles de la
    /// région courante.
    fn rows(&self, cols: usize, p: Palette) -> (Vec<ScreenRow>, Option<(usize, usize)>) {
        let mut hits: Vec<Vec<(usize, usize, bool)>> = vec![Vec::new(); self.lines.len()];
        for (i, r) in self.regions.iter().enumerate() {
            for &(l, s, e) in r {
                hits[l].push((s, e, i == self.current));
            }
        }
        let mut rows = Vec::new();
        let mut span: Option<(usize, usize)> = None;
        for (line, hh) in self.lines.iter().zip(&hits) {
            let first = hh.iter().map(|h| h.0).min();
            let (text, segs) = colorize(line, first, p);
            let mut row: ScreenRow = Vec::new();
            let mut x = 0;
            for (b, ch) in text.char_indices() {
                let Some(w) = ch.width() else { continue };
                if x + w > cols && !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                    x = 0;
                }
                let st = segs
                    .iter()
                    .find(|s| b >= s.0 && b < s.1)
                    .map_or(p.value, |s| s.2);
                let cur = hh.iter().any(|&(s, e, c)| c && b >= s && b < e);
                if cur {
                    let r = rows.len();
                    span = Some(span.map_or((r, r), |(a, z)| (a.min(r), z.max(r))));
                }
                row.push((ch, if cur { swap(st, p.base) } else { st }));
                x += w;
            }
            rows.push(row);
        }
        (rows, span)
    }
}

impl View for DetailsView {
    fn name(&self) -> &str {
        self.req.kind.title()
    }

    fn title(&self) -> String {
        self.title_line(&Theme::stock())
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect()
    }

    fn hints(&self) -> Vec<MenuHint> {
        self.actions.hints()
    }

    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let p = Palette::new(theme);
        let inner = if self.full_screen {
            buf.set_style(area, p.base);
            area
        } else {
            let k = &theme.styles.k9s;
            let block = Block::bordered()
                .border_style(
                    Style::new()
                        .fg(color(&k.frame.border.focus_color))
                        .add_modifier(Modifier::BOLD),
                )
                .title(self.title_line(theme))
                .title_alignment(Alignment::Center)
                .style(p.base);
            let inner = block.inner(area);
            block.render(area, buf);
            crate::widgets::pad_x(inner)
        };
        let (cols, height) = (usize::from(inner.width), usize::from(inner.height));
        self.height.set(height.max(1));
        if cols == 0 || height == 0 {
            return;
        }
        if self.lines.is_empty()
            && let Some(e) = &self.error
        {
            for (y, l) in e.lines().take(height).enumerate() {
                let y = inner.y + u16::try_from(y).unwrap_or(u16::MAX);
                buf.set_stringn(inner.x, y, l, cols, p.base.fg(Color::Red));
            }
            return;
        }
        let (rows, span) = self.rows(cols, p);
        let mut top = self.top.get();
        if self.reveal.replace(false)
            && let Some((from, to)) = span
        {
            // tview centre la région si elle tient, sinon la montre en haut.
            top = if to - from + 1 < height {
                (from + to).saturating_sub(height) / 2
            } else {
                from
            };
        }
        top = top.min(rows.len().saturating_sub(height));
        self.top.set(top);
        for (y, row) in rows.iter().skip(top).take(height).enumerate() {
            let mut x = 0;
            for &(ch, st) in row {
                let w = ch.width().unwrap_or(0);
                let (Ok(px), Ok(py)) = (u16::try_from(x), u16::try_from(y)) else {
                    break;
                };
                if let Some(c) = buf.cell_mut(Position::new(inner.x + px, inner.y + py)) {
                    c.set_char(ch).set_style(st);
                }
                x += w;
            }
        }
    }

    fn handle_key(&mut self, key: Key) -> KeyOutcome {
        if let Some(a) = self.actions.get(key).map(|a| a.action) {
            return self.act(a);
        }
        if self.navigate(key) {
            return KeyOutcome::handled();
        }
        KeyOutcome::Ignored
    }

    fn filterable(&self) -> bool {
        true
    }

    fn set_filter(&mut self, filter: &str) {
        if filter != self.filter {
            filter.clone_into(&mut self.filter);
            self.research();
        }
    }

    fn start(&mut self) {
        self.fetch();
    }

    fn tick(&mut self, now: Instant) -> Vec<Effect> {
        let mut fx = Vec::new();
        if let Some(r) = self.pending.as_ref().and_then(Pending::take) {
            self.pending = None;
            self.next_refresh = Some(now + REFRESH);
            match r {
                Ok(text) => self.set_text(&text),
                Err(e) => {
                    self.error = Some(e.clone());
                    fx.push(Effect::Flash(FlashLevel::Err, e));
                }
            }
        }
        if self.auto_refresh
            && self.pending.is_none()
            && self.next_refresh.is_some_and(|t| now >= t)
        {
            self.fetch();
        }
        fx
    }

    fn full_screen(&self) -> bool {
        self.full_screen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors(line: &str, hit: Option<usize>) -> (String, Vec<&'static str>) {
        let p = Palette {
            base: Style::new(),
            key: Style::new().fg(Color::Blue),
            colon: Style::new().fg(Color::White),
            value: Style::new().fg(Color::Yellow),
        };
        let (text, segs) = colorize(line, hit, p);
        let names = segs
            .iter()
            .filter(|s| s.0 < s.1)
            .map(|s| match s.2.fg {
                Some(Color::Blue) => "key",
                Some(Color::White) => "colon",
                Some(Color::Yellow) => "val",
                _ => "base",
            })
            .collect();
        (text, names)
    }

    /// Les cas de `TestYaml` (view/yaml_test.go).
    #[test]
    fn colorieur_comme_go() {
        assert_eq!(colors("api: fred", None).1, ["key", "colon", "val"]);
        assert_eq!(
            colors("\t\t   version: v1", None).1,
            ["base", "key", "colon", "val"]
        );
        assert_eq!(colors("api:", None), ("api:".into(), vec!["key", "colon"]));
        assert_eq!(colors("api:\t", None).0, "api:", "blancs finaux ôtés");
        assert_eq!(
            colors("api:   ", None).0,
            "api:   ",
            "valeur faite de blancs"
        );
        assert_eq!(colors("      fred:blee", None).1, ["val"]);
        assert_eq!(colors("fred blee: blee", None).1, ["key", "colon", "val"]);
        assert_eq!(
            colors("Node-Selectors:  <none>", None).0,
            "Node-Selectors:  <none>"
        );
        assert_eq!(
            colors("certmanager.k8s.io/cluster-issuer: x", None).1,
            ["key", "colon", "val"]
        );
        assert_eq!(
            colors(
                "Message: Pod The node was low on resource: [DiskPressure].",
                None
            )
            .1,
            ["key", "colon", "val"]
        );
        assert_eq!(colors("a:\tb", None).0, "a: b", "séparateur réécrit");
        // Une région dans la clé casse la regex de Go ; dans la valeur, non.
        assert_eq!(colors("api: fred", Some(0)).1, ["val"]);
        assert_eq!(colors("api: fred", Some(5)).1, ["key", "colon", "val"]);
        assert_eq!(colors("api:", Some(1)).1, ["val"]);
    }

    #[test]
    fn recherche_regex_et_floue() {
        let lines: Vec<String> = ["name: fred", "fred: Fred", "x"].map(String::from).to_vec();
        assert_eq!(
            search("fred", &lines),
            [vec![(0, 6, 10)], vec![(1, 0, 4)], vec![(1, 6, 10)]]
        );
        assert!(search("a(", &lines).is_empty(), "regex invalide");
        let f = search("-f nf", &lines);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0], [(0, 0, 1), (0, 6, 7)]);
    }
}
