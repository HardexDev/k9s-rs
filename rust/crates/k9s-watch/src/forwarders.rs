//! Registre des port-forwards (`internal/watch/forwarders.go`).
//!
//! Seule la structure de données est portée : le vrai port-forward arrive en phase 3. La clé d'un
//! forward est `fqn_du_pod|conteneur|port_local:port_conteneur`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

/// Un port-forward (`Forwarder`). `Start` n'est pas porté : il dépend du tunnel de la phase 3.
///
/// Les méthodes prennent `&self` : l'implémentation gère sa mutabilité. `stop` est appelé sous le
/// verrou du registre : il ne doit ni bloquer longtemps ni rappeler le [`crate::Registry`].
pub trait Forwarder: Send + Sync {
    /// Arrête le forward.
    fn stop(&self);
    /// L'identifiant, aussi clé dans [`Forwarders`].
    fn id(&self) -> String;
    /// Le nom du conteneur.
    fn container(&self) -> String;
    /// Le mapping de ports.
    fn port(&self) -> String;
    /// L'adresse locale.
    fn address(&self) -> String;
    /// Le nom complet du forward.
    fn fqn(&self) -> String;
    /// Le forward est-il actif ?
    fn active(&self) -> bool;
    /// Change l'état actif.
    fn set_active(&self, active: bool);
    /// L'heure de création du forward.
    fn age(&self) -> SystemTime;
    /// Le mapping `port` existe-t-il ?
    fn has_port_mapping(&self, port: &str) -> bool;
}

/// Les port-forwards actifs, par clé (`Forwarders`).
#[derive(Clone, Default)]
pub struct Forwarders(BTreeMap<String, Arc<dyn Forwarder>>);

impl fmt::Debug for Forwarders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl FromIterator<(String, Arc<dyn Forwarder>)> for Forwarders {
    fn from_iter<T: IntoIterator<Item = (String, Arc<dyn Forwarder>)>>(iter: T) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl Forwarders {
    /// `NewForwarders`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Ajoute ou remplace le forward de clé `key`.
    pub fn insert(&mut self, key: String, f: Arc<dyn Forwarder>) {
        self.0.insert(key, f);
    }

    /// Le forward de clé `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Arc<dyn Forwarder>> {
        self.0.get(key).cloned()
    }

    /// Le nombre de forwards.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Aucun forward ?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Les clés, triées.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Les forwards, triés par clé.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Arc<dyn Forwarder>)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// `IsPodForwarded` : une clé commence par `fqn|`.
    #[must_use]
    pub fn is_pod_forwarded(&self, fqn: &str) -> bool {
        let prefix = format!("{fqn}|");
        self.0.keys().any(|k| k.starts_with(&prefix))
    }

    /// `IsContainerForwarded` : une clé commence par `fqn|co`. Comme en Go, sans `|` final : le
    /// conteneur `c1` correspond aussi à `c10`.
    #[must_use]
    pub fn is_container_forwarded(&self, fqn: &str, co: &str) -> bool {
        let prefix = format!("{fqn}|{co}");
        self.0.keys().any(|k| k.starts_with(&prefix))
    }

    /// `DeleteAll` : arrête et retire tous les forwards.
    pub fn delete_all(&mut self) {
        for (k, f) in std::mem::take(&mut self.0) {
            tracing::debug!(id = %f.id(), key = %k, "Deleting forwarder");
            f.stop();
        }
    }

    /// `Kill` : arrête et retire les forwards de clé `path` ou commençant par `path|`. Renvoie le
    /// nombre de forwards arrêtés. Le `|` évite de tuer `default/web-0-bla` pour `default/web-0`.
    pub fn kill(&mut self, path: &str) -> usize {
        let prefix = format!("{path}|");
        let mut count = 0;
        self.0.retain(|k, f| {
            if k == path || k.starts_with(&prefix) {
                count += 1;
                tracing::debug!(name = %k, "Stop and delete port-forward");
                f.stop();
                false
            } else {
                true
            }
        });
        count
    }

    /// Retire le forward de clé `key` sans l'arrêter.
    pub fn remove(&mut self, key: &str) -> Option<Arc<dyn Forwarder>> {
        self.0.remove(key)
    }
}
