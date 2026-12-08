//! La couture entre le navigateur et ses données (`dao.Accessor` + `model.Table.list`).
//!
//! Le navigateur ne connaît ni le registre des watchs ni le client HTTP : il demande une
//! [`Query`] à un [`DataSource`], sans bloquer, à chaque rafraîchissement. Le binaire branche la
//! vraie source (stores de `k9s-watch` pour les pods et deployments, Table côté serveur pour le
//! reste) ; les tests branchent des données factices.

use std::sync::Arc;

use k9s_cmd::labels::Selector;
use k9s_kube::{Gvr, Table};
use kube::core::DynamicObject;

/// Ce que le navigateur demande.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    /// La ressource.
    pub gvr: Gvr,
    /// Le namespace de la liste : vide pour tous les namespaces ou une ressource sans namespace
    /// (`model.Table.list` : `CleanseNamespace`, puis `-` devient vide).
    pub ns: String,
    /// Sélecteur de labels, `None` pour tout.
    pub labels: Option<Selector>,
    /// Sélecteur de champs (`KeyFields`), `None` pour tout : `spec.nodeName=<nœud>` pour les
    /// pods d'un nœud.
    pub fields: Option<String>,
}

impl Query {
    /// Clé stable de la requête (pour dédoublonner les requêtes en vol).
    #[must_use]
    pub fn key(&self) -> String {
        let sel = self.labels.as_ref().map(ToString::to_string);
        format!(
            "{}|{}|{}|{}",
            self.gvr,
            self.ns,
            sel.unwrap_or_default(),
            self.fields.as_deref().unwrap_or_default()
        )
    }
}

/// Les données reçues.
#[derive(Clone, Debug)]
pub enum Payload {
    /// Des objets du cache (rendu typé : pods, deployments).
    Objects(Vec<Arc<DynamicObject>>),
    /// Une Table côté serveur (rendu générique).
    Table(Table),
}

/// Une réponse prête.
#[derive(Clone, Debug)]
pub struct Fetched {
    /// Les données.
    pub payload: Payload,
    /// La première liste est arrivée (`HasSynced`). Toujours vrai pour une Table.
    pub synced: bool,
    /// La dernière erreur du watch, s'il y en a une ; les objets sont alors ceux d'avant.
    pub error: Option<String>,
}

/// Réponse d'une source.
#[derive(Clone, Debug)]
pub enum Fetch {
    /// Requête partie, réponse pas encore là : redemander au tick suivant.
    Pending,
    /// Données disponibles.
    Ready(Fetched),
    /// La lecture a échoué (`TableLoadFailed`).
    Failed(String),
}

/// Réponse d'une lecture d'objet ([`DataSource::get`]).
#[derive(Clone, Debug)]
pub enum Got {
    /// Lecture partie, objet pas encore là : redemander au tick suivant.
    Pending,
    /// L'objet.
    Ready(Arc<DynamicObject>),
    /// La lecture a échoué (accès refusé, objet absent…).
    Failed(String),
}

/// La source de données d'un navigateur. Appelée depuis le thread de l'UI : ne bloque jamais.
pub trait DataSource {
    /// Demande les données de `q`. Une même requête encore en vol n'est pas relancée.
    fn fetch(&self, q: &Query) -> Fetch;

    /// `Factory.Get(gvr, path, wait)` : l'objet `path` (`ns/nom`, ou `nom` hors namespace), sans
    /// bloquer. Sert à Entrée quand la ligne n'a pas l'objet entier (sélecteur d'un service…).
    /// Par défaut : pas de lecture possible.
    fn get(&self, gvr: &Gvr, path: &str) -> Got {
        Got::Failed(format!("no object source for {gvr} {path:?}"))
    }

    /// Le serveur a metrics-server : colonnes `MX` affichées.
    fn has_metrics(&self) -> bool {
        false
    }
}
