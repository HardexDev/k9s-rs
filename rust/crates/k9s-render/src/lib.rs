//! Rendu tabulaire des ressources : port de `internal/model1` (lignes, en-têtes, événements, tri,
//! filtres) et de `internal/render` pour la Table côté serveur, les pods, leurs conteneurs et les
//! renderers natifs des objets du cache ([`NativeRenderer`] : deployments, services, namespaces,
//! secrets, config maps, comptes de service, volumes, endpoints).
//!
//! Le modèle ne dépend pas du terminal (ADR-011) : les cellules restent des chaînes, comme en Go, et
//! le colorer renvoie un style sémantique ([`RowStyle`]) que la TUI traduit en couleur via le skin.
//! Aucun état global (ADR-012) : l'heure courante est passée à chaque rendu, les vendeurs de GPU au
//! renderer de pods.
//!
//! Comportement vérifié contre les goldens `render-*` (ADR-018).

mod age;
mod cm;
mod color;
mod container;
mod delta;
mod dp;
mod ep;
mod eps;
mod filter;
mod fuzzy;
mod gofmt;
mod header;
mod helpers;
mod native;
mod ns;
mod pod;
mod pv;
mod pvc;
mod quantity;
mod renderer;
mod row;
mod row_event;
mod sa;
mod sec;
mod sort;
mod svc;
mod table;
mod table_data;
mod yaml;

pub use age::{human_duration, to_age, to_age_human};
pub use cm::ConfigMapRenderer;
pub use color::{RowStyle, default_colorer};
pub use container::{
    ContainerRenderer, ContainerRes, PodContainers, to_container_ports, to_container_state,
};
pub use delta::DeltaRow;
pub use dp::DeploymentRenderer;
pub use ep::EndpointsRenderer;
pub use eps::EndpointSliceRenderer;
pub use filter::{
    extract_label_selector, is_fuzzy_selector, is_inverse_selector, is_label_selector,
    matches_labels,
};
pub use fuzzy::{Match, find as fuzzy_find};
pub use gofmt::go_value;
pub use header::{Align, Attrs, Header, HeaderColumn};
pub use helpers::{
    BLANK, MISSING_VALUE, NA_VALUE, UNKNOWN_VALUE, UNSET_VALUE, ZERO_VALUE, is_valid, map_to_str,
    to_percentage_str,
};
pub use native::NativeRenderer;
pub use ns::NamespaceRenderer;
pub use pod::{ContainerMetrics, PodMetrics, PodRenderer, PodWithMetrics, default_gpu_vendors};
pub use pv::PersistentVolumeRenderer;
pub use pvc::PersistentVolumeClaimRenderer;
pub use quantity::{Quantity, QuantityError, canonical as canonical_quantity};
pub use renderer::Renderer;
pub use row::Row;
pub use row_event::{ResEvent, RowEvent, RowEvents};
pub use sa::ServiceAccountRenderer;
pub use sec::SecretRenderer;
pub use sort::less;
pub use svc::ServiceRenderer;
pub use table::TableRenderer;
pub use table_data::{FilterOpts, SortColumn, TableData};
pub use yaml::{MISSING_GVK_ERR, fill_type_meta, to_yaml};

/// Résultat d'un rendu.
pub type Result<T> = std::result::Result<T, Error>;

/// Erreurs de rendu.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Un objet ne se décode pas dans le type attendu (`FromUnstructured` en Go).
    #[error("{what}: {msg}")]
    Decode {
        /// Ce qui était décodé (`pod spec`, `deployment status`…).
        what: &'static str,
        /// Le message du décodeur.
        msg: String,
    },
    /// Une quantité (CPU, mémoire, GPU) invalide.
    #[error(transparent)]
    Quantity(#[from] QuantityError),
    /// Le rendu n'a produit aucun en-tête (`no data found for resource`).
    #[error("no data found for resource {0}")]
    NoData(String),
}
