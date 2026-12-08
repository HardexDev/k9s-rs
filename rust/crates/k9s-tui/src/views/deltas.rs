//! Signe de variation d'une cellule (`internal/ui/deltas.go`, `Deltas`) : ↑ rouge, ↓ vert, ou Δ
//! quand la valeur a changé sans être comparable.

use k9s_render::Quantity;

/// Variation d'une cellule entre deux rafraîchissements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellDelta {
    /// Hausse (`PlusSign`, `[red::b]↑`).
    Up,
    /// Baisse (`MinusSign`, `[green::b]↓`).
    Down,
    /// Changement sans ordre (`DeltaSign`, `Δ`, couleur de la ligne).
    Changed,
}

impl CellDelta {
    /// Le symbole affiché après la cellule.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Up => "↑",
            Self::Down => "↓",
            Self::Changed => "Δ",
        }
    }
}

fn order<T: Ord>(a: &T, b: &T) -> Option<CellDelta> {
    match a.cmp(b) {
        std::cmp::Ordering::Less => Some(CellDelta::Up),
        std::cmp::Ordering::Greater => Some(CellDelta::Down),
        std::cmp::Ordering::Equal => None,
    }
}

/// `strconv.Atoi`.
fn numerical(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `\A(\d+)%\z`.
fn percentage(s: &str) -> Option<i64> {
    let n = s.strip_suffix('%')?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
}

/// `Deltas` : la variation de `o` (ancienne valeur) vers `n`. Ordre des essais du Go : entier,
/// pourcentage, quantité k8s, durée Go, puis simple différence de texte. Une ancienne valeur
/// vide ou `n/a` ne donne rien.
#[must_use]
pub fn deltas(o: &str, n: &str) -> Option<CellDelta> {
    let (o, n) = (o.trim(), n.trim());
    if o.is_empty() || o == k9s_render::NA_VALUE {
        return None;
    }
    if let Some(i) = numerical(o) {
        return order(&i, &numerical(n).unwrap_or(0));
    }
    if let Some(i) = percentage(o) {
        return order(&i, &percentage(n).unwrap_or(0));
    }
    if let Ok(q1) = Quantity::parse(o) {
        return order(&q1, &Quantity::parse(n).unwrap_or_default());
    }
    if let Ok(d1) = k9s_config::duration::parse(o) {
        return order(&d1, &k9s_config::duration::parse(n).unwrap_or(0));
    }
    (o != n).then_some(CellDelta::Changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comme_go() {
        assert_eq!(deltas("", "1"), None);
        assert_eq!(deltas("n/a", "1"), None);
        assert_eq!(deltas("1", "2"), Some(CellDelta::Up));
        assert_eq!(deltas("3", "2"), Some(CellDelta::Down));
        assert_eq!(deltas("2", "2"), None);
        assert_eq!(deltas("10%", "20%"), Some(CellDelta::Up));
        assert_eq!(deltas("100Mi", "1Gi"), Some(CellDelta::Up));
        assert_eq!(deltas("1h", "30m"), Some(CellDelta::Down));
        assert_eq!(deltas("Running", "Completed"), Some(CellDelta::Changed));
        assert_eq!(deltas("Running", "Running"), None);
    }
}
