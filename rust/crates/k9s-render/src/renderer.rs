//! Le contrat d'un renderer d'objets (`model1.Renderer`).

use jiff::Timestamp;

use crate::Result;
use crate::color::{RowStyle, default_colorer};
use crate::header::Header;
use crate::row::Row;
use crate::row_event::RowEvent;

/// Transforme un objet en ligne de tableau.
///
/// Non porté : `IsGeneric` (la Table côté serveur a son propre type, [`crate::TableRenderer`]),
/// `SetViewSetting` (colonnes de `views.yaml`, phase 3) et `Healthy` (xray et pulse).
pub trait Renderer {
    /// Ce que le renderer lit : un objet du cache, ou un pod et ses métriques.
    type Input<'a>;

    /// L'en-tête des lignes rendues.
    fn header(&self, ns: &str) -> Header;

    /// Une ligne ; `now` sert aux âges.
    ///
    /// # Errors
    /// L'objet ne se décode pas dans le type attendu.
    fn render(&self, o: Self::Input<'_>, ns: &str, now: Timestamp) -> Result<Row>;

    /// Le style d'une ligne (`ColorerFunc`).
    fn color(&self, ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
        default_colorer(ns, h, re)
    }
}
