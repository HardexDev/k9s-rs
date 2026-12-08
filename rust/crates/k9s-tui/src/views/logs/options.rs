//! Ce qu'on demande au serveur : options d'un flux (`dao/log_options.go`), conteneurs d'un pod
//! (`podLogOptions`, `fetchContainers`, `GetDefaultContainer`) et répartition d'un pod en un flux
//! par conteneur (`Pod.TailLogs`).

use std::collections::BTreeMap;

use k9s_kube::{Gvr, known, namespaced};
use kube::core::DynamicObject;
use serde_json::Value;

use super::item::LogItem;

/// `DefaultContainerAnnotation`.
pub const DEFAULT_CONTAINER_ANNOTATION: &str = "kubectl.kubernetes.io/default-container";
/// `LimitBytes` du mode « head » (`ToPodLogOptions`).
pub const HEAD_LIMIT_BYTES: i64 = 5000;

/// Les options d'un flux de logs (`dao.LogOptions`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogOptions {
    /// `ns/nom` du pod (ou de la ressource parente avant répartition).
    pub path: String,
    /// Conteneur suivi, vide pour tous.
    pub container: String,
    /// Conteneur par défaut (annotation), gardé pour revenir de « tous les conteneurs ».
    pub default_container: String,
    /// Lignes de fin demandées (`tail`).
    pub lines: i64,
    /// Secondes d'historique ; `-1` : seulement la fin (`tail`).
    pub since_seconds: i64,
    /// Début du log (5 000 octets, sans suivre).
    pub head: bool,
    /// Logs du conteneur précédent.
    pub previous: bool,
    /// Le pod n'a qu'un conteneur : pas de préfixe.
    pub single_container: bool,
    /// Plusieurs pods (deployment…) : le nom du pod préfixe chaque ligne.
    pub multi_pods: bool,
    /// Horodatage affiché.
    pub show_timestamp: bool,
    /// Tous les conteneurs.
    pub all_containers: bool,
}

/// Les paramètres de la requête `pods/log` (`v1.PodLogOptions`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogParams {
    /// `container`.
    pub container: Option<String>,
    /// `follow`.
    pub follow: bool,
    /// `timestamps` : toujours demandé, l'affichage le retire au besoin.
    pub timestamps: bool,
    /// `previous`.
    pub previous: bool,
    /// `tailLines`.
    pub tail_lines: Option<i64>,
    /// `sinceSeconds`.
    pub since_seconds: Option<i64>,
    /// `limitBytes`.
    pub limit_bytes: Option<i64>,
}

impl LogOptions {
    /// `Info` : `ns/pod (conteneur)`.
    #[must_use]
    pub fn info(&self) -> String {
        if self.container.is_empty() {
            self.path.clone()
        } else {
            format!("{} ({})", self.path, self.container)
        }
    }

    /// `HasContainer`.
    #[must_use]
    pub const fn has_container(&self) -> bool {
        !self.container.is_empty()
    }

    /// `ToggleAllContainers` : bascule entre le conteneur par défaut et tous.
    pub fn toggle_all_containers(&mut self) {
        if self.single_container {
            return;
        }
        self.all_containers = !self.all_containers;
        if self.all_containers {
            self.default_container = std::mem::take(&mut self.container);
            return;
        }
        if !self.default_container.is_empty() {
            self.container.clone_from(&self.default_container);
        }
    }

    /// `ToPodLogOptions`. `SinceTime` n'est pas porté : en Go il ne sert qu'avec
    /// `sinceSeconds == 0`, valeur que la validation de la config remplace par `-1`.
    #[must_use]
    pub fn to_params(&self) -> LogParams {
        let mut p = LogParams {
            container: self.has_container().then(|| self.container.clone()),
            follow: true,
            timestamps: true,
            previous: self.previous,
            tail_lines: Some(self.lines),
            since_seconds: None,
            limit_bytes: None,
        };
        if self.head {
            p.follow = false;
            p.tail_lines = None;
            p.limit_bytes = Some(HEAD_LIMIT_BYTES);
            return p;
        }
        if self.since_seconds > 0 {
            p.since_seconds = Some(self.since_seconds);
        }
        p
    }

