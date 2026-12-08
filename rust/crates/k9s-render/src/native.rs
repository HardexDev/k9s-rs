//! Les renderers d'objets du cache par ressource (`Renderer` de `model/registry.go`) : ce qui est
//! rendu à partir des objets entiers de `k9s-watch` plutôt que de la Table du serveur.
//!
//! Les pods (avec leurs métriques) et les conteneurs ont leurs propres entrées et ne sont pas ici.
//! Les événements non plus : en Go, `render.Event` est un `render.Table` (Table du serveur).

use jiff::Timestamp;
use k9s_kube::{Gvr, known};
use kube::core::DynamicObject;

use crate::Result;
use crate::cm::ConfigMapRenderer;
use crate::color::RowStyle;
use crate::dp::DeploymentRenderer;
use crate::ep::EndpointsRenderer;
use crate::eps::EndpointSliceRenderer;
use crate::header::Header;
use crate::ns::NamespaceRenderer;
use crate::pv::PersistentVolumeRenderer;
use crate::pvc::PersistentVolumeClaimRenderer;
use crate::renderer::Renderer;
use crate::row::Row;
use crate::row_event::RowEvent;
use crate::sa::ServiceAccountRenderer;
use crate::sec::SecretRenderer;
use crate::svc::ServiceRenderer;

/// Le renderer natif d'une ressource dont les objets viennent du cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeRenderer {
    /// `deployments`.
    Deployment,
    /// `services`.
    Service,
    /// `namespaces`.
    Namespace,
    /// `secrets`.
    Secret,
    /// `configmaps`.
    ConfigMap,
    /// `serviceaccounts`.
    ServiceAccount,
    /// `persistentvolumes`.
    PersistentVolume,
    /// `persistentvolumeclaims`.
    PersistentVolumeClaim,
    /// `endpoints`.
    Endpoints,
    /// `endpointslices`.
    EndpointSlice,
}

/// Les ressources et leur renderer.
const NATIVE: [(&str, NativeRenderer); 10] = [
    (known::DP, NativeRenderer::Deployment),
    (known::SVC, NativeRenderer::Service),
    (known::NS, NativeRenderer::Namespace),
    (known::SEC, NativeRenderer::Secret),
    (known::CM, NativeRenderer::ConfigMap),
    (known::SA, NativeRenderer::ServiceAccount),
    (known::PV, NativeRenderer::PersistentVolume),
    (known::PVC, NativeRenderer::PersistentVolumeClaim),
    (known::EP, NativeRenderer::Endpoints),
    (known::EPS, NativeRenderer::EndpointSlice),
];

impl NativeRenderer {
    /// Le renderer natif de `gvr`, `None` pour une ressource rendue par la Table du serveur.
    #[must_use]
    pub fn for_gvr(gvr: &Gvr) -> Option<Self> {
        NATIVE.iter().find(|(g, _)| gvr.is(g)).map(|(_, r)| *r)
    }
}

/// Évalue `$e` avec `$r` lié au renderer concret.
macro_rules! dispatch {
    ($self:expr, $r:ident => $e:expr) => {
        match $self {
            NativeRenderer::Deployment => {
                let $r = DeploymentRenderer;
                $e
            }
            NativeRenderer::Service => {
                let $r = ServiceRenderer;
                $e
            }
            NativeRenderer::Namespace => {
                let $r = NamespaceRenderer;
                $e
            }
            NativeRenderer::Secret => {
                let $r = SecretRenderer;
                $e
            }
            NativeRenderer::ConfigMap => {
                let $r = ConfigMapRenderer;
                $e
            }
            NativeRenderer::ServiceAccount => {
                let $r = ServiceAccountRenderer;
                $e
            }
            NativeRenderer::PersistentVolume => {
                let $r = PersistentVolumeRenderer;
                $e
            }
            NativeRenderer::PersistentVolumeClaim => {
                let $r = PersistentVolumeClaimRenderer;
                $e
            }
            NativeRenderer::Endpoints => {
                let $r = EndpointsRenderer;
                $e
            }
            NativeRenderer::EndpointSlice => {
                let $r = EndpointSliceRenderer;
                $e
            }
        }
    };
}

impl Renderer for NativeRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, ns: &str) -> Header {
        dispatch!(self, r => r.header(ns))
    }

    fn render(&self, raw: &DynamicObject, ns: &str, now: Timestamp) -> Result<Row> {
        dispatch!(self, r => r.render(raw, ns, now))
    }

    fn color(&self, ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
        dispatch!(self, r => r.color(ns, h, re))
    }
}
