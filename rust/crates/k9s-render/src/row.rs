//! Une ligne de tableau (`model1/row.go`).

use jiff::Timestamp;

/// Une ligne rendue : son identifiant (`ns/nom`), ses cellules et l'horodatage qui sert au tri par
/// âge (`Row.Age`, `None` quand le Go a une date nulle).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// Identifiant unique (FQN).
    pub id: String,
    /// Les cellules, dans l'ordre de l'en-tête.
    pub fields: Vec<String>,
    /// Date de création, pour trier `AGE` sans relire la chaîne humanisée.
    pub age: Option<Timestamp>,
}

impl Row {
    /// Une ligne sans horodatage.
    #[must_use]
    pub fn new(id: impl Into<String>, fields: Vec<String>) -> Self {
        Self {
            id: id.into(),
            fields,
            age: None,
        }
    }

    /// Nombre de cellules.
    #[must_use]
    pub fn len(&self) -> usize {
        self.fields.len()
    }

    /// Aucune cellule.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}
