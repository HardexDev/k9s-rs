//! Rendu des conteneurs d'un pod (`render/container.go`) et leur liste (`dao/container.go`) :
//! conteneurs d'init, principaux puis éphémères, chacun avec son statut, ses sondes, ses
//! ressources et ses ports.
//!
//! Écarts avec le Go :
//! - `spec` ou `status` absent : ils valent leur défaut (le Go décode un `v1.Pod` vide) ;
//! - une quantité invalide est une erreur au rendu de son conteneur, alors que `FromUnstructured`
//!   rejette tout le pod ;
//! - les vendeurs de GPU sont lus dans l'ordre donné (le Go parcourt une map).
//!
//! Non porté : la colonne `PF` marquée `Ⓕ` (port-forward, phase 3) : toujours `●`.

use jiff::Timestamp;
use k8s_openapi::api::core::v1::{Container, ContainerState, ContainerStatus, PodStatus, Probe};
use kube::core::DynamicObject;
use serde::Deserialize;

use crate::Result;
use crate::age::to_age;
use crate::color::{RowStyle, default_colorer};
use crate::header::{AGE_COL, Attrs, Header};
use crate::helpers::{MISSING_VALUE, to_mc, to_mi, to_percentage_str};
use crate::pod::{
    ContainerMetrics, PodMetrics, col, container_requests, decode, default_gpu_vendors,
    extract_gpu, non_empty, quantity, right, right_mx, wide,
};
use crate::renderer::Renderer;
use crate::row::Row;
use crate::row_event::RowEvent;

/// `initIDX`, `mainIDX`, `ephIDX` : préfixe de la colonne `IDX`.
const INIT_IDX: &str = "I";
const MAIN_IDX: &str = "M";
const EPH_IDX: &str = "E";

const FALSE_STR: &str = "false";
const COMPLETED: &str = "Completed";

/// Un conteneur à rendre (`ContainerRes`).
#[derive(Clone, Copy, Debug)]
pub struct ContainerRes<'a> {
    /// La spec du conteneur.
    pub container: &'a Container,
    /// Son statut, s'il y en a un.
    pub status: Option<&'a ContainerStatus>,
    /// Sa consommation, s'il y en a une.
    pub mx: Option<&'a ContainerMetrics>,
    /// `I1`, `M2`, `E1`…
    pub idx: &'a str,
    /// Date de création du pod.
    pub age: Option<Timestamp>,
}

/// Les parties d'une spec de pod que lit la vue des conteneurs. Les éphémères se décodent en
/// `Container`, comme la conversion `v1.Container(EphemeralContainerCommon)` du Go.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Spec {
    init_containers: Vec<Container>,
    containers: Vec<Container>,
    ephemeral_containers: Vec<Container>,
}

/// Les conteneurs d'un pod, décodés une fois (`Container.List` + `fetchPod`).
#[derive(Debug, Default)]
pub struct PodContainers {
    /// `(idx, conteneur, genre)` dans l'ordre du Go : init, principaux, éphémères.
    items: Vec<(String, Container, &'static str)>,
    status: PodStatus,
    age: Option<Timestamp>,
}

impl PodContainers {
    /// Décode les conteneurs et le statut du pod.
    ///
    /// # Errors
    /// La spec ou le statut ne se décodent pas.
    pub fn from_pod(pod: &DynamicObject) -> Result<Self> {
        let spec: Spec = decode(pod, "spec", "pod spec")?;
        let status: PodStatus = decode(pod, "status", "pod status")?;
        let kinds = [
            (INIT_IDX, spec.init_containers),
            (MAIN_IDX, spec.containers),
            (EPH_IDX, spec.ephemeral_containers),
        ];
        let items = kinds
            .into_iter()
            .flat_map(|(kind, cc)| {
                cc.into_iter()
                    .enumerate()
                    .map(move |(i, co)| (format!("{kind}{}", i + 1), co, kind))
            })
            .collect();
        Ok(Self {
            items,
            status,
            age: pod.metadata.creation_timestamp.as_ref().map(|t| t.0),
        })
    }

