//! Les données d'un tableau : en-tête, lignes et leurs événements (`model1/table_data.go`).
//!
//! Le Go protège la structure par un mutex et partage les lignes entre la table et sa vue filtrée ;
//! ici la table s'emprunte (`&mut`) et [`TableData::filter`] renvoie une copie.
//!
//! Non porté, faute d'appelant hors de `model1` en Go : `Labelize`, `Diff`.

use std::collections::HashSet;

use jiff::Timestamp;
use k9s_config::views::ViewSetting;
use k9s_kube::{Gvr, Table, is_all_namespaces};
use regex::Regex;

use crate::delta::DeltaRow;
use crate::filter::{is_fuzzy_selector, is_inverse_selector, is_label_selector};
use crate::fuzzy;
use crate::header::{AGE_COL, Header, HeaderColumn};
use crate::renderer::Renderer;
use crate::row::Row;
use crate::row_event::{ResEvent, RowEvent, RowEvents};
use crate::table::TableRenderer;
use crate::{Error, Result};

/// Séparateur des cellules jointes pour le filtre regex.
const SPACER: &str = " ";

/// Colonne de tri (`SortColumn`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SortColumn {
    /// Nom de la colonne ; vide = pas de tri.
    pub name: String,
    /// Croissant.
    pub asc: bool,
}

impl SortColumn {
    /// Une colonne de tri.
    #[must_use]
    pub fn new(name: impl Into<String>, asc: bool) -> Self {
        Self {
            name: name.into(),
            asc,
        }
    }

    /// `IsSet`.
    #[must_use]
    pub fn is_set(&self) -> bool {
        !self.name.is_empty()
    }
}

/// Options de filtrage (`FilterOpts`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterOpts {
    /// Ne garder que les lignes invalides (colonne `VALID` non vide).
    pub toast: bool,
    /// Le texte de la barre `/`.
    pub filter: String,
    /// Inutilisé par le Go (l'inversion vient du `!` de tête) ; gardé pour la parité d'API.
    pub invert: bool,
}

/// Un tableau de ressources (`TableData`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableData {
    header: Header,
    row_events: RowEvents,
    namespace: String,
    gvr: Gvr,
}

impl TableData {
    /// `NewTableData` : un tableau vide.
    #[must_use]
    pub fn new(gvr: Gvr) -> Self {
        Self {
            header: Header::default(),
            row_events: RowEvents::new(),
            namespace: String::new(),
            gvr,
        }
    }

    /// `NewTableDataFull`.
    #[must_use]
    pub fn with(gvr: Gvr, ns: &str, header: Header, row_events: RowEvents) -> Self {
        Self {
            header,
            row_events,
            namespace: ns.to_owned(),
            gvr,
        }
    }

    /// La ressource.
    #[must_use]
    pub fn gvr(&self) -> &Gvr {
        &self.gvr
    }

    /// `AddRow`.
    pub fn add_row(&mut self, re: RowEvent) {
        self.row_events.add(re);
    }

    /// `SetRow`.
    pub fn set_row(&mut self, idx: usize, re: RowEvent) {
        self.row_events.set(idx, re);
    }

    /// `FindRow`.
    #[must_use]
    pub fn find_row(&self, id: &str) -> Option<&RowEvent> {
        self.row_events.get(id)
    }

    /// `RowAt`.
    #[must_use]
    pub fn row_at(&self, idx: usize) -> Option<&RowEvent> {
        self.row_events.at(idx)
    }