    /// `ToLogItem` : une ligne reçue, avec le pod et le conteneur pour le préfixe.
    #[must_use]
    pub fn to_log_item(&self, text: String) -> LogItem {
        let pod = if self.multi_pods {
            namespaced(&self.path).1.to_owned()
        } else {
            String::new()
        };
        LogItem {
            pod,
            container: self.container.clone(),
            single_container: self.single_container,
            text,
            is_error: false,
        }
    }

    /// `ToErrLogItem` : une erreur du flux, affichée en orange. `now` est l'heure RFC 3339.
    #[must_use]
    pub fn to_err_item(&self, err: &str, now: &str) -> LogItem {
        LogItem {
            text: format!("{now} {err}"),
            is_error: true,
            ..LogItem::default()
        }
    }
}

/// Les conteneurs d'un pod (ou du modèle de pod d'un deployment).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Containers {
    /// `initContainers`.
    pub init: Vec<String>,
    /// `containers`.
    pub main: Vec<String>,
    /// `ephemeralContainers`.
    pub ephemeral: Vec<String>,
    /// Conteneur désigné par l'annotation, s'il existe dans `containers`.
    pub default: Option<String>,
}

fn names(spec: &Value, field: &str) -> Vec<String> {
    spec.get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

impl Containers {
    /// Depuis les annotations de l'objet et une spec de pod (JSON).
    #[must_use]
    pub fn from_spec(annotations: Option<&BTreeMap<String, String>>, spec: &Value) -> Self {
        let main = names(spec, "containers");
        // `GetDefaultContainer` : l'annotation est ignorée si le conteneur n'existe pas.
        let default = annotations
            .and_then(|a| a.get(DEFAULT_CONTAINER_ANNOTATION))
            .filter(|d| main.contains(d))
            .cloned();
        Self {
            init: names(spec, "initContainers"),
            main,
            ephemeral: names(spec, "ephemeralContainers"),
            default,
        }
    }

    /// Nombre total de conteneurs (init et éphémères compris).
    #[must_use]
    pub fn count(&self) -> usize {
        self.init.len() + self.main.len() + self.ephemeral.len()
    }

    /// `fetchContainers(…, true)` : le conteneur par défaut d'abord.
    fn all(&self) -> impl Iterator<Item = &String> {
        self.default
            .iter()
            .chain(
                self.main
                    .iter()
                    .filter(|c| Some(*c) != self.default.as_ref()),
            )
            .chain(&self.init)
            .chain(&self.ephemeral)
    }
}

/// Ce que suivent les flux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogTarget {
    /// Un pod, ses conteneurs déjà connus.
    Pod(Containers),
    /// Les pods d'un sélecteur de labels (`podLogs` d'un deployment) : à lister par la source.
    Pods {
        /// Sélecteur `k=v,…` (les `matchLabels`).
        selector: String,
    },
}

/// Une demande de logs, de la vue d'une ressource vers la vue des logs (`LogsExtender`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRequest {
    /// Les options (sans la config du logger, appliquée à l'ouverture de la vue).
    pub opts: LogOptions,
    /// La cible.
    pub target: LogTarget,
}

/// `podLogOptions`, sans la config du logger.
fn pod_log_options(fqn: &str, cc: &Containers, prev: bool) -> LogOptions {
    let mut o = LogOptions {
        path: fqn.to_owned(),
        single_container: cc.count() == 1,
        previous: prev,
        since_seconds: -1,
        ..LogOptions::default()
    };
    if let Some(d) = &cc.default {
        o.container.clone_from(d);
        o.default_container.clone_from(d);
    } else if let (1, Some(c)) = (cc.count(), cc.all().next()) {
        o.container.clone_from(c);
    } else {
        o.all_containers = true;
    }
    o
}

impl LogRequest {
    /// `Pod.logOptions` : les logs du pod `fqn`.
    #[must_use]
    pub fn for_pod(fqn: &str, pod: &DynamicObject, prev: bool) -> Self {
        let spec = pod.data.get("spec").unwrap_or(&Value::Null);
        let cc = Containers::from_spec(pod.metadata.annotations.as_ref(), spec);
        Self {
            opts: pod_log_options(fqn, &cc, prev),
            target: LogTarget::Pod(cc),
        }
    }

