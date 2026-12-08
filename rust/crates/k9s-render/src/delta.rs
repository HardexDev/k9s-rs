//! Valeurs précédentes des cellules changées (`model1/delta.go`).
//!
//! Non porté, faute d'appelant hors de `model1` en Go : `Labelize`, `Diff`, `Customize`.

use crate::header::Header;
use crate::row::Row;

/// Pour chaque cellule d'une ligne mise à jour, l'ancienne valeur si elle a changé, sinon `""`.
/// Vide pour une ligne ajoutée ou inchangée.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeltaRow(pub Vec<String>);

impl DeltaRow {
    /// `NewDeltaRow` : compare l'ancienne ligne `o` à la nouvelle `n`. Une ancienne valeur vide ou
    /// une colonne de temps ne compte pas comme un changement.
    #[must_use]
    pub fn new(o: &Row, n: &Row, h: &Header) -> Self {
        let mut d = vec![String::new(); o.fields.len()];
        for (i, old) in o.fields.iter().enumerate() {
            let Some(new) = n.fields.get(i) else {
                continue;
            };
            if !old.is_empty() && old != new && !h.is_time_col(i) {
                d[i].clone_from(old);
            }
        }
        Self(d)
    }

    /// `IsBlank` : aucune valeur.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.0.iter().all(String::is_empty)
    }

    /// L'ancienne valeur de la cellule `i`, si elle a changé.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<&str> {
        self.0.get(i).map(String::as_str).filter(|s| !s.is_empty())
    }
}
