//! La vraie source de données des navigateurs : les stores de `k9s-watch` pour les pods et les
//! ressources à renderer natif ([`NativeRenderer`] : deployments, services, namespaces…), une
//! Table côté serveur pour le reste (dont les événements, comme en Go), relue à chaque
//! rafraîchissement dans une tâche tokio.
//!
//! Sélecteur de champs (`KeyFields`) : sur les pods, filtré côté cache sur `spec.nodeName`,
//! comme `dao.Pod.List` (le store de tous les namespaces sert les pods d'un nœud, pas de watch
//! dédié) ; sur une Table, passé au serveur comme `dao.Table.List`.
//!
//! Objets entiers ([`DataSource::get`]) : `Registry::get_wait` (`Factory.Get` avec attente), lancé
//! dans une tâche tokio ; la réponse attend le tick suivant de la vue.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use k9s_kube::{ApiClient, Config, Gvr, Table, TableRequest, known, list_table};
use k9s_render::NativeRenderer;
use k9s_tui::views::{DataSource, Fetch, Fetched, Got, Payload, Query};
use k9s_watch::Registry;
use kube::core::DynamicObject;
use tokio::runtime::Handle;

/// Une réponse plus vieille que ça est jetée et redemandée (vue rouverte plus tard).
const STALE: Duration = Duration::from_secs(5);

/// L'état d'une requête de Table.
enum Slot {
    /// Partie, pas encore revenue.
    InFlight,
    /// Revenue à cet instant.
    Done(Instant, Result<Table, String>),
}

type Slots = Arc<Mutex<HashMap<String, Slot>>>;

/// L'état d'une lecture d'objet.
enum GetSlot {
    /// Partie, pas encore revenue.
    InFlight,
    /// Revenue.
    Done(Result<Arc<DynamicObject>, String>),
}

type GetSlots = Arc<Mutex<HashMap<String, GetSlot>>>;

/// La source branchée sur le cluster.
pub struct KubeSource {
    registry: Registry,
    api: Arc<ApiClient>,
    rt: Handle,
    slots: Slots,
    gets: GetSlots,
    /// Change à chaque changement de contexte : une Table partie avant est jetée au retour.
    generation: Arc<AtomicU64>,
}

impl std::fmt::Debug for KubeSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KubeSource").finish_non_exhaustive()
    }
}

impl KubeSource {
    /// Une source sur `registry` ; les Tables partent sur `rt`.
    #[must_use]
    pub fn new(registry: Registry, rt: Handle) -> Self {
        let api = Arc::clone(registry.client());
        Self {
            registry,
            api,
            rt,
            slots: Arc::default(),
            gets: Arc::default(),
            generation: Arc::default(),
        }
    }

    /// Changement de contexte : les Tables reçues ou en vol viennent de l'ancien cluster.
    pub fn reset(&self) {
        let mut slots = lock(&self.slots);
        self.generation.fetch_add(1, Ordering::SeqCst);
        slots.clear();
        lock(&self.gets).clear();
    }

    fn spawn_table(&self, key: String, q: &Query) {
        let api = Arc::clone(&self.api);
        let slots = Arc::clone(&self.slots);
        let generation = Arc::clone(&self.generation);
        let born = generation.load(Ordering::SeqCst);
        let mut req = TableRequest::new(q.gvr.clone(), &q.ns);
        req.label_selector = q.labels.as_ref().map(ToString::to_string);
        req.field_selector.clone_from(&q.fields);
        self.rt.spawn(async move {
            let timeout = api.with_config(Config::call_timeout);
            let res = match api.dial().await {
                Ok(c) => match tokio::time::timeout(timeout, list_table(&c, &req)).await {
                    Ok(r) => r.map_err(|e| e.to_string()),
                    Err(_) => Err(format!("list {} timed out after {timeout:?}", req.gvr)),
                },
                Err(e) => Err(e.to_string()),
            };
            if let Err(e) = &res {
                tracing::warn!(gvr = %req.gvr, ns = %req.namespace, error = %e, "Table list failed");
            }
            let mut slots = lock(&slots);
            if generation.load(Ordering::SeqCst) == born {
                slots.insert(key, Slot::Done(Instant::now(), res));
            }
        });
    }
}

fn lock<T>(s: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    s.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `labels.ConvertSelectorToLabelsMap` : `k=v,k2==v2` en paires.
///
/// # Errors
/// Une paire sans `=`.
fn fields_map(sel: &str) -> Result<HashMap<&str, &str>, String> {
    sel.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p
                .split_once("==")
                .or_else(|| p.split_once('='))
                .ok_or_else(|| format!("invalid selector: {sel}"))?;
            Ok((k.trim(), v.trim()))
        })
        .collect()
}