    /// `Container.logOptions` : les logs du conteneur `co` du pod `fqn`, sans préfixe ni
    /// conteneur par défaut (pas de bascule vers tous les conteneurs).
    #[must_use]
    pub fn for_container(fqn: &str, pod: &DynamicObject, co: &str, prev: bool) -> Self {
        let spec = pod.data.get("spec").unwrap_or(&Value::Null);
        let cc = Containers::from_spec(pod.metadata.annotations.as_ref(), spec);
        let opts = LogOptions {
            path: fqn.to_owned(),
            container: co.to_owned(),
            single_container: true,
            previous: prev,
            since_seconds: -1,
            ..LogOptions::default()
        };
        Self {
            opts,
            target: LogTarget::Pod(cc),
        }
    }

    /// Les logs des pods du sélecteur d'un deployment, statefulset, daemonset ou job
    /// (`logOptions` de `dp.go`, `sts.go`, `ds.go`, `job.go` : `podLogOptions` sur le gabarit de
    /// pod, puis `TailLogs` sur `matchLabels`) ou d'un service (`LogsExtender` sans options :
    /// `buildLogOpts`, tous les conteneurs ; `Service.TailLogs` sur `spec.selector`).
    ///
    /// # Errors
    /// Pas de sélecteur : le message de `TailLogs` de la ressource.
    pub fn for_workload(
        gvr: &Gvr,
        fqn: &str,
        obj: &DynamicObject,
        prev: bool,
    ) -> Result<Self, String> {
        let spec = obj.data.get("spec").unwrap_or(&Value::Null);
        let svc = gvr.is(known::SVC);
        let sel = spec.get("selector");
        let sel = if svc {
            sel
        } else {
            sel.and_then(|s| s.get("matchLabels"))
        };
        let labels: BTreeMap<String, String> = sel
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        if labels.is_empty() {
            return Err(if svc {
                format!("no valid selector found on Service {fqn}")
            } else if gvr.is(known::STS) {
                format!("no valid selector found on statefulset: {fqn}")
            } else if gvr.is(known::DS) {
                format!("no valid selector found on daemonset {fqn:?}")
            } else if gvr.is(known::JOB) {
                format!("no valid selector found for job: {fqn}")
            } else {
                format!("no valid selector found on deployment: {fqn}")
            });
        }
        let opts = if svc {
            LogOptions {
                path: fqn.to_owned(),
                previous: prev,
                since_seconds: -1,
                all_containers: true,
                ..LogOptions::default()
            }
        } else {
            let template = spec
                .get("template")
                .and_then(|t| t.get("spec"))
                .unwrap_or(&Value::Null);
            let cc = Containers::from_spec(obj.metadata.annotations.as_ref(), template);
            pod_log_options(fqn, &cc, prev)
        };
        let selector = labels
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",");
        Ok(Self {
            opts,
            target: LogTarget::Pods { selector },
        })
    }
}

