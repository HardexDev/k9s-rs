//! Entrée sur une ligne : `enterCmd` et les `SetEnterFn` des vues de `internal/view`.
//!
//! | Ressource | Go | Ici |
//! |---|---|---|
//! | pods | `Pod.showContainers` | la vue des conteneurs du pod |
//! | containers | `Container.viewLogs` | les logs du conteneur |
//! | deployments, statefulsets, daemonsets, replicasets, jobs | `showPodsFromSelector` | les pods du `spec.selector` |
//! | services | `Service.showPods` | les pods de `spec.selector` (sauf `ExternalName`) |
//! | nodes | `Node.showPods` | les pods du nœud, tous namespaces (`spec.nodeName=<nœud>`) |
//! | cronjobs | `CronJob.showJobs` | les jobs dont le cronjob est propriétaire |
//! | customresourcedefinitions | `CRD.showCRD` | la liste des ressources de la CRD |
//! | le reste | `describeResource` | describe |
//!
//! Les workloads et les services n'arrivent ici qu'en Table (métadonnées partielles) : leur
//! sélecteur est lu sur l'objet entier, demandé à la source ([`DataSource::get`], `Factory.Get`).
//! La réponse peut tarder : Entrée est alors retenue et reprise à chaque tick.
//!
//! Avant tout cela, un saut personnalisé de la ressource (`CustomJumps`) l'emporte
//! ([`super::jump`]).
//!
//! Non portée : la vue des règles RBAC (`showRules` des rôles et de leurs liaisons : describe
//! ici).

use std::sync::Arc;

use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use k9s_cmd::labels::Selector;
use k9s_kube::{Gvr, known, namespaced};
use kube::core::DynamicObject;
use serde_json::Value;

use super::jump::Need;
use super::{Browser, Spec, label_selector_string};
use crate::app::Cmd;
use crate::flash::FlashLevel;
use crate::view::Effect;
use crate::views::details::DetailKind;

/// Que fait Entrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Enter {
    /// `describeResource`.
    Describe,
    /// `Pod.showContainers`.
    Containers,
    /// `Container.viewLogs`.
    ContainerLogs,
    /// `showPodsFromSelector` (workloads) et `Service.showPods` : il faut l'objet entier.
    ShowPods,
    /// `Node.showPods`.
    NodePods,
    /// `CronJob.showJobs`.
    Jobs,
    /// `CRD.showCRD`.
    Crd,
    /// `Alias.gotoCmd`.
    Goto,
    /// `Namespace.switchNs` : les pods du namespace.
    SwitchNs,
    /// `Context.useCtx`.
    UseContext,
}

/// Les workloads dont Entrée montre les pods du sélecteur.
const SELECTOR_KINDS: [&str; 6] = [
    known::DP,
    known::STS,
    known::DS,
    known::RS,
    known::JOB,
    known::SVC,
];

impl Enter {
    /// Le comportement d'Entrée d'une ressource (les vues de `registrar.go`).
    pub(super) fn for_gvr(gvr: &Gvr) -> Self {
        if gvr.is(known::POD) {
            Self::Containers
        } else if gvr.is(known::CO) {
            Self::ContainerLogs
        } else if SELECTOR_KINDS.iter().any(|k| gvr.is(k)) {
            Self::ShowPods
        } else if gvr.is(known::NODE) {
            Self::NodePods
        } else if gvr.is(known::CJ) {
            Self::Jobs
        } else if gvr.is(known::CRD) {
            Self::Crd
        } else {
            Self::Describe
        }
    }
}

/// Le sélecteur de pods d'un objet : `spec.selector` en map pour un service
/// (`labels.SelectorFromSet`), en `LabelSelector` sinon (`LabelSelectorAsSelector`).
///
/// # Errors
/// Service `ExternalName` ou sans sélecteur (avertissements du Go), sélecteur illisible.
fn pod_selector(
    gvr: &Gvr,
    path: &str,
    o: &DynamicObject,
) -> Result<Selector, (FlashLevel, String)> {
    let spec = o.data.get("spec").unwrap_or(&Value::Null);
    let sel = spec.get("selector").filter(|s| !s.is_null());
    let text = if gvr.is(known::SVC) {
        if spec.get("type").and_then(Value::as_str) == Some("ExternalName") {
            return Err((
                FlashLevel::Warn,
                format!("No matching pods. Service {path} is an external service."),
            ));
        }
        let Some(sel) = sel else {
            return Err((
                FlashLevel::Warn,
                format!("No matching pods. Service {path} does not provide any selectors"),
            ));
        };
        let m: std::collections::BTreeMap<String, String> =
            serde_json::from_value(sel.clone()).map_err(|e| (FlashLevel::Err, e.to_string()))?;
        m.iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    } else {
        let ls: LabelSelector = sel
            .map(|s| serde_json::from_value(s.clone()))
            .transpose()
            .map_err(|e| (FlashLevel::Err, e.to_string()))?
            .unwrap_or_default();
        label_selector_string(&ls)
    };
    Selector::parse(&text).map_err(|e| (FlashLevel::Err, e.to_string()))
}