/// `dao.Pod.List` : avec `spec.nodeName=<nœud>`, seuls restent les pods de ce nœud.
///
/// # Errors
/// Sélecteur de champs illisible.
pub fn filter_pods_by_node(
    objects: Vec<Arc<DynamicObject>>,
    fields: Option<&str>,
) -> Result<Vec<Arc<DynamicObject>>, String> {
    let fsel = fields_map(fields.unwrap_or_default())?;
    let Some(node) = fsel.get("spec.nodeName").filter(|n| !n.is_empty()) else {
        return Ok(objects);
    };
    Ok(objects
        .into_iter()
        .filter(|o| {
            o.data
                .get("spec")
                .and_then(|s| s.get("nodeName"))
                .and_then(serde_json::Value::as_str)
                == Some(*node)
        })
        .collect())
}

impl DataSource for KubeSource {
    fn fetch(&self, q: &Query) -> Fetch {
        if q.gvr.is(known::POD) || NativeRenderer::for_gvr(&q.gvr).is_some() {
            let snap = self.registry.list(&q.gvr, &q.ns, q.labels.as_ref());
            let objects = if q.gvr.is(known::POD) {
                match filter_pods_by_node(snap.objects, q.fields.as_deref()) {
                    Ok(oo) => oo,
                    Err(e) => return Fetch::Failed(e),
                }
            } else {
                snap.objects
            };
            return Fetch::Ready(Fetched {
                payload: Payload::Objects(objects),
                synced: snap.status.synced,
                error: snap.status.error.map(|e| e.message),
            });
        }
        let key = q.key();
        let mut slots = lock(&self.slots);
        match slots.remove(&key) {
            Some(Slot::Done(at, res)) if at.elapsed() < STALE => match res {
                Ok(t) => Fetch::Ready(Fetched {
                    payload: Payload::Table(t),
                    synced: true,
                    error: None,
                }),
                Err(e) => Fetch::Failed(e),
            },
            Some(Slot::InFlight) => {
                slots.insert(key, Slot::InFlight);
                Fetch::Pending
            }
            Some(Slot::Done(..)) | None => {
                slots.insert(key.clone(), Slot::InFlight);
                drop(slots);
                self.spawn_table(key, q);
                Fetch::Pending
            }
        }
    }

    fn get(&self, gvr: &Gvr, path: &str) -> Got {
        let key = format!("{gvr}|{path}");
        let mut gets = lock(&self.gets);
        match gets.remove(&key) {
            Some(GetSlot::Done(Ok(o))) => Got::Ready(o),
            Some(GetSlot::Done(Err(e))) => Got::Failed(e),
            Some(GetSlot::InFlight) => {
                gets.insert(key, GetSlot::InFlight);
                Got::Pending
            }
            None => {
                gets.insert(key.clone(), GetSlot::InFlight);
                drop(gets);
                let registry = self.registry.clone();
                let gets = Arc::clone(&self.gets);
                let generation = Arc::clone(&self.generation);
                let born = generation.load(Ordering::SeqCst);
                let (gvr, path) = (gvr.clone(), path.to_owned());
                self.rt.spawn(async move {
                    let res = registry
                        .get_wait(&gvr, &path)
                        .await
                        .map_err(|e| e.to_string());
                    if let Err(e) = &res {
                        tracing::warn!(gvr = %gvr, path, error = %e, "Get failed");
                    }
                    let mut gets = lock(&gets);
                    if generation.load(Ordering::SeqCst) == born {
                        gets.insert(key, GetSlot::Done(res));
                    }
                });
                Got::Pending
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pod(name: &str, node: Option<&str>) -> Arc<DynamicObject> {
        let mut spec = serde_json::json!({"containers": []});
        if let Some(n) = node {
            spec["nodeName"] = serde_json::json!(n);
        }
        let v = serde_json::json!({
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": name, "namespace": "ns"},
            "spec": spec,
        });
        Arc::new(serde_json::from_value(v).expect("pod"))
    }

    fn names(oo: &[Arc<DynamicObject>]) -> Vec<&str> {
        oo.iter()
            .filter_map(|o| o.metadata.name.as_deref())
            .collect()
    }

    #[test]
    fn pods_d_un_noeud() {
        let all = vec![pod("a", Some("n1")), pod("b", Some("n2")), pod("c", None)];
        let got = filter_pods_by_node(all.clone(), Some("spec.nodeName=n1")).expect("filtre");
        assert_eq!(names(&got), ["a"]);
        let got = filter_pods_by_node(all.clone(), Some("spec.nodeName==n2")).expect("filtre");
        assert_eq!(names(&got), ["b"]);
        // Sans sélecteur, ou sans `spec.nodeName` : tout passe, comme en Go.
        assert_eq!(
            filter_pods_by_node(all.clone(), None).expect("tout").len(),
            3
        );
        let got = filter_pods_by_node(all.clone(), Some("status.phase=Running")).expect("tout");
        assert_eq!(got.len(), 3);
        assert!(filter_pods_by_node(all, Some("spec.nodeName")).is_err());
    }
}