/// `Pod.TailLogs` : un jeu d'options par flux à ouvrir pour ce pod.
#[must_use]
pub fn pod_streams(opts: &LogOptions, cc: &Containers) -> Vec<LogOptions> {
    let mut opts = opts.clone();
    if cc.count() == 1 {
        opts.single_container = true;
    }
    if let Some(d) = &cc.default
        && !opts.all_containers
    {
        opts.default_container.clone_from(d);
        return vec![opts];
    }
    if opts.has_container() && !opts.all_containers {
        return vec![opts];
    }
    cc.init
        .iter()
        .chain(&cc.main)
        .chain(&cc.ephemeral)
        .map(|c| {
            let mut o = opts.clone();
            o.container.clone_from(c);
            o
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pod(annotations: &[(&str, &str)], spec: Value) -> DynamicObject {
        let mut o: DynamicObject = serde_json::from_value(serde_json::json!({
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": "p", "namespace": "ns"},
            "spec": spec,
        }))
        .expect("pod");
        if !annotations.is_empty() {
            o.metadata.annotations = Some(
                annotations
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
            );
        }
        o
    }

    fn spec(main: &[&str], init: &[&str]) -> Value {
        let cc = |nn: &[&str]| {
            nn.iter()
                .map(|n| serde_json::json!({"name": n}))
                .collect::<Vec<_>>()
        };
        serde_json::json!({"containers": cc(main), "initContainers": cc(init)})
    }

    #[test]
    fn presets_et_parametres() {
        let mut o = LogOptions {
            lines: 100,
            since_seconds: -1,
            ..LogOptions::default()
        };
        let tail = o.to_params();
        assert_eq!(
            tail,
            LogParams {
                follow: true,
                timestamps: true,
                tail_lines: Some(100),
                ..LogParams::default()
            }
        );
        o.since_seconds = 300;
        let p = o.to_params();
        assert_eq!((p.since_seconds, p.tail_lines), (Some(300), Some(100)));
        o.head = true;
        o.previous = true;
        o.container = "app".into();
        let p = o.to_params();
        assert_eq!(
            p,
            LogParams {
                container: Some("app".into()),
                previous: true,
                timestamps: true,
                limit_bytes: Some(HEAD_LIMIT_BYTES),
                ..LogParams::default()
            }
        );
    }

    #[test]
    fn un_flux_par_conteneur() {
        // Deux conteneurs et un init, pas d'annotation : tous, un flux chacun, init d'abord.
        let r = LogRequest::for_pod("ns/p", &pod(&[], spec(&["a", "b"], &["i"])), false);
        assert!(r.opts.all_containers && !r.opts.single_container);
        let LogTarget::Pod(cc) = &r.target else {
            panic!("pod")
        };
        let ss = pod_streams(&r.opts, cc);
        let names: Vec<_> = ss.iter().map(|o| o.container.as_str()).collect();
        assert_eq!(names, ["i", "a", "b"]);

        // Un seul conteneur : ce conteneur, sans préfixe.
        let r = LogRequest::for_pod("ns/p", &pod(&[], spec(&["a"], &[])), true);
        assert_eq!(
            (r.opts.container.as_str(), r.opts.single_container),
            ("a", true)
        );
        assert!(r.opts.previous);

        // Annotation valide : le conteneur par défaut, bascule possible vers tous.
        let p = pod(
            &[(DEFAULT_CONTAINER_ANNOTATION, "b")],
            spec(&["a", "b"], &[]),
        );
        let mut r = LogRequest::for_pod("ns/p", &p, false);
        assert_eq!(r.opts.container, "b");
        let LogTarget::Pod(cc) = r.target.clone() else {
            panic!("pod")
        };
        assert_eq!(pod_streams(&r.opts, &cc).len(), 1);
        r.opts.toggle_all_containers();
        assert_eq!(
            (r.opts.container.as_str(), r.opts.all_containers),
            ("", true)
        );
        assert_eq!(pod_streams(&r.opts, &cc).len(), 2);
        r.opts.toggle_all_containers();
        assert_eq!(r.opts.container, "b");

        // Annotation vers un conteneur absent : ignorée.
        let p = pod(
            &[(DEFAULT_CONTAINER_ANNOTATION, "x")],
            spec(&["a", "b"], &[]),
        );
        assert!(LogRequest::for_pod("ns/p", &p, false).opts.all_containers);
    }

    #[test]
    fn deployment_par_selecteur() {
        let dp: DynamicObject = serde_json::from_value(serde_json::json!({
            "apiVersion": "apps/v1", "kind": "Deployment",
            "metadata": {"name": "d", "namespace": "ns"},
            "spec": {
                "selector": {"matchLabels": {"app": "x", "tier": "web"}},
                "template": {"spec": spec(&["a"], &[])},
            },
        }))
        .expect("dp");
        let r =
            LogRequest::for_workload(&Gvr::new(known::DP), "ns/d", &dp, false).expect("request");
        assert_eq!(
            r.target,
            LogTarget::Pods {
                selector: "app=x,tier=web".into()
            }
        );
        assert_eq!(r.opts.container, "a");

        let mut o = r.opts;
        o.multi_pods = true;
        o.path = "ns/d-123".into();
        let item = o.to_log_item("t msg".into());
        assert_eq!((item.pod.as_str(), item.container.as_str()), ("d-123", "a"));

        let bare = pod(&[], serde_json::json!({}));
        assert!(LogRequest::for_workload(&Gvr::new(known::DP), "ns/d", &bare, false).is_err());
    }
}
