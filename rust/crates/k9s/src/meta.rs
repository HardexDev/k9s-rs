//! Les métadonnées des ressources (`dao/registry.go`, `ResourceMetas`) et la définition des
//! alias qui en découle (`dao.Alias.load`).
//!
//! Non porté : `loadCRDs` (propriétés tirées des CRD : colonnes, version servie) ; les CRD
//! viennent seulement de la discovery.

use std::collections::BTreeMap;

use k8s_openapi::apimachinery::pkg::apis::meta::v1::APIResourceList;
use k9s_config::alias::Aliases;
use k9s_kube::{Gvr, known};

/// `crdCat`.
pub const CRD_CAT: &str = "crd";
/// `k9sCat`.
pub const K9S_CAT: &str = "k9s";
/// `helmCat`.
pub const HELM_CAT: &str = "helm";
/// `scaleCat`.
pub const SCALE_CAT: &str = "scale";

/// `stdGroups`.
const STD_GROUPS: [&str; 11] = [
    "apps/v1",
    "autoscaling/v1",
    "autoscaling/v2",
    "autoscaling/v2beta1",
    "autoscaling/v2beta2",
    "batch/v1",
    "batch/v1beta1",
    "extensions/v1beta1",
    "policy/v1beta1",
    "policy/v1",
    "v1",
];

/// `scalableRes`.
const SCALABLE: [&str; 4] = [known::DP, known::STS, known::RS, known::RC];

/// `deprecatedGVRs`.
const DEPRECATED: [&str; 2] = ["v1/events", "extensions/v1beta1/ingresses"];

/// Ce que k9s sait d'une ressource (`metav1.APIResource`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResourceMeta {
    /// Le nom au pluriel (`pods`).
    pub name: String,
    /// Le nom au singulier.
    pub singular: String,
    /// Le `Kind`.
    pub kind: String,
    /// Le groupe.
    pub group: String,
    /// Ressource namespacée.
    pub namespaced: bool,
    /// Noms courts.
    pub short_names: Vec<String>,
    /// Catégories (`crd`, `k9s`, `helm`, `scale`…).
    pub categories: Vec<String>,
    /// Verbes de la discovery (`Verbs`) ; `None` pour les pseudo-ressources de k9s.
    pub verbs: Option<Vec<String>>,
}

impl ResourceMeta {
    fn k9s(name: &str, kind: &str, singular: &str, namespaced: bool, short: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            singular: singular.to_owned(),
            kind: kind.to_owned(),
            group: String::new(),
            namespaced,
            short_names: short.iter().map(|s| (*s).to_owned()).collect(),
            categories: vec![K9S_CAT.to_owned()],
            verbs: None,
        }
    }

    fn with_cat(mut self, cat: &str) -> Self {
        self.categories = vec![cat.to_owned()];
        self
    }

    /// `IsK9sMeta`.
    #[must_use]
    pub fn is_k9s(&self) -> bool {
        self.categories.iter().any(|c| c == K9S_CAT)
    }

    /// `IsK8sMeta` : ni k9s, ni helm.
    #[must_use]
    pub fn is_k8s(&self) -> bool {
        !self
            .categories
            .iter()
            .any(|c| c == K9S_CAT || c == HELM_CAT)
    }

    /// `IsCRD`.
    #[must_use]
    pub fn is_crd(&self) -> bool {
        self.categories.iter().any(|c| c == CRD_CAT)
    }
}

/// `isStandardGroup`.
fn is_standard_group(gv: &str) -> bool {
    STD_GROUPS.contains(&gv) || gv.contains(".k8s.io")
}

/// Les métadonnées connues, par GVR. Triées : en Go, `AllGVRs` parcourt une map (ordre aléatoire).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metas(BTreeMap<String, ResourceMeta>);

impl Metas {
    /// `LoadResources` : ressources préférées du serveur, puis pseudo-ressources de k9s.
    #[must_use]
    pub fn load(preferred: &[APIResourceList]) -> Self {
        let mut m = Self::default();
        m.load_preferred(preferred);
        m.load_non_resource();
        m
    }

