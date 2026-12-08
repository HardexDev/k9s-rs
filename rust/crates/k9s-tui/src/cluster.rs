//! Données de l'en-tête du cluster (`model.ClusterMeta`) et flèches de variation
//! (`ui/deltas.go`, `AsPercDelta`).
//!
//! La TUI ne va pas les chercher : la boucle reçoit un [`ClusterMeta`] tout fait
//! (`Msg::ClusterInfo`).

/// Valeur absente (`render.NAValue`).
pub const NA: &str = "n/a";

/// L'en-tête du cluster.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClusterMeta {
    /// Contexte kube.
    pub context: String,
    /// Cluster.
    pub cluster: String,
    /// Utilisateur.
    pub user: String,
    /// Version de k9s.
    pub k9s_version: String,
    /// Dernière version publiée, si plus récente (`K9sLatest`).
    pub k9s_latest: Option<String>,
    /// Version du serveur.
    pub k8s_version: String,
    /// CPU du cluster en %, `None` sans metrics-server (ou sans droit de lecture).
    pub cpu: Option<i64>,
    /// Mémoire du cluster en %, `None` sans metrics-server.
    pub mem: Option<i64>,
}

/// Sens d'une variation (`ui.PlusSign`, `ui.MinusSign`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delta {
    /// Hausse : `↑` rouge gras.
    Up,
    /// Baisse : `↓` vert gras.
    Down,
}

impl Delta {
    /// Le symbole affiché.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Up => "↑",
            Self::Down => "↓",
        }
    }
}

/// `AsPercDelta` sur deux entiers : `"<cur>%"` et le sens de la variation depuis `prev`.
#[must_use]
pub fn perc_delta(prev: i64, cur: i64) -> (String, Option<Delta>) {
    let d = match prev.cmp(&cur) {
        std::cmp::Ordering::Less => Some(Delta::Up),
        std::cmp::Ordering::Greater => Some(Delta::Down),
        std::cmp::Ordering::Equal => None,
    };
    (format!("{cur}%"), d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variations() {
        assert_eq!(perc_delta(10, 12), ("12%".into(), Some(Delta::Up)));
        assert_eq!(perc_delta(12, 10), ("10%".into(), Some(Delta::Down)));
        assert_eq!(perc_delta(7, 7), ("7%".into(), None));
    }
}
