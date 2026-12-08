//! En-têtes de tableau (`model1/header.go`).
//!
//! Non porté, faute d'appelant hors de `model1` en Go : `Merge`, `Labelize`, `MapIndices`,
//! `Customize`, `Diff` et le `Decorator` des attributs.

use std::collections::BTreeSet;

use k9s_kube::is_namespaced;

/// Nom de la colonne d'âge.
pub(crate) const AGE_COL: &str = "AGE";

/// Alignement d'une colonne (`tview.AlignLeft`, `AlignCenter`, `AlignRight`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    /// À gauche (défaut).
    #[default]
    Left,
    /// Centré.
    Center,
    /// À droite.
    Right,
}

/// Attributs d'une colonne (`model1.Attrs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "miroir des drapeaux de model1.Attrs"
)]
pub struct Attrs {
    /// Alignement.
    pub align: Align,
    /// Colonne « wide » : affichée seulement en mode large.
    pub wide: bool,
    /// Forcée visible.
    pub show: bool,
    /// Colonne de métriques.
    pub mx: bool,
    /// Métrique CPU.
    pub mxc: bool,
    /// Métrique mémoire.
    pub mxm: bool,
    /// Durée ou horodatage (âge) : trié comme une durée, ignoré par les deltas.
    pub time: bool,
    /// Capacité (quantité k8s) : triée comme une quantité.
    pub capacity: bool,
    /// Score de vulnérabilité.
    pub vs: bool,
    /// Cachée.
    pub hide: bool,
}

/// Une colonne d'en-tête.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct HeaderColumn {
    /// Nom affiché, en majuscules.
    pub name: String,
    /// Attributs.
    pub attrs: Attrs,
}

impl HeaderColumn {
    /// Une colonne sans attribut.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            attrs: Attrs::default(),
        }
    }

    /// Une colonne avec ses attributs.
    #[must_use]
    pub fn with(name: impl Into<String>, attrs: Attrs) -> Self {
        Self {
            name: name.into(),
            attrs,
        }
    }
}

/// Un en-tête de tableau.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Header(pub Vec<HeaderColumn>);

impl Header {
    /// Les colonnes.
    #[must_use]
    pub fn columns(&self) -> &[HeaderColumn] {
        &self.0
    }

    /// Nombre de colonnes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Aucune colonne.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// La colonne `i`.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<&HeaderColumn> {
        self.0.get(i)
    }

    /// `IndexOf` : l'indice de la première colonne `name`, en sautant les colonnes « wide » si
    /// `include_wide` est faux.
    #[must_use]
    pub fn index_of(&self, name: &str, include_wide: bool) -> Option<usize> {
        self.0
            .iter()
            .position(|c| (include_wide || !c.attrs.wide) && c.name == name)
    }

    /// `FilterColIndices` : les colonnes visibles et filtrables. Sont exclues `AGE`, les colonnes
    /// cachées, les colonnes « wide » hors mode large, et `NAMESPACE` quand `ns` est un namespace
    /// précis.
    #[must_use]
    pub fn filter_col_indices(&self, ns: &str, wide: bool) -> BTreeSet<usize> {
        let nsed = is_namespaced(ns);
        self.0
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                !(c.name == AGE_COL
                    || (!wide && c.attrs.wide)
                    || c.attrs.hide
                    || (nsed && c.name == "NAMESPACE"))
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// `ColumnNames` : les noms, sans les colonnes « wide » hors mode large.
    #[must_use]
    pub fn column_names(&self, wide: bool) -> Vec<String> {
        self.0
            .iter()
            .filter(|c| wide || !c.attrs.wide)
            .map(|c| c.name.clone())
            .collect()
    }

    /// `HasAge` : une colonne `AGE`, « wide » comprises.
    #[must_use]
    pub fn has_age(&self) -> bool {
        self.index_of(AGE_COL, true).is_some()
    }

    /// `IsMetricsCol`.
    #[must_use]
    pub fn is_metrics_col(&self, col: usize) -> bool {
        self.0.get(col).is_some_and(|c| c.attrs.mx)
    }

    /// `IsTimeCol`.
    #[must_use]
    pub fn is_time_col(&self, col: usize) -> bool {
        self.0.get(col).is_some_and(|c| c.attrs.time)
    }

    /// `IsCapacityCol`.
    #[must_use]
    pub fn is_capacity_col(&self, col: usize) -> bool {
        self.0.get(col).is_some_and(|c| c.attrs.capacity)
    }
}

impl From<Vec<HeaderColumn>> for Header {
    fn from(v: Vec<HeaderColumn>) -> Self {
        Self(v)
    }
}