    /// `makeContainerRes` pour chaque conteneur ; `mx` : les métriques du pod.
    #[must_use]
    pub fn rows<'a>(&'a self, mx: Option<&'a PodMetrics>) -> Vec<ContainerRes<'a>> {
        self.items
            .iter()
            .map(|(idx, co, kind)| ContainerRes {
                container: co,
                status: self.status_of(kind, &co.name),
                mx: mx.and_then(|m| m.containers.iter().find(|c| c.name == co.name)),
                idx,
                age: self.age,
            })
            .collect()
    }

    /// Les noms des conteneurs, dans l'ordre des lignes.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.items.iter().map(|(_, co, _)| co.name.as_str())
    }

    /// `getContainerStatus` : le statut du conteneur `name`, dans la liste de son genre.
    fn status_of(&self, kind: &str, name: &str) -> Option<&ContainerStatus> {
        let st = &self.status;
        let list = match kind {
            MAIN_IDX => st.container_statuses.as_deref(),
            INIT_IDX => st.init_container_statuses.as_deref(),
            _ => st.ephemeral_container_statuses.as_deref(),
        };
        list.unwrap_or_default().iter().find(|cs| cs.name == name)
    }
}

/// `ToContainerState`.
#[must_use]
pub fn to_container_state(s: Option<&ContainerState>) -> String {
    let reason = |r: Option<&String>, dflt: &str| {
        r.filter(|r| !r.is_empty())
            .map_or_else(|| dflt.to_owned(), Clone::clone)
    };
    match s {
        Some(ContainerState {
            waiting: Some(w), ..
        }) => reason(w.reason.as_ref(), "Waiting"),
        Some(ContainerState {
            terminated: Some(t),
            ..
        }) => reason(t.reason.as_ref(), "Terminating"),
        Some(ContainerState {
            running: Some(_), ..
        }) => "Running".to_owned(),
        _ => MISSING_VALUE.to_owned(),
    }
}

/// `ToContainerPorts` : `nom:port`, suivi de `╱PROTOCOLE` hors TCP (un protocole absent compte
/// comme différent de TCP, comme en Go).
#[must_use]
pub fn to_container_ports(co: &Container) -> String {
    co.ports
        .iter()
        .flatten()
        .map(|p| {
            let mut s = String::new();
            if let Some(n) = p.name.as_deref().filter(|n| !n.is_empty()) {
                s.push_str(n);
                s.push(':');
            }
            s.push_str(&p.container_port.to_string());
            let proto = p.protocol.as_deref().unwrap_or_default();
            if proto != "TCP" {
                s.push('╱');
                s.push_str(proto);
            }
            s
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// `probe`.
const fn probe(p: Option<&Probe>) -> &'static str {
    if p.is_some() { "on" } else { "off" }
}

/// `defaultCOHeader`.
fn container_header() -> Header {
    let none = Attrs::default();
    Header(vec![
        col("IDX", none),
        col("NAME", none),
        col("PF", none),
        col("IMAGE", none),
        col("READY", none),
        col("STATE", none),
        col("RESTARTS", right()),
        col("PROBES(L:R:S)", none),
        col("CPU", right_mx()),
        col("CPU/RL", right()),
        col("%CPU/R", right_mx()),
        col("%CPU/L", right_mx()),
        col("MEM", right_mx()),
        col("MEM/RL", right()),
        col("%MEM/R", right_mx()),
        col("%MEM/L", right_mx()),
        col("GPU/RL", right()),
        col("PORTS", none),
        col("VALID", wide()),
        col(AGE_COL, Attrs { time: true, ..none }),
    ])
}

/// Le renderer des conteneurs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerRenderer {
    gpu_vendors: Vec<String>,
}

impl Default for ContainerRenderer {
    fn default() -> Self {
        Self::new(default_gpu_vendors())
    }
}

/// Requêtes, limites et consommation d'un conteneur (`metric`).
#[derive(Default)]
struct Metric {
    cpu: i64,
    mem: i64,
    gpu: i64,
    lcpu: i64,
    lmem: i64,
    lgpu: i64,
}

impl ContainerRenderer {
    /// Un renderer avec les ressources GPU connues, lues dans cet ordre.
    #[must_use]
    pub fn new(gpu_vendors: impl IntoIterator<Item = String>) -> Self {
        Self {
            gpu_vendors: gpu_vendors.into_iter().collect(),
        }
    }

    /// `gatherContainerMX` : consommation (`c`) et requêtes/limites (`r`).
    fn gather_mx(&self, co: &Container, mx: Option<&ContainerMetrics>) -> Result<(Metric, Metric)> {
        let req = container_requests(co);
        let lim = non_empty(co.resources.as_ref().and_then(|r| r.limits.as_ref()));
        let r = Metric {
            cpu: quantity(req, "cpu")?.milli_value(),
            lcpu: quantity(lim, "cpu")?.milli_value(),
            mem: quantity(req, "memory")?.value(),
            lmem: quantity(lim, "memory")?.value(),
            gpu: extract_gpu(&self.gpu_vendors, req)?.value(),
            lgpu: extract_gpu(&self.gpu_vendors, lim)?.value(),
        };
        let usage = mx.map(|m| &m.usage);
        let c = Metric {
            cpu: quantity(usage, "cpu")?.milli_value(),
            mem: quantity(usage, "memory")?.value(),
            ..Metric::default()
        };
        Ok((c, r))
    }
}

/// `diagnose` : la raison qui rend le conteneur invalide (colonne `VALID`).
fn diagnose(state: &str, ready: &str) -> &'static str {
    if state != COMPLETED && ready == FALSE_STR {
        "container is not ready"
    } else {
        ""
    }
}