    /// Les lignes dans l'ordre (`RowsRange`).
    pub fn rows(&self) -> std::slice::Iter<'_, RowEvent> {
        self.row_events.iter()
    }

    /// `Sort` : trie selon la colonne `sc` ; colonne inconnue, rien ne bouge.
    pub fn sort(&mut self, sc: &SortColumn) {
        let Some((col, idx)) = self.head_col(&sc.name, true) else {
            return;
        };
        let (time, mx, capacity) = (col.attrs.time, col.attrs.mx, col.attrs.capacity);
        self.row_events.sort(
            &self.namespace,
            idx,
            time,
            mx,
            capacity,
            sc.name == AGE_COL,
            sc.asc,
        );
    }

    /// `Header`.
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// `HeaderCount`.
    #[must_use]
    pub fn header_count(&self) -> usize {
        self.header.len()
    }

    /// `HeadCol` : la colonne `name` et son indice.
    #[must_use]
    pub fn head_col(&self, name: &str, wide: bool) -> Option<(&HeaderColumn, usize)> {
        let i = self.header.index_of(name, wide)?;
        Some((&self.header.0[i], i))
    }

    /// `Filter` : une copie filtrée. Ordre des étapes du Go : toast, puis rien pour un sélecteur de
    /// labels (déjà appliqué aux objets), puis flou (`-f`, sur les identifiants, trié par score),
    /// sinon regex insensible à la casse sur les cellules visibles. Une regex invalide ne filtre
    /// rien.
    #[must_use]
    pub fn filter(&self, f: &FilterOpts) -> Self {
        let mut td = self.clone();
        if f.toast {
            td.row_events = self.filter_toast();
        }
        if f.filter.is_empty() || is_label_selector(&f.filter) {
            return td;
        }
        if let Some(q) = is_fuzzy_selector(&f.filter) {
            td.row_events = td.fuzzy_filter(q);
            return td;
        }
        match td.rx_filter(&f.filter, is_inverse_selector(&f.filter)) {
            Ok(rr) => td.row_events = rr,
            Err(e) => tracing::error!(error = %e, "RX filter failed"),
        }
        td
    }

    fn rx_filter(&self, q: &str, inverse: bool) -> std::result::Result<RowEvents, regex::Error> {
        if q.contains(' ') {
            return Ok(self.row_events.clone());
        }
        let q = if inverse { &q[1..] } else { q };
        let rx = Regex::new(&format!("(?i)({q})"))?;
        let vidx = self.header.filter_col_indices(&self.namespace, true);
        let mut rr = RowEvents::new();
        for re in &self.row_events {
            let ff: Vec<&str> = re
                .row
                .fields
                .iter()
                .enumerate()
                .filter(|(i, _)| vidx.contains(i))
                .map(|(_, f)| f.as_str())
                .collect();
            if rx.is_match(&ff.join(SPACER)) != inverse {
                rr.add(re.clone());
            }
        }
        Ok(rr)
    }

    fn fuzzy_filter(&self, q: &str) -> RowEvents {
        let q = q.trim();
        let ids: Vec<&str> = self
            .row_events
            .iter()
            .map(|re| re.row.id.as_str())
            .collect();
        let mut rr = RowEvents::new();
        for m in fuzzy::find(q, &ids) {
            if let Some(re) = self.row_events.at(m.index) {
                rr.add(re.clone());
            }
        }
        rr
    }

    fn filter_toast(&self) -> RowEvents {
        let mut rr = RowEvents::new();
        let Some(idx) = self.header.index_of("VALID", true) else {
            return rr;
        };
        for re in &self.row_events {
            if re.row.fields.get(idx).is_some_and(|v| !v.is_empty()) {
                rr.add(re.clone());
            }
        }
        rr
    }

    /// `GetNamespace`.
    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// `Reset` : change de namespace et vide le tableau.
    pub fn reset(&mut self, ns: &str) {
        ns.clone_into(&mut self.namespace);
        self.clear();
    }

    /// `Render` pour un renderer d'objets : rend chaque objet, met à jour les lignes puis l'en-tête.
    ///
    /// # Errors
    /// Le premier objet qui ne se rend pas (rien n'est mis à jour), ou aucun en-tête.
    pub fn render<'a, R: Renderer>(
        &mut self,
        r: &R,
        objects: impl IntoIterator<Item = R::Input<'a>>,
        now: Timestamp,
    ) -> Result<()> {
        let rows = objects
            .into_iter()
            .map(|o| r.render(o, &self.namespace, now))
            .collect::<Result<Vec<_>>>()?;
        self.finish_render(rows, r.header(&self.namespace))
    }

    /// `Render` pour une Table côté serveur (`GenericHydrate`) : `namespaced` dit si la ressource
    /// est namespacée (colonne `Namespace` ajoutée en tête, comme `dao.decodeTable`).
    ///
    /// # Errors
    /// Aucun en-tête.
    pub fn render_table(
        &mut self,
        r: &mut TableRenderer,
        table: &Table,
        namespaced: bool,
    ) -> Result<()> {
        r.set_table(table, namespaced);
        let rows = table
            .rows
            .iter()
            .map(|row| r.render_row(row, &self.namespace))
            .collect();
        self.finish_render(rows, r.header())
    }

    fn finish_render(&mut self, rows: Vec<Row>, header: Header) -> Result<()> {
        self.update(rows);
        self.header = header;
        if self.header.is_empty() {
            return Err(Error::NoData(self.gvr.to_string()));
        }
        Ok(())
    }

    /// `Empty`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.row_events.is_empty()
    }

    /// `SetRowEvents`.
    pub fn set_row_events(&mut self, re: RowEvents) {
        self.row_events = re;
    }

    /// `GetRowEvents`.
    #[must_use]
    pub fn row_events(&self) -> &RowEvents {
        &self.row_events
    }

    /// `RowCount`.
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.row_events.len()
    }

    /// `IndexOfHeader` : hors colonnes « wide ».
    #[must_use]
    pub fn index_of_header(&self, h: &str) -> Option<usize> {
        self.header.index_of(h, false)
    }

    /// `ComputeSortCol` : la colonne de tri à appliquer, d'après les réglages de vue, la colonne
    /// courante et le fait qu'elle a été choisie à la main.
    #[must_use]
    pub fn compute_sort_col(
        &self,
        vs: Option<&ViewSetting>,
        sc: &SortColumn,
        manual: bool,
    ) -> SortColumn {
        let vs = vs.filter(|v| !v.is_blank());
        let Some(vs) = vs else {
            if sc.is_set() {
                return sc.clone();
            }
            return self.default_sort_col().unwrap_or_else(|| sc.clone());
        };
        if manual && sc.is_set() {
            return sc.clone();
        }
        match vs.sort_col() {
            Ok((name, asc)) => SortColumn::new(name, asc),
            Err(_) => sc.clone(),
        }
    }

    /// `sortCol` appelé avec des réglages vides : `NAMESPACE` puis `NAME` en vue « tous les
    /// namespaces », sinon `NAME` puis la première colonne ; toujours croissant.
    fn default_sort_col(&self) -> Option<SortColumn> {
        let first = self.header.0.first()?;
        let has = |n: &str| self.header.index_of(n, false).is_some();
        // Le Go cherche d'abord le tri des réglages (vides ici) : une colonne au nom vide.
        if has("") {
            return Some(SortColumn::new("", false));
        }
        let name = if is_all_namespaces(&self.namespace) {
            if has("NAMESPACE") {
                "NAMESPACE"
            } else if has("NAME") {
                "NAME"
            } else {
                ""
            }
        } else if has("NAME") {
            "NAME"
        } else {
            first.name.as_str()
        };
        Some(SortColumn::new(name, true))
    }

    /// `Clear` : vide l'en-tête et les lignes.
    pub fn clear(&mut self) {
        self.header = Header::default();
        self.row_events.clear();
    }

    /// `ColumnNames`.
    #[must_use]
    pub fn column_names(&self, wide: bool) -> Vec<String> {
        self.header.column_names(wide)
    }

    /// `SetHeader`.
    pub fn set_header(&mut self, ns: &str, h: Header) {
        ns.clone_into(&mut self.namespace);
        self.header = h;
    }

    /// `Update` : remplace les lignes par `rows` en calculant les événements. Tableau vide : tout
    /// est ajouté. Sinon une ligne connue est inchangée ou mise à jour (avec ses deltas), une
    /// nouvelle est ajoutée à la fin, et les lignes absentes de `rows` sont retirées.
    pub fn update(&mut self, rows: Vec<Row>) {
        let empty = self.is_empty();
        let mut keys: HashSet<String> = HashSet::with_capacity(rows.len());
        for row in rows {
            keys.insert(row.id.clone());
            if empty {
                self.row_events.add(RowEvent::new(ResEvent::Add, row));
                continue;
            }
            if let Some(index) = self.row_events.find_index(&row.id) {
                let Some(ev) = self.row_events.at(index) else {
                    continue;
                };
                let delta = DeltaRow::new(&ev.row, &row, &self.header);
                let re = if delta.is_blank() {
                    RowEvent::new(ResEvent::Unchanged, row)
                } else {
                    RowEvent::with_deltas(row, delta)
                };
                self.row_events.set(index, re);
                continue;
            }
            self.row_events.add(RowEvent::new(ResEvent::Add, row));
        }
        if !empty {
            self.delete(&keys);
        }
    }

    /// `Delete` : retire les lignes dont l'identifiant n'est pas dans `keys`.
    pub fn delete(&mut self, keys: &HashSet<String>) {
        let victims: Vec<String> = self
            .row_events
            .iter()
            .filter(|e| !keys.contains(&e.row.id))
            .map(|e| e.row.id.clone())
            .collect();
        self.row_events.delete_batch(&victims);
    }
}
