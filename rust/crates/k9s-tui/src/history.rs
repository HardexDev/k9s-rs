//! Historique des commandes et des filtres (`internal/model/history.go`).

use k9s_cmd::Interpreter;

/// Taille maximale d'un historique (`MaxHistory`).
pub const MAX_HISTORY: usize = 20;

/// Historique avec une position courante (`model.History`).
///
/// Bizarrerie gardée (ADR-003) : une fois plein, l'historique refuse les nouvelles entrées au
/// lieu d'oublier les plus anciennes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History {
    commands: Vec<String>,
    limit: usize,
    current: Option<usize>,
}

impl Default for History {
    fn default() -> Self {
        Self::new(MAX_HISTORY)
    }
}

impl History {
    /// `NewHistory`.
    #[must_use]
    pub const fn new(limit: usize) -> Self {
        Self {
            commands: Vec::new(),
            limit,
            current: None,
        }
    }

    /// `List` : de la plus ancienne à la plus récente.
    #[must_use]
    pub fn list(&self) -> &[String] {
        &self.commands
    }

    /// `Empty`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// `Top` : la plus récente ; la position revient au sommet.
    pub fn top(&mut self) -> Option<&str> {
        self.current = self.commands.len().checked_sub(1);
        self.at(self.current)
    }

    /// `Last` : la `idx`-ième en partant de la fin (1 = la plus récente).
    pub fn last(&mut self, idx: usize) -> Option<&str> {
        self.current = self.commands.len().checked_sub(idx);
        self.at(self.current)
    }

    fn at(&self, idx: Option<usize>) -> Option<&str> {
        idx.and_then(|i| self.commands.get(i)).map(String::as_str)
    }

    /// `Back` : recule d'un cran.
    pub fn back(&mut self) -> Option<&str> {
        match self.current {
            Some(i) if i > 0 && !self.is_empty() => {
                self.current = Some(i - 1);
                self.at(self.current)
            }
            _ => None,
        }
    }

    /// `Forward` : avance d'un cran.
    pub fn forward(&mut self) -> Option<&str> {
        let i = self.current.map_or(0, |i| i + 1);
        self.current = Some(i);
        self.at(self.current)
    }

    /// `Pop` : retire la plus récente.
    pub fn pop(&mut self) -> bool {
        if self.commands.pop().is_none() {
            return false;
        }
        self.current = self.commands.len().checked_sub(1);
        true
    }

    /// `Push` : ajoute en sommet, sauf si vide, plein ou identique au sommet. Les entrées après
    /// la position courante sont coupées.
    pub fn push(&mut self, c: &str) {
        if c.is_empty() || self.commands.len() >= self.limit {
            return;
        }
        if self.top() == Some(c) {
            return;
        }
        let keep = self.current.map_or(0, |i| i + 1);
        self.commands.truncate(keep);
        self.commands.push(c.to_owned());
        self.current = self.commands.len().checked_sub(1);
    }

    /// `SwitchNS` : réécrit la dernière commande avec le namespace `ns` et l'empile si elle
    /// portait déjà un namespace et que la ligne change.
    pub fn switch_ns(&mut self, ns: &str) {
        let Some(c) = self.top().map(str::to_owned) else {
            return;
        };
        let mut i = Interpreter::new(&c);
        i.switch_ns(ns);
        let line = i.line().to_owned();
        if i.ns_arg().is_some() && line != c {
            self.push(&line);
        }
    }

    /// `Clear`.
    pub fn clear(&mut self) {
        self.commands.clear();
        self.current = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empile_sans_doublon_au_sommet() {
        let mut h = History::new(3);
        h.push("po");
        h.push("po");
        h.push("");
        h.push("dp");
        assert_eq!(h.list(), ["po", "dp"]);
        h.push("svc");
        h.push("ns");
        assert_eq!(h.list(), ["po", "dp", "svc"], "plein : refusé");
    }

    #[test]
    fn navigation() {
        let mut h = History::default();
        for c in ["a", "b", "c"] {
            h.push(c);
        }
        assert_eq!(h.back(), Some("b"));
        assert_eq!(h.back(), Some("a"));
        assert_eq!(h.back(), None);
        assert_eq!(h.forward(), Some("b"));
        assert_eq!(h.forward(), Some("c"));
        assert_eq!(h.forward(), None);
        assert_eq!(h.last(2), Some("b"));
        // En Go, `Push` appelle `Top` qui ramène la position au sommet : la coupe des entrées
        // après la position courante ne se produit jamais.
        h.back();
        h.push("z");
        assert_eq!(h.list(), ["a", "b", "c", "z"]);
        assert!(h.pop());
        assert_eq!(h.top(), Some("c"));
        h.clear();
        assert!(h.is_empty());
        assert!(!h.pop());
    }

    #[test]
    fn changement_de_namespace() {
        let mut h = History::default();
        h.push("po default");
        h.switch_ns("kube-system");
        assert_eq!(h.list(), ["po default", "po kube-system"]);
        // Même namespace : la ligne ne change pas, rien n'est empilé.
        h.switch_ns("kube-system");
        assert_eq!(h.list(), ["po default", "po kube-system"]);
        // Sans namespace dans la commande, il est ajouté.
        let mut h = History::default();
        h.push("po");
        h.switch_ns("kube-system");
        assert_eq!(h.list(), ["po", "po kube-system"]);
    }
}
