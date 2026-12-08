//! Style sémantique d'une ligne (`model1/color.go`, ADR-011).

use crate::header::Header;
use crate::helpers::is_valid;
use crate::row_event::{ResEvent, RowEvent};

/// Le style d'une ligne. En Go, ce sont des couleurs globales posées par le skin
/// (`model1.StdColor`…) ; ici la TUI traduit chaque variante en couleur.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RowStyle {
    /// `StdColor` : ligne ordinaire.
    #[default]
    Std,
    /// `AddColor` : ligne ajoutée.
    Added,
    /// `ModColor` : ligne modifiée.
    Modified,
    /// `PendingColor` : ressource en attente.
    Pending,
    /// `ErrColor` : ressource invalide.
    Error,
    /// `HighlightColor` : à mettre en avant.
    Highlight,
    /// `KillColor` : ligne supprimée ou ressource qui se termine.
    Killed,
    /// `CompletedColor` : ressource terminée.
    Completed,
    /// Une couleur tcell codée en dur par le renderer, hors skin (`tcell.ColorGreen` des volumes
    /// `Available`), par son nom tcell (`green`).
    Named(&'static str),
}

/// `DefaultColorer` : `Error` si la ligne est invalide (colonne `VALID`), sinon selon l'événement.
#[must_use]
pub fn default_colorer(ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
    if !is_valid(ns, h, &re.row) {
        return RowStyle::Error;
    }
    match re.kind {
        ResEvent::Add => RowStyle::Added,
        ResEvent::Update => RowStyle::Modified,
        ResEvent::Delete => RowStyle::Killed,
        ResEvent::Unchanged | ResEvent::Clear => RowStyle::Std,
    }
}
