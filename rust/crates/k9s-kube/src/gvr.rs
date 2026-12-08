//! `Gvr` : group/version/resource(:sous-ressource) d'une ressource k8s ou d'une pseudo-ressource k9s
//! (`internal/client/gvr.go`, `gvrs.go`).
//!
//! En Go, `NewGVR` internalise chaque `*GVR` par sa chaîne et k9s compare les pointeurs. Ici `Gvr`
//! est un type valeur (ADR-012) : deux `Gvr` construits depuis la même chaîne sont égaux.

use std::fmt;

use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
use kube::core::{GroupVersion, GroupVersionKind, GroupVersionResource};
use serde::{Deserialize, Serialize};

use crate::gocompat;
use crate::natural::natural_compare;

/// Group/version/resource, avec sous-ressource optionnelle. Format : `group/version/resource:sub`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct Gvr {
    raw: String,
    g: String,
    v: String,
    r: String,
    sr: String,
}

impl Gvr {
    /// Analyse une chaîne comme `NewGVR` : `:` sépare la sous-ressource seulement s'il n'y en a qu'un ;
    /// au-delà de trois segments `/`, group, version et resource restent vides (Go journalise une erreur).
    #[must_use]
    pub fn new(s: &str) -> Self {
        let mut base = s;
        let mut sr = "";
        let colon: Vec<&str> = s.split(':').collect();
        if let [b, sub] = colon.as_slice() {
            base = b;
            sr = sub;
        }
        let (g, v, r) = match base.split('/').collect::<Vec<_>>().as_slice() {
            [g, v, r] => (*g, *v, *r),
            [v, r] => ("", *v, *r),
            [r] => ("", "", *r),
            _ => {
                tracing::error!(gvr = s, "GVR init failed!");
                ("", "", "")
            }
        };
        Self {
            raw: s.to_owned(),
            g: g.to_owned(),
            v: v.to_owned(),
            r: r.to_owned(),
            sr: sr.to_owned(),
        }
    }

    /// `FromGVAndR` : `path.Join(gv, r)`.
    #[must_use]
    pub fn from_gv_and_r(gv: &str, r: &str) -> Self {
        Self::new(&gocompat::join(&[gv, r]))
    }

    /// `NewGVRFromMeta` : `path.Join(group, version, name)` d'une `APIResource`.
    #[must_use]
    pub fn from_meta(group: &str, version: &str, name: &str) -> Self {
        Self::new(&gocompat::join(&[group, version, name]))
    }

    /// `NewGVRFromCRD` : un `Gvr` par version servie et non dépréciée, avec le nom de cette version.
    #[must_use]
    pub fn from_crd(crd: &CustomResourceDefinition) -> Vec<(Self, String)> {
        let spec = &crd.spec;
        spec.versions
            .iter()
            .filter(|v| v.served && !v.deprecated.unwrap_or(false))
            .map(|v| {
                (
                    Self::from_meta(&spec.group, &v.name, &spec.names.plural),
                    v.name.clone(),
                )
            })
            .collect()
    }

    /// La chaîne d'origine.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Le groupe (vide pour le core et les pseudo-ressources).
    #[must_use]
    pub fn g(&self) -> &str {
        &self.g
    }

    /// La version.
    #[must_use]
    pub fn v(&self) -> &str {
        &self.v
    }

    /// La ressource (le pluriel).
    #[must_use]
    pub fn r(&self) -> &str {
        &self.r
    }

    /// La sous-ressource (`logs`, `scale`…), vide sinon.
    #[must_use]
    pub fn sub_resource(&self) -> &str {
        &self.sr
    }

    /// `RG` : ressource et groupe.
    #[must_use]
    pub fn rg(&self) -> (&str, &str) {
        (&self.r, &self.g)
    }

    /// `GVSub` : `group/version`, ou `version` pour le core.
    #[must_use]
    pub fn gv_sub(&self) -> String {
        if self.g.is_empty() {
            self.v.clone()
        } else {
            format!("{}/{}", self.g, self.v)
        }
    }

    /// `AsResourceName` : `resource.version.group`, ou `resource` sans groupe.
    #[must_use]
    pub fn as_resource_name(&self) -> String {
        if self.g.is_empty() {
            self.r.clone()
        } else {
            format!("{}.{}.{}", self.r, self.v, self.g)
        }
    }