impl Browser {
    /// `showPods` : les pods de `path` (sélecteur de labels ou de champs), empilés ; le
    /// namespace de `path` devient l'actif (`SetActiveNamespace`).
    fn show_pods(
        &self,
        path: &str,
        labels: Option<Selector>,
        fields: Option<String>,
    ) -> Vec<Effect> {
        let (ns, _) = namespaced(path);
        let spec = Spec {
            filter: labels.as_ref().map(ToString::to_string).unwrap_or_default(),
            labels,
            path: Some(path.to_owned()),
            fields,
            ..Spec::new(Gvr::new(known::POD), "Pod", true, ns)
        };
        vec![
            Effect::Cmd(Cmd::UseNamespace(ns.to_owned())),
            Effect::Push(Box::new(self.child(spec))),
        ]
    }

    /// `enterCmd` : le saut personnalisé de la ressource s'il y en a un, sinon la fonction
    /// d'Entrée de la vue.
    pub(super) fn enter(&mut self) -> Vec<Effect> {
        let Some(path) = self.table.selected_item().map(str::to_owned) else {
            return Vec::new();
        };
        self.pending_enter = None;
        if let Some(rule) = self.jump_rule() {
            return self.custom_jump(&rule, &path);
        }
        match self.enter {
            Enter::Goto => vec![Effect::Cmd(Cmd::Command(Gvr::new(&path).to_string()))],
            Enter::SwitchNs => Self::switch_ns(&path),
            Enter::UseContext => vec![Effect::Cmd(Cmd::UseContext(path))],
            Enter::Describe => self.details(DetailKind::Describe),
            Enter::Containers => self.show_containers(&path),
            Enter::ContainerLogs => self.logs(false),
            Enter::ShowPods => self.resolve_enter(path),
            Enter::NodePods => {
                // La Table donne `-/<nœud>` ; le Go (rendu typé) a le nom seul.
                let node = namespaced(&path).1;
                self.show_pods(node, None, Some(format!("spec.nodeName={node}")))
            }
            Enter::Jobs => self.show_jobs(&path),
            Enter::Crd => vec![Effect::Cmd(Cmd::Push(namespaced(&path).1.to_owned()))],
        }
    }

    /// Reprend une Entrée, un saut ou un Shift-J en attente de son objet (au tick).
    pub(super) fn poll_enter(&mut self) -> Vec<Effect> {
        match self.pending_enter.take() {
            Some((Need::ShowPods, path)) => self.resolve_enter(path),
            Some((Need::Jump, path)) => match self.jump_rule() {
                Some(rule) => self.custom_jump(&rule, &path),
                None => Vec::new(),
            },
            Some((Need::Owner, path)) => self.jump_owner(&path),
            Some((Need::Logs(prev), path)) => self.workload_logs(&path, prev),
            None => Vec::new(),
        }
    }

    /// `Factory.Get` puis `showPods` : l'objet vient du cache du navigateur (rendu typé) s'il y
    /// est, sinon de la source.
    fn resolve_enter(&mut self, path: String) -> Vec<Effect> {
        let o = match self.object(Need::ShowPods, &path) {
            Ok(o) => o,
            Err(e) if e.is_empty() => return Vec::new(),
            Err(e) => return vec![Effect::Flash(FlashLevel::Err, e)],
        };
        match pod_selector(&self.spec.gvr, &path, &o) {
            Ok(sel) => self.show_pods(&path, Some(sel), None),
            Err((level, msg)) => vec![Effect::Flash(level, msg)],
        }
    }

    /// L'objet `path` parmi ceux du dernier rendu typé.
    pub(super) fn cached(&self, path: &str) -> Option<Arc<DynamicObject>> {
        let (ns, name) = namespaced(path);
        self.objects
            .iter()
            .find(|o| {
                o.metadata.name.as_deref() == Some(name)
                    && o.metadata.namespace.as_deref().unwrap_or_default() == ns
            })
            .cloned()
    }

    /// `Pod.showContainers` : la vue des conteneurs du pod, lue dans le cache des pods.
    fn show_containers(&self, path: &str) -> Vec<Effect> {
        let (ns, _) = namespaced(path);
        let spec = Spec {
            path: Some(path.to_owned()),
            verbs: Some(Vec::new()),
            k9s_meta: true,
            ..Spec::new(Gvr::new(known::CO), "Containers", true, ns)
        };
        vec![Effect::Push(Box::new(self.child(spec)))]
    }

    /// `CronJob.showJobs` : les jobs du namespace dont le cronjob est propriétaire ; le namespace
    /// devient l'actif. Le Go lit d'abord le cronjob pour son UID, que la liste des jobs
    /// n'utilise pas (elle filtre sur le nom du propriétaire) : pas de lecture ici.
    fn show_jobs(&self, path: &str) -> Vec<Effect> {
        let (ns, _) = namespaced(path);
        let spec = Spec {
            path: Some(path.to_owned()),
            ..Spec::new(Gvr::new(known::JOB), "Job", true, ns)
        };
        vec![
            Effect::Cmd(Cmd::UseNamespace(ns.to_owned())),
            Effect::Push(Box::new(self.child(spec))),
        ]
    }
}
