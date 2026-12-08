//! Reconnaissance des filtres de la barre `/` (`internal/helpers.go`, `ui.ExtractLabelSelector`).
//!
//! Un filtre `-f motif` est flou (sur les identifiants), un filtre qui ressemble à un sélecteur de
//! labels (`-l …` ou `a=b`) filtre les objets avant le rendu (en Go, le sélecteur part au lister de
//! l'informer), tout le reste est une regex sur les cellules, inversée par un `!` de tête.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k9s_cmd::labels::{Selector, SelectorError};
use k9s_cmd::to_labels;
use regex::Regex;

/// `\A-f\s?([\w-]+)\b`, avec les classes ASCII de RE2.
static FUZZY_RX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u:\A-f\s?([\w-]+)\b)").unwrap_or_else(|e| unreachable!("{e}"))
});

/// `IsInverseSelector` : commence par `!`.
#[must_use]
pub fn is_inverse_selector(s: &str) -> bool {
    s.starts_with('!')
}

/// `IsLabelSelector` : commence par `-l`, ou contient une paire `k=v` sans espace.
#[must_use]
pub fn is_label_selector(s: &str) -> bool {
    s.starts_with("-l") || (!s.contains(' ') && to_labels(s).is_some())
}

/// `IsFuzzySelector` : le motif d'un filtre `-f motif`.
#[must_use]
pub fn is_fuzzy_selector(s: &str) -> Option<&str> {
    FUZZY_RX
        .captures(s)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
}

/// `ExtractLabelSelector` : le sélecteur d'un filtre de labels, sans le `-l` de tête.
///
/// # Errors
/// Sélecteur invalide.
pub fn extract_label_selector(s: &str) -> Result<Selector, SelectorError> {
    let sel = s.strip_prefix("-l").map_or(s, str::trim);
    Selector::parse(sel)
}

/// Les labels d'un objet satisfont-ils le sélecteur ? (le filtrage du lister en Go)
#[must_use]
pub fn matches_labels(sel: &Selector, meta: &ObjectMeta) -> bool {
    static EMPTY: BTreeMap<String, String> = BTreeMap::new();
    sel.matches(meta.labels.as_ref().unwrap_or(&EMPTY))
}