impl Renderer for ContainerRenderer {
    type Input<'a> = ContainerRes<'a>;

    fn header(&self, _ns: &str) -> Header {
        container_header()
    }

    fn render(&self, cr: ContainerRes<'_>, _ns: &str, now: Timestamp) -> Result<Row> {
        let co = cr.container;
        let (cur, res) = self.gather_mx(co, cr.mx)?;
        let (ready, state, restarts) = cr.status.map_or_else(
            || {
                (
                    FALSE_STR.to_owned(),
                    MISSING_VALUE.to_owned(),
                    "0".to_owned(),
                )
            },
            |st| {
                (
                    st.ready.to_string(),
                    to_container_state(st.state.as_ref()),
                    st.restart_count.to_string(),
                )
            },
        );
        let probes = format!(
            "{}:{}:{}",
            probe(co.liveness_probe.as_ref()),
            probe(co.readiness_probe.as_ref()),
            probe(co.startup_probe.as_ref())
        );
        let valid = diagnose(&state, &ready).to_owned();
        let fields = vec![
            cr.idx.to_owned(),
            co.name.clone(),
            "●".to_owned(),
            co.image.clone().unwrap_or_default(),
            ready,
            state,
            restarts,
            probes,
            to_mc(cur.cpu),
            format!("{}:{}", to_mc(res.cpu), to_mc(res.lcpu)),
            to_percentage_str(cur.cpu, res.cpu),
            to_percentage_str(cur.cpu, res.lcpu),
            to_mi(cur.mem),
            format!("{}:{}", to_mi(res.mem), to_mi(res.lmem)),
            to_percentage_str(cur.mem, res.mem),
            to_percentage_str(cur.mem, res.lmem),
            format!("{}:{}", to_mc(res.gpu), to_mc(res.lgpu)),
            to_container_ports(co),
            valid,
            to_age(cr.age, now),
        ];
        Ok(Row {
            id: co.name.clone(),
            fields,
            age: cr.age,
        })
    }

    /// `ColorerFunc` : selon la colonne `STATE` ; tout état inconnu est une erreur.
    fn color(&self, ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
        let c = default_colorer(ns, h, re);
        let Some(state) = h.index_of("STATE", true).and_then(|i| re.row.fields.get(i)) else {
            return c;
        };
        match state.trim() {
            "Pending" => RowStyle::Pending,
            "ContainerCreating" | "PodInitializing" => RowStyle::Added,
            "Terminating" | "Initialized" => RowStyle::Highlight,
            COMPLETED => RowStyle::Completed,
            "Running" => c,
            _ => RowStyle::Error,
        }
    }
}
