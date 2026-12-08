//! Ce que la config attend du client Kubernetes (`data.KubeSettings`, `client.Connection`).
//! L'implémentation réelle vit dans `k9s-kube` ; la config ne dépend que de ces traits.

/// Un contexte kubeconfig (`api.Context`, champs utilisés par la config).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KubeContext {
    /// Cluster du contexte.
    pub cluster: String,
    /// Namespace du contexte (vide si absent).
    pub namespace: String,
}

/// Accès au kubeconfig (`data.KubeSettings`).
pub trait KubeSettings {
    /// Contexte courant du kubeconfig (`CurrentContextName`).
    ///
    /// # Errors
    /// Kubeconfig illisible.
    fn current_context_name(&self) -> Result<String, String>;

    /// Contexte nommé (`GetContext`).
    ///
    /// # Errors
    /// `no context found for: "<nom>"` si le contexte n'existe pas.
    fn get_context(&self, name: &str) -> Result<KubeContext, String>;

    /// Proxy du contexte actif (`SetProxy`).
    fn set_proxy(&self, _address: &str) {}
}

/// Connexion à l'API server (`client.Connection`, méthodes utilisées par la config).
pub trait Connection {
    /// `IsValidNamespace`.
    fn is_valid_namespace(&self, ns: &str) -> bool;

    /// Applique le proxy à la connexion existante et vérifie la connectivité.
    /// `None` si la connexion n'a pas de config (`conn.Config() == nil`).
    fn set_proxy_and_check(&self, _address: &str) -> Option<bool> {
        None
    }
}

/// Namespace « tous ».
pub const NAMESPACE_ALL: &str = "all";
/// Namespace vide.
pub const BLANK_NAMESPACE: &str = "";
/// Namespace par défaut.
pub const DEFAULT_NAMESPACE: &str = "default";
/// Ressource sans namespace.
pub const NOT_NAMESPACED: &str = "*";

/// `client.IsAllNamespaces`.
#[must_use]
pub fn is_all_namespaces(ns: &str) -> bool {
    ns == NAMESPACE_ALL || ns == BLANK_NAMESPACE
}
