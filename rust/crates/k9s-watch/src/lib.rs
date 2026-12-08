//! Port de `internal/watch` de k9s v0.60 : la factory d'informers devient un [`Registry`] de
//! reflectors kube-rs, un store par (`Gvr`, namespace), démarré à la première demande ; et le
//! registre des port-forwards ([`Forwarders`]).
//!
//! L'UI lit les stores depuis son thread, sans `async`, à chaque tick de rafraîchissement :
//! [`Registry::list`] renvoie un [`Snapshot`] (objets, synchro, dernière erreur de watch).

mod forwarders;
mod registry;

pub use forwarders::{Forwarder, Forwarders};
pub use registry::{
    Registry, STORE_WAIT_TIME, Snapshot, Status, WATCH_TIMEOUT_SECS, WatchError, store_key,
};

/// Erreurs de la crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Accès refusé (RBAC), texte de Go : `[list] access denied on resource "ns":"v1/pods"`.
    #[error("{0}")]
    Access(String),
    /// Objet absent du cache, texte de client-go : `replicasets.apps "rs1" not found`.
    #[error("{0}")]
    NotFound(String),
    /// Erreur du client kube (connexion, API).
    #[error(transparent)]
    Kube(#[from] k9s_kube::Error),
}