    /// `FQN` : `path.Join(AsResourceName(), n)`.
    #[must_use]
    pub fn fqn(&self, n: &str) -> String {
        gocompat::join(&[&self.as_resource_name(), n])
    }

    /// `WithSubResource` : `String() + ":" + sub`, analysé de nouveau.
    #[must_use]
    pub fn with_sub_resource(&self, sub: &str) -> Self {
        Self::new(&format!("{}:{sub}", self.raw))
    }

    /// `GV`.
    #[must_use]
    pub fn gv(&self) -> GroupVersion {
        GroupVersion::gv(&self.g, &self.v)
    }

    /// `GVR` (sans la sous-ressource).
    #[must_use]
    pub fn gvr(&self) -> GroupVersionResource {
        GroupVersionResource::gvr(&self.g, &self.v, &self.r)
    }

    /// `GVK` : k9s met la ressource à la place du kind.
    #[must_use]
    pub fn gvk(&self) -> GroupVersionKind {
        GroupVersionKind::gvk(&self.g, &self.v, &self.r)
    }

    /// `GR` : groupe et ressource.
    #[must_use]
    pub fn gr(&self) -> (&str, &str) {
        (&self.g, &self.r)
    }

    /// `IsK8sRes` : une vraie ressource k8s (contient `/`, pas d'espace) ou une pseudo-ressource réservée.
    #[must_use]
    pub fn is_k8s_res(&self) -> bool {
        let raw = &self.raw;
        (!raw.contains(' ') && raw.contains('/') && !raw.contains(" /"))
            || RESERVED.contains(&raw.as_str())
    }

    /// `IsAlias`.
    #[must_use]
    pub fn is_alias(&self) -> bool {
        !self.is_k8s_res()
    }

    /// `IsDecodable` : seuls les secrets ont une vue décodée.
    #[must_use]
    pub fn is_decodable(&self) -> bool {
        self.raw == known::SEC
    }

    /// Vrai si ce `Gvr` vient de la chaîne `raw` (remplace la comparaison de pointeurs du Go).
    #[must_use]
    pub fn is(&self, raw: &str) -> bool {
        self.raw == raw
    }
}

impl From<String> for Gvr {
    fn from(s: String) -> Self {
        Self::new(&s)
    }
}

