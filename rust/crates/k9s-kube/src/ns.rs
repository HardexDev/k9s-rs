//! Constantes et aides de namespace de k9s (`internal/client/types.go`, `helpers.go`).

use crate::gocompat;

/// `NA` : valeur non disponible.
pub const NA: &str = "n/a";
/// `NamespaceAll` : le namespace fictif « tous ».
pub const NAMESPACE_ALL: &str = "all";
/// `BlankNamespace` : aucun namespace (tous, côté API).
pub const BLANK_NAMESPACE: &str = "";
/// `DefaultNamespace`.
pub const DEFAULT_NAMESPACE: &str = "default";
/// `ClusterScope` : ressource non namespacée.
pub const CLUSTER_SCOPE: &str = "-";
/// `NotNamespaced` : pseudo-ressource sans namespace.
pub const NOT_NAMESPACED: &str = "*";

/// `IsClusterWide` : `all`, vide ou `-`.
#[must_use]
pub fn is_cluster_wide(ns: &str) -> bool {
    ns == NAMESPACE_ALL || ns == BLANK_NAMESPACE || ns == CLUSTER_SCOPE
}

/// `PrintNamespace` : `all` pour tous les namespaces.
#[must_use]
pub fn print_namespace(ns: &str) -> &str {
    if is_all_namespaces(ns) {
        NAMESPACE_ALL
    } else {
        ns
    }
}

/// `CleanseNamespace` : `all` devient vide.
#[must_use]
pub fn cleanse_namespace(ns: &str) -> &str {
    if is_all_namespace(ns) {
        BLANK_NAMESPACE
    } else {
        ns
    }
}

/// `IsAllNamespace` : exactement `all`.
#[must_use]
pub fn is_all_namespace(ns: &str) -> bool {
    ns == NAMESPACE_ALL
}

/// `IsAllNamespaces` : `all` ou vide.
#[must_use]
pub fn is_all_namespaces(ns: &str) -> bool {
    ns == NAMESPACE_ALL || ns == BLANK_NAMESPACE
}

/// `IsNamespaced` : un namespace précis.
#[must_use]
pub fn is_namespaced(ns: &str) -> bool {
    !is_all_namespaces(ns) && !is_cluster_scoped(ns)
}

/// `IsClusterScoped` : exactement `-`.
#[must_use]
pub fn is_cluster_scoped(ns: &str) -> bool {
    ns == CLUSTER_SCOPE
}

/// `Namespaced` : coupe `ns/name` au dernier `/`, puis retire les `/` aux bords du namespace.
#[must_use]
pub fn namespaced(p: &str) -> (&str, &str) {
    let (ns, name) = gocompat::split(p);
    (ns.trim_matches('/'), name)
}

/// `FQN` : `ns/name`, ou `name` sans namespace.
#[must_use]
pub fn fqn(ns: &str, n: &str) -> String {
    if ns.is_empty() {
        n.to_owned()
    } else {
        format!("{ns}/{n}")
    }
}

/// `MetaFQN` : comme [`fqn`], avec `-` pour une ressource sans namespace.
#[must_use]
pub fn meta_fqn(ns: &str, name: &str) -> String {
    if ns.is_empty() {
        fqn(CLUSTER_SCOPE, name)
    } else {
        fqn(ns, name)
    }
}