    /// `loadPreferred`.
    fn load_preferred(&mut self, rr: &[APIResourceList]) {
        for r in rr {
            for res in &r.resources {
                let gvr = Gvr::from_gv_and_r(&r.group_version, &res.name);
                if DEPRECATED.contains(&gvr.to_string().as_str()) || gvr.v().is_empty() {
                    continue;
                }
                let mut singular = res.singular_name.clone();
                if singular.is_empty() {
                    singular = res.kind.to_lowercase();
                }
                let mut categories = res.categories.clone().unwrap_or_default();
                if !is_standard_group(&r.group_version) {
                    categories.push(CRD_CAT.to_owned());
                }
                if SCALABLE.iter().any(|s| gvr.is(s)) {
                    categories.push(SCALE_CAT.to_owned());
                }
                let meta = ResourceMeta {
                    name: res.name.clone(),
                    singular,
                    kind: res.kind.clone(),
                    group: gvr.g().to_owned(),
                    namespaced: res.namespaced,
                    short_names: res.short_names.clone().unwrap_or_default(),
                    categories,
                    verbs: Some(res.verbs.clone()),
                };
                self.0.insert(gvr.to_string(), meta);
            }
        }
    }

    /// `loadNonResource` : `loadK9s`, `loadRBAC`, `loadHelm`.
    fn load_non_resource(&mut self) {
        let k = ResourceMeta::k9s;
        let rows = [
            (
                known::WK,
                k("workloads", "Workload", "workload", true, &["wk"]),
            ),
            (
                known::PU,
                k("pulses", "Pulse", "pulse", false, &["hz", "pu"]),
            ),
            (known::DIR, k("dirs", "Dir", "dir", false, &[])),
            (known::X, k("xrays", "XRays", "xray", false, &[])),
            (
                known::REF,
                k("references", "References", "reference", false, &[]),
            ),
            (known::ALI, k("aliases", "Aliases", "alias", false, &[])),
            (
                known::CT,
                k(known::CT, "Contexts", "context", false, &["ctx"]),
            ),
            (
                known::SD,
                k("screendumps", "ScreenDumps", "screendump", false, &["sd"]),
            ),
            (
                known::BE,
                k("benchmarks", "Benchmarks", "benchmark", false, &["be"]),
            ),
            (
                known::PF,
                k("portforwards", "PortForwards", "portforward", true, &["pf"]),
            ),
            (
                known::CO,
                k("containers", "Containers", "container", false, &[]),
            ),
            (known::SCN, k("scans", "Scans", "scan", false, &[])),
            (known::RBAC, k("rbacs", "Rules", "", false, &[])),
            (known::POL, k("policies", "Rules", "", true, &[])),
            (known::USR, k("users", "User", "", false, &[])),
            (known::GRP, k("groups", "Group", "", false, &[])),
            (
                known::HM,
                k("helm", "Helm", "", true, &[]).with_cat(HELM_CAT),
            ),
            (
                known::HMH,
                k("history", "History", "", true, &[]).with_cat(HELM_CAT),
            ),
        ];
        for (gvr, meta) in rows {
            self.0.insert(gvr.to_owned(), meta);
        }
    }

    /// `MetaFor`.
    #[must_use]
    pub fn get(&self, gvr: &str) -> Option<&ResourceMeta> {
        self.0.get(gvr)
    }

