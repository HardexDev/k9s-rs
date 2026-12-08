//! Port de `internal/client` de k9s v0.60 (hors watch et informers, qui vont dans `k9s-watch`) :
//! kubeconfigs et flags kube, `Gvr`, cycle de vie du client API, cache disque de discovery et
//! requête Table côté serveur.

mod cache;
mod client;
mod config;
mod discovery;
mod gocompat;
mod gvr;
mod kubeconfig;
mod natural;
mod ns;
mod rest;
mod table;

use std::time::Duration;

pub use cache::{Clock, system_clock};
pub use client::{
    ApiClient, CACHE_EXPIRY, DialFuture, Dialer, GET_ACCESS, KubeDialer, LIST_ACCESS,
    MONITOR_ACCESS, PATCH_ACCESS, READ_ALL_ACCESS, can_i_cache_key,
};
pub use config::{Config, ConfigFlags, DEFAULT_CALL_TIMEOUT, user_agent};
pub use discovery::{DISCOVERY_TTL, Discovered, DiscoveryCache, WallClock, to_host_dir};
pub use gvr::{Gvr, can, known, sort_by_group};
pub use kubeconfig::{AuthInfo, Cluster, Context, KubeEnv, RawConfig};
pub use natural::{natural_compare, natural_less};
pub use ns::*;
pub use rest::{Impersonate, READ_TIMEOUT, RestConfig};
pub use table::{
    ColumnDefinition, DEFAULT_PAGE_SIZE, GET_ACCEPT, IncludeObject, LIST_ACCEPT, RowObject, Table,
    TableRequest, TableRow, get_object, get_table, list_table, resource_path,
};

/// Les verbes RBAC de k9s.
pub mod verbs {
    #![allow(missing_docs)]
    pub const CREATE: &str = "create";
    pub const UPDATE: &str = "update";
    pub const PATCH: &str = "patch";
    pub const DELETE: &str = "delete";
    pub const GET: &str = "get";
    pub const LIST: &str = "list";
    pub const WATCH: &str = "watch";
}

/// Erreurs de la crate. Les textes des erreurs de config reprennent ceux de client-go et de k9s.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Kubeconfig ou flags : fichier, contexte, validation.
    #[error("{0}")]
    Config(String),
    /// Pas de connexion utilisable.
    #[error("{0}")]
    Connection(String),
    /// Accès refusé (RBAC).
    #[error("{0}")]
    Access(String),
    /// `noMetricServerErr`.
    #[error("No metrics-server detected")]
    NoMetricServer,
    /// `metricsUnsupportedErr`.
    #[error("No metrics api group metrics.k8s.io found on cluster")]
    MetricsUnsupported,
    /// Délai d'appel dépassé.
    #[error("call timed out after {0:?}")]
    Timeout(Duration),
    /// Cache disque.
    #[error("{0}")]
    Io(String),
    /// Erreur de kube-rs (API, transport, TLS).
    #[error(transparent)]
    Kube(#[from] kube::Error),
}