impl From<&str> for Gvr {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

impl From<Gvr> for String {
    fn from(g: Gvr) -> Self {
        g.raw
    }
}

impl fmt::Display for Gvr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

/// `GVRs.Less` : tri naturel sur le groupe seul. Le Go utilise `sort.Sort` (instable) ; ici le tri
/// est stable, l'ordre entre groupes égaux est celui d'entrée.
pub fn sort_by_group(gvrs: &mut [Gvr]) {
    gvrs.sort_by(|a, b| natural_compare(&a.g, &b.g));
}

/// Les chaînes des GVR connus de k9s (`gvrs.go`). `Gvr::new(known::POD)` construit la valeur.
pub mod known {
    #![allow(missing_docs)]
    pub const DP: &str = "apps/v1/deployments";
    pub const STS: &str = "apps/v1/statefulsets";
    pub const DS: &str = "apps/v1/daemonsets";
    pub const RS: &str = "apps/v1/replicasets";
    pub const RC: &str = "v1/replicationcontrollers";
    pub const SA: &str = "v1/serviceaccounts";
    pub const PVC: &str = "v1/persistentvolumeclaims";
    pub const PV: &str = "v1/persistentvolumes";
    pub const CM: &str = "v1/configmaps";
    pub const SEC: &str = "v1/secrets";
    pub const EV: &str = "events.k8s.io/v1/events";
    pub const EP: &str = "v1/endpoints";
    pub const POD: &str = "v1/pods";
    pub const NS: &str = "v1/namespaces";
    pub const NODE: &str = "v1/nodes";
    pub const SVC: &str = "v1/services";
    pub const EPS: &str = "discovery.k8s.io/v1/endpointslices";
    pub const HPA: &str = "autoscaling/v1/horizontalpodautoscalers";
    pub const CJ: &str = "batch/v1/cronjobs";
    pub const JOB: &str = "batch/v1/jobs";
    pub const CRD: &str = "apiextensions.k8s.io/v1/customresourcedefinitions";
    pub const PC: &str = "scheduling.k8s.io/v1/priorityclasses";
    pub const NP: &str = "networking.k8s.io/v1/networkpolicies";
    pub const SC: &str = "storage.k8s.io/v1/storageclasses";
    pub const PDB: &str = "policy/v1/poddisruptionbudgets";
    pub const PSP: &str = "policy/v1beta1/podsecuritypolicies";
    pub const ING: &str = "networking.k8s.io/v1/ingresses";
    pub const NMX: &str = "metrics.k8s.io/v1beta1/nodes";
    pub const PMX: &str = "metrics.k8s.io/v1beta1/pods";
    pub const CPU: &str = "cpu";
    pub const MEM: &str = "memory";
    pub const WK: &str = "workloads";
    pub const CO: &str = "containers";
    pub const CT: &str = "contexts";
    pub const REF: &str = "references";
    pub const PU: &str = "pulses";
    pub const SCN: &str = "scans";
    pub const DIR: &str = "dirs";
    pub const PF: &str = "portforwards";
    pub const SD: &str = "screendumps";
    pub const BE: &str = "benchmarks";
    pub const ALI: &str = "aliases";
    pub const X: &str = "xrays";
    pub const HLP: &str = "help";
    pub const Q: &str = "quit";
    pub const HM: &str = "helm";
    pub const HMH: &str = "helm-history";
    pub const RBAC: &str = "rbac";
    pub const POL: &str = "policy";
    pub const USR: &str = "users";
    pub const GRP: &str = "groups";
    pub const CR: &str = "rbac.authorization.k8s.io/v1/clusterroles";
    pub const CRB: &str = "rbac.authorization.k8s.io/v1/clusterrolebindings";
    pub const RO: &str = "rbac.authorization.k8s.io/v1/roles";
    pub const ROB: &str = "rbac.authorization.k8s.io/v1/rolebindings";
}

/// `reservedGVRs` : pseudo-ressources k9s traitées comme des ressources, pas comme des alias.
const RESERVED: &[&str] = &[
    known::CPU,
    known::MEM,
    known::WK,
    known::CO,
    known::CT,
    known::REF,
    known::PU,
    known::SCN,
    known::DIR,
    known::PF,
    known::SD,
    known::BE,
    known::ALI,
    known::X,
    known::HLP,
    known::Q,
    known::HM,
    known::HMH,
    known::RBAC,
    known::POL,
    known::USR,
    known::GRP,
];

/// `Can` : les verbes `verbs` (RBAC) permettent-ils l'action k9s `v` ? `None` (nil en Go) autorise tout.
#[must_use]
pub fn can(verbs: Option<&[String]>, v: &str) -> bool {
    let Some(verbs) = verbs else {
        return true;
    };
    if verbs.is_empty() {
        return false;
    }
    let Some(candidates) = map_verb(v) else {
        tracing::error!(verb = v, "Access verb mapping failed");
        return false;
    };
    verbs.iter().any(|verb| candidates.contains(&verb.as_str()))
}

fn map_verb(v: &str) -> Option<&'static [&'static str]> {
    match v {
        "describe" => Some(&["get"]),
        "view" => Some(&["get", "list"]),
        "delete" => Some(&["delete"]),
        "edit" => Some(&["patch", "update"]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_semantics_replace_interning() {
        assert_eq!(Gvr::new("v1/pods"), Gvr::new(known::POD));
        assert!(Gvr::new("helm").is(known::HM));
    }

    #[test]
    fn sort_by_group_is_natural_and_stable() {
        let mut gg = vec![
            Gvr::new(known::POD),
            Gvr::new(known::SVC),
            Gvr::new(known::DP),
        ];
        sort_by_group(&mut gg);
        assert_eq!(
            gg,
            vec![
                Gvr::new(known::POD),
                Gvr::new(known::SVC),
                Gvr::new(known::DP)
            ]
        );
        let mut gg = vec![Gvr::new("g10/v1/a"), Gvr::new("g2/v1/b")];
        sort_by_group(&mut gg);
        assert_eq!(gg[0].as_str(), "g2/v1/b");
    }

    #[test]
    fn serde_as_string() {
        let g: Gvr = serde_json::from_str("\"apps/v1/deployments:scale\"").unwrap_or_default();
        assert_eq!(g.sub_resource(), "scale");
        assert_eq!(
            serde_json::to_string(&g).unwrap_or_default(),
            "\"apps/v1/deployments:scale\""
        );
    }
}
