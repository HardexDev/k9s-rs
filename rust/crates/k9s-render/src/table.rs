//! Rendu générique d'une Table côté serveur (`render/table.go`), avec la colonne `Namespace` que
//! `dao.decodeTable` ajoute en tête des ressources namespacées.
//!
//! L'âge reste la chaîne figée renvoyée par le serveur (« 122m »), comme en Go : k9s ne le recalcule
//! pas, il range seulement la date de création dans [`Row::age`] pour le tri.
//!
//! Bizarreries gardées (ADR-003) :
//! - une ligne sans objet ne reçoit pas la cellule de namespace alors que l'en-tête a la colonne :
//!   ses cellules sont décalées, et son nom est lu à l'indice de `NAME` dans l'en-tête ;
//! - une colonne d'âge en première position est retirée de l'en-tête mais pas des lignes.
//!
//! Non porté : les colonnes de `views.yaml` (`specs.realize`, phase 3).

use k9s_kube::{ColumnDefinition, Table, TableRow, fqn, is_cluster_wide};
use serde_json::Value;

use crate::gofmt::go_value;
use crate::header::{AGE_COL, Attrs, Header, HeaderColumn};
use crate::helpers::{BLANK, NA_VALUE, UNKNOWN_VALUE};
use crate::row::Row;

/// Colonnes de temps (`ageCols`), en minuscules.
const AGE_COLS: [&str; 3] = ["last seen", "first seen", "age"];

/// Le renderer de la Table côté serveur.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableRenderer {
    namespaced: bool,
    columns: Vec<ColumnDefinition>,
    /// Indice de la colonne `Age` dans `columns` (namespace compris) ; 0 vaut « aucune », comme en Go.
    age_index: usize,
    header: Header,
}

impl TableRenderer {
    /// Un renderer sans Table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `SetTable` : retient les colonnes de `table` (et la colonne `Namespace` si `namespaced`) et
    /// calcule l'en-tête.
    pub fn set_table(&mut self, table: &Table, namespaced: bool) {
        self.namespaced = namespaced;
        self.columns.clear();
        if namespaced {
            self.columns.push(ColumnDefinition {
                name: "Namespace".to_owned(),
                type_: "string".to_owned(),
                ..ColumnDefinition::default()
            });
        }
        self.columns.extend(table.columns.iter().cloned());
        self.age_index = self
            .columns
            .iter()
            .rposition(|c| c.name.eq_ignore_ascii_case("age"))
            .unwrap_or(0);
        self.header = self.default_header();
    }

    fn default_header(&self) -> Header {
        let mut h: Vec<HeaderColumn> = self
            .columns
            .iter()
            .filter(|c| !c.name.eq_ignore_ascii_case("age"))
            .map(|c| {
                let attrs = Attrs {
                    time: AGE_COLS.contains(&c.name.to_lowercase().as_str()),
                    wide: c.priority > 0,
                    ..Attrs::default()
                };
                HeaderColumn::with(c.name.to_uppercase(), attrs)
            })
            .collect();
        if self.age_index > 0 {
            h.push(HeaderColumn::with(
                AGE_COL,
                Attrs {
                    time: true,
                    ..Attrs::default()
                },
            ));
        }
        Header(h)
    }

    /// L'en-tête de la dernière Table.
    #[must_use]
    pub fn header(&self) -> Header {
        self.header.clone()
    }

    /// `Render` d'une ligne ; `ns` est le namespace de la vue.
    #[must_use]
    pub fn render_row(&self, row: &TableRow, ns: &str) -> Row {
        let th = &self.header;
        let (mut ons, mut name) = (ns.to_owned(), UNKNOWN_VALUE.to_owned());
        let mut age = None;
        let ns_cell;
        let cells: Vec<&Value> = if let Some(o) = &row.object {
            let m = &o.metadata;
            ons = m.namespace.clone().unwrap_or_default();
            name = m.name.clone().unwrap_or_default();
            age = m.creation_timestamp.as_ref().map(|t| t.0);
            ns_cell = Value::String(ons.clone());
            let lead = self.namespaced.then_some(&ns_cell);
            lead.into_iter().chain(row.cells.iter()).collect()
        } else {
            let cell = |col: &str| {
                th.index_of(col, true)
                    .and_then(|i| row.cells.get(i))
                    .map(|c| c.as_str().map_or_else(|| go_value(c), str::to_owned))
            };
            if let Some(n) = cell("NAME") {
                name = n;
            }
            if let Some(n) = cell("NAMESPACE") {
                ons = n;
            }
            row.cells.iter().collect()
        };
        if is_cluster_wide(&ons) {
            ons = k9s_kube::CLUSTER_SCOPE.to_owned();
        }
        let mut fields = Vec::with_capacity(th.len());
        let mut age_cell = None;
        for (i, c) in cells.iter().enumerate() {
            if self.age_index > 0 && i == self.age_index {
                age_cell = Some(*c);
                continue;
            }
            fields.push(if c.is_null() {
                BLANK.to_owned()
            } else {
                go_value(c)
            });
        }
        match age_cell {
            Some(Value::String(d)) => fields.push(d.clone()),
            _ if self.age_index > 0 => {
                tracing::warn!("No Duration detected on age field");
                fields.push(NA_VALUE.to_owned());
            }
            _ => {}
        }
        Row {
            id: fqn(&ons, &name),
            fields,
            age,
        }
    }
}