    /// Les GVR connus, triés.
    pub fn gvrs(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// `Alias.load` (après `Aliases.Load`) : chaque ressource k8s reçoit ses noms comme alias,
    /// sans écraser ceux des fichiers ; les CRD passent après les ressources standard.
    pub fn define_aliases(&self, a: &mut Aliases) {
        let mut crds = Vec::new();
        for (raw, meta) in &self.0 {
            if meta.is_k9s() {
                continue;
            }
            if meta.is_crd() {
                crds.push((raw, meta));
                continue;
            }
            let gvr = Gvr::new(raw);
            a.define(raw, &[&gvr.as_resource_name()]);
            if is_standard_group(&gvr.gv_sub()) && gvr.g() != "metrics.k8s.io" {
                a.define(raw, &[&meta.name, &meta.singular]);
            }
            let short: Vec<&str> = meta.short_names.iter().map(String::as_str).collect();
            a.define(raw, &short);
            a.define(raw, &[raw]);
        }
        for (raw, meta) in crds {
            a.define(raw, &[&meta.kind.to_lowercase(), &meta.name]);
            a.define(raw, &[&meta.singular]);
            let short: Vec<&str> = meta.short_names.iter().map(String::as_str).collect();
            a.define(raw, &short);
            a.define(raw, &[raw]);
            a.define(raw, &[&format!("{}.{}", meta.name, meta.group)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::APIResource;

    use super::*;

    fn res(name: &str, kind: &str, namespaced: bool, short: &[&str]) -> APIResource {
        APIResource {
            name: name.to_owned(),
            kind: kind.to_owned(),
            namespaced,
            short_names: Some(short.iter().map(|s| (*s).to_owned()).collect()),
            ..APIResource::default()
        }
    }

    fn list(gv: &str, rr: Vec<APIResource>) -> APIResourceList {
        APIResourceList {
            group_version: gv.to_owned(),
            resources: rr,
        }
    }

    pub(crate) fn sample() -> Metas {
        Metas::load(&[
            list(
                "v1",
                vec![
                    res("pods", "Pod", true, &["po"]),
                    res("nodes", "Node", false, &["no"]),
                    res("events", "Event", true, &["ev"]),
                    res("configmaps", "ConfigMap", true, &["cm"]),
                    res("namespaces", "Namespace", false, &["ns"]),
                ],
            ),
            list(
                "apps/v1",
                vec![res("deployments", "Deployment", true, &["deploy"])],
            ),
            list(
                "events.k8s.io/v1",
                vec![res("events", "Event", true, &["ev"])],
            ),
            list(
                "metrics.k8s.io/v1beta1",
                vec![res("pods", "PodMetrics", true, &[])],
            ),
            list("acme.io/v1", vec![res("widgets", "Widget", true, &["wd"])]),
        ])
    }

    #[test]
    fn metas_comme_go() {
        let m = sample();
        assert!(m.get("v1/events").is_none(), "v1/events est déprécié");
        let dp = m.get(known::DP).expect("deployments");
        assert_eq!(
            dp.singular, "deployment",
            "singulier par défaut : kind en minuscules"
        );
        assert!(dp.categories.contains(&SCALE_CAT.to_owned()));
        assert!(m.get("acme.io/v1/widgets").expect("crd").is_crd());
        assert!(!m.get(known::POD).expect("pods").is_crd());
        assert!(m.get(known::CT).expect("contexts").is_k9s());
        assert!(!m.get(known::HM).expect("helm").is_k8s());
    }

    #[test]
    fn alias_definis_depuis_la_discovery() {
        let m = sample();
        let mut a = Aliases::new();
        a.load_default_aliases();
        a.define("v1/pods", &["mine"]);
        a.define("v1/configmaps", &["cm"]);
        m.define_aliases(&mut a);
        assert_eq!(a.get("po"), Some("v1/pods"));
        assert_eq!(a.get("pod"), Some("v1/pods"));
        assert_eq!(
            a.get("pods"),
            Some("v1/pods"),
            "metrics.k8s.io ne prend pas « pods »"
        );
        assert_eq!(a.get("mine"), Some("v1/pods"));
        assert_eq!(a.get("deploy"), Some(known::DP));
        assert_eq!(a.get("deployments"), Some(known::DP));
        assert_eq!(a.get("deployments.v1.apps"), Some(known::DP));
        assert_eq!(a.get("apps/v1/deployments"), Some(known::DP));
        assert_eq!(a.get("ev"), Some(known::EV));
        assert_eq!(a.get("widget"), Some("acme.io/v1/widgets"));
        assert_eq!(a.get("wd"), Some("acme.io/v1/widgets"));
        assert_eq!(a.get("widgets.acme.io"), Some("acme.io/v1/widgets"));
        assert_eq!(
            a.get("ctx"),
            Some(known::CT),
            "alias par défaut, pas de la meta k9s"
        );
        assert_eq!(a.get("hz"), Some(known::PU));
    }
}
