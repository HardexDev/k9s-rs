//! Rendu des pods (`render/pod.go`) : statut à la kubectl, conteneurs prêts, redémarrages,
//! ressources demandées et limites, métriques facultatives.
//!
//! Écarts avec le Go :
//! - `spec` ou `status` absent : le Go panique, ici ils valent leur défaut ;
//! - une quantité invalide n'est une erreur que si elle est lue (CPU, mémoire, GPU des conteneurs),
//!   alors que `FromUnstructured` rejette toute quantité invalide de la spec ;
//! - colonne `VS` (score de vulnérabilité) : toujours `n/a`, le scan d'images est hors MVP
//!   (ADR-007) ; c'est aussi ce que rend le Go sans scanner ;
//! - les vendeurs de GPU sont lus dans l'ordre donné ; le Go parcourt une map (ordre aléatoire),
//!   ce qui ne change rien tant qu'un conteneur ne réclame qu'un seul type de GPU.
//!
//! Non porté : `Healthy` (xray, pulse), les colonnes de
//! `views.yaml`.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use k8s_openapi::api::core::v1::{Container, ContainerStatus, PodCondition, PodSpec, PodStatus};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity as K8sQuantity;
use kube::core::DynamicObject;
use serde::Deserialize;

use crate::age::to_age;
use crate::color::RowStyle;
use crate::header::{AGE_COL, Align, Attrs, Header, HeaderColumn};
use crate::helpers::{NA_VALUE, map_to_str, missing, na, to_mc, to_mi, to_percentage_str};
use crate::quantity::Quantity;
use crate::renderer::Renderer;
use crate::row::Row;
use crate::row_event::RowEvent;
use crate::{Error, Result, color::default_colorer};

const NODE_UNREACHABLE_POD_REASON: &str = "NodeLost";
const SCHEDULING_GATED: &str = "SchedulingGated";
const RUNNING: &str = "Running";
const COMPLETED: &str = "Completed";
const TERMINATING: &str = "Terminating";

/// Les métriques d'un pod (`metrics.k8s.io/v1beta1` `PodMetrics`), réduites à ce que lit le rendu.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PodMetrics {
    /// Consommation de chaque conteneur.
    pub containers: Vec<ContainerMetrics>,
}

/// La consommation d'un conteneur.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ContainerMetrics {
    /// Nom du conteneur.
    pub name: String,
    /// `cpu`, `memory`… en quantités k8s.
    pub usage: BTreeMap<String, K8sQuantity>,
}

/// Un pod du cache et ses métriques, s'il y en a (`PodWithMetrics`).
#[derive(Clone, Copy, Debug)]
pub struct PodWithMetrics<'a> {
    /// Le pod.
    pub raw: &'a DynamicObject,
    /// Ses métriques.
    pub mx: Option<&'a PodMetrics>,
}

/// Les ressources GPU connues par défaut (`config.KnownGPUVendors`), dans l'ordre des vendeurs.
#[must_use]
pub fn default_gpu_vendors() -> Vec<String> {
    [
        "amd.com/gpu",
        "gpu.intel.com/i915",
        "nvidia.com/gpu",
        "nvidia.com/gpu.shared",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Le renderer de pods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PodRenderer {
    gpu_vendors: Vec<String>,
}

impl Default for PodRenderer {
    fn default() -> Self {
        Self::new(default_gpu_vendors())
    }
}

pub(crate) fn col(name: &str, attrs: Attrs) -> HeaderColumn {
    HeaderColumn::with(name, attrs)
}

pub(crate) fn right() -> Attrs {
    Attrs {
        align: Align::Right,
        ..Attrs::default()
    }
}

pub(crate) fn right_mx() -> Attrs {
    Attrs {
        mx: true,
        ..right()
    }
}

fn right_wide() -> Attrs {
    Attrs {
        wide: true,
        ..right()
    }
}

pub(crate) fn wide() -> Attrs {
    Attrs {
        wide: true,
        ..Attrs::default()
    }
}

/// `defaultPodHeader`.
fn pod_header() -> Header {
    let none = Attrs::default();
    Header(vec![
        col("NAMESPACE", none),
        col("NAME", none),
        col("VS", Attrs { vs: true, ..none }),
        col("PF", none),
        col("READY", none),
        col("STATUS", none),
        col("RESTARTS", right()),
        col(
            "LAST RESTART",
            Attrs {
                time: true,
                ..right_wide()
            },
        ),
        col("CPU", right_mx()),
        col("CPU/RL", right_wide()),
        col("%CPU/R", right_mx()),
        col("%CPU/L", right_mx()),
        col("MEM", right_mx()),
        col("MEM/RL", right_wide()),
        col("%MEM/R", right_mx()),
        col("%MEM/L", right_mx()),
        col("GPU/RL", right_wide()),
        col("IP", none),
        col("NODE", none),
        col("SERVICE-ACCOUNT", wide()),
        col("NOMINATED NODE", wide()),
        col("READINESS GATES", wide()),
        col("QOS", wide()),
        col("LABELS", wide()),
        col("VALID", wide()),
        col(AGE_COL, Attrs { time: true, ..none }),
    ])
}

/// Décode `obj.data[key]` ; absent ou `null` vaut le défaut.
pub(crate) fn decode<'de, T: Deserialize<'de> + Default>(
    obj: &'de DynamicObject,
    key: &str,
    what: &'static str,
) -> Result<T> {
    match obj.data.get(key) {
        None | Some(serde_json::Value::Null) => Ok(T::default()),
        Some(v) => T::deserialize(v).map_err(|e| Error::Decode {
            what,
            msg: e.to_string(),
        }),
    }
}

/// Requêtes, limites et consommation agrégées (`metric`).
#[derive(Default)]
struct Metric {
    cpu: i64,
    mem: i64,
    gpu: i64,
    lcpu: i64,
    lmem: i64,
    lgpu: i64,
}

pub(crate) type ResourceList = BTreeMap<String, K8sQuantity>;

pub(crate) fn quantity(rl: Option<&ResourceList>, name: &str) -> Result<Quantity> {
    match rl.and_then(|rl| rl.get(name)) {
        Some(q) => Ok(Quantity::parse(&q.0)?),
        None => Ok(Quantity::ZERO),
    }
}

pub(crate) fn non_empty(rl: Option<&ResourceList>) -> Option<&ResourceList> {
    rl.filter(|rl| !rl.is_empty())
}

/// `containerRequests` : les requêtes, à défaut les limites.
pub(crate) fn container_requests(co: &Container) -> Option<&ResourceList> {
    let r = co.resources.as_ref()?;
    non_empty(r.requests.as_ref()).or_else(|| non_empty(r.limits.as_ref()))
}

/// `isSideCarContainer` : conteneur d'init avec `restartPolicy: Always`.
fn is_sidecar(co: &Container) -> bool {
    co.restart_policy.as_deref() == Some("Always")
}

/// `hasPodReadyCondition`.
fn has_pod_ready_condition(conditions: Option<&Vec<PodCondition>>) -> bool {
    conditions
        .into_iter()
        .flatten()
        .any(|c| c.type_ == "Ready" && c.status == "True")
}

/// `PodNodeName` : le nœud du pod, ou celui imposé par une affinité `metadata.name` (pods de
/// DaemonSet pas encore placés), si tous les termes désignent le même.
fn pod_node_name(spec: &PodSpec) -> String {
    if let Some(n) = spec.node_name.as_deref().filter(|n| !n.is_empty()) {
        return n.to_owned();
    }
    let Some(terms) = spec
        .affinity
        .as_ref()
        .and_then(|a| a.node_affinity.as_ref())
        .and_then(|na| {
            na.required_during_scheduling_ignored_during_execution
                .as_ref()
        })
        .map(|r| &r.node_selector_terms)
        .filter(|t| !t.is_empty())
    else {
        return String::new();
    };
    let mut node = String::new();
    for term in terms {
        let n = term
            .match_fields
            .iter()
            .flatten()
            .find(|f| {
                f.key == "metadata.name"
                    && f.operator == "In"
                    && f.values.as_ref().is_some_and(|v| v.len() == 1)
            })
            .and_then(|f| f.values.as_ref()?.first().cloned())
            .unwrap_or_default();
        if n.is_empty() || (!node.is_empty() && n != node) {
            return String::new();
        }
        node = n;
    }
    node
}

/// `asReadinessGate` : `vraies/total`, ou `<none>` sans porte.
fn as_readiness_gate(spec: &PodSpec, st: &PodStatus) -> String {
    let gates = spec.readiness_gates.as_deref().unwrap_or_default();
    if gates.is_empty() {
        return missing("");
    }
    let conds = st.conditions.as_deref().unwrap_or_default();
    let ok = gates
        .iter()
        .filter(|g| {
            conds
                .iter()
                .find(|c| c.type_ == g.condition_type)
                .is_some_and(|c| c.status == "True")
        })
        .count();
    format!("{ok}/{}", gates.len())
}

/// `readinessGateStats` : toutes les conditions qui correspondent comptent (pas seulement la
/// première, contrairement à [`as_readiness_gate`]).
fn readiness_gate_stats(spec: &PodSpec, st: &PodStatus) -> (usize, usize) {
    let gates = spec.readiness_gates.as_deref().unwrap_or_default();
    let conds = st.conditions.as_deref().unwrap_or_default();
    let ready = gates
        .iter()
        .map(|g| {
            conds
                .iter()
                .filter(|c| c.type_ == g.condition_type && c.status == "True")
                .count()
        })
        .sum();
    (ready, gates.len())
}

/// `mapQOS`.
fn map_qos(class: Option<&str>) -> &'static str {
    match class {
        Some("Guaranteed") => "GA",
        Some("Burstable") => "BU",
        _ => "BE",
    }
}

/// `checkInitContainerStatus` : le statut `Init:…` qu'impose un conteneur d'init, ou `None`.
fn check_init_container_status(
    cs: &ContainerStatus,
    count: usize,
    init_count: usize,
    restartable: bool,
) -> Option<String> {
    let state = cs.state.as_ref();
    if let Some(t) = state.and_then(|s| s.terminated.as_ref()) {
        if t.exit_code == 0 || restartable {
            return None;
        }
        if let Some(r) = t.reason.as_deref().filter(|r| !r.is_empty()) {
            return Some(format!("Init:{r}"));
        }
        if let Some(sig) = t.signal.filter(|&s| s != 0) {
            return Some(format!("Init:Signal:{sig}"));
        }
        return Some(format!("Init:ExitCode:{}", t.exit_code));
    }
    if restartable && cs.started == Some(true) {
        // Un sidecar démarré ne bloque plus l'initialisation, même pas encore prêt.
        return None;
    }
    if let Some(r) = state
        .and_then(|s| s.waiting.as_ref())
        .and_then(|w| w.reason.as_deref())
        .filter(|r| !r.is_empty() && *r != "PodInitializing")
    {
        return Some(format!("Init:{r}"));
    }
    Some(format!("Init:{count}/{init_count}"))
}

/// `initContainerPhase`.
fn init_container_phase(spec: &PodSpec, st: &PodStatus) -> Option<String> {
    let inits = spec.init_containers.as_deref().unwrap_or_default();
    let sidecars: BTreeSet<&str> = inits
        .iter()
        .filter(|c| is_sidecar(c))
        .map(|c| c.name.as_str())
        .collect();
    st.init_container_statuses
        .iter()
        .flatten()
        .enumerate()
        .find_map(|(i, cs)| {
            check_init_container_status(cs, i, inits.len(), sidecars.contains(cs.name.as_str()))
        })
}

/// `containerPhase` : le statut imposé par les conteneurs (du dernier au premier), et si l'un
/// d'eux tourne et est prêt.
fn container_phase(st: &PodStatus, mut status: String) -> (String, bool) {
    let mut running = false;
    for cs in st.container_statuses.iter().flatten().rev() {
        let state = cs.state.as_ref();
        let waiting = state.and_then(|s| s.waiting.as_ref());
        let terminated = state.and_then(|s| s.terminated.as_ref());
        if let Some(r) = waiting
            .and_then(|w| w.reason.as_deref())
            .filter(|r| !r.is_empty())
        {
            r.clone_into(&mut status);
        } else if let Some(t) = terminated {
            status = match (t.reason.as_deref().filter(|r| !r.is_empty()), t.signal) {
                (Some(r), _) => r.to_owned(),
                (None, Some(sig)) if sig != 0 => format!("Signal:{sig}"),
                (None, _) => format!("ExitCode:{}", t.exit_code),
            };
        } else if cs.ready && state.and_then(|s| s.running.as_ref()).is_some() {
            running = true;
        }
    }
    (status, running)
}

/// `Phase` : le statut affiché, à la kubectl.
fn phase(deleted: bool, spec: &PodSpec, st: &PodStatus) -> String {
    let mut status = st.phase.clone().unwrap_or_default();
    if let Some(reason) = st.reason.as_deref().filter(|r| !r.is_empty()) {
        if deleted && reason == NODE_UNREACHABLE_POD_REASON {
            return "Unknown".to_owned();
        }
        reason.clone_into(&mut status);
    }
    if st
        .conditions
        .iter()
        .flatten()
        .any(|c| c.type_ == "PodScheduled" && c.reason.as_deref() == Some(SCHEDULING_GATED))
    {
        SCHEDULING_GATED.clone_into(&mut status);
    }
    if let Some(s) = init_container_phase(spec, st) {
        return s;
    }
    let (mut status, running) = container_phase(st, status);
    if running && status == COMPLETED {
        RUNNING.clone_into(&mut status);
    }
    if deleted {
        return TERMINATING.to_owned();
    }
    status
}

/// `diagnose` : la raison qui rend le pod invalide (colonne `VALID`), ou `None`.
fn diagnose(
    phase: &str,
    cr: usize,
    ct: usize,
    ready: bool,
    rgr: usize,
    rgt: usize,
) -> Option<String> {
    if phase == COMPLETED {
        return None;
    }
    if cr != ct || ct == 0 {
        return Some(format!("container ready check failed: {cr} of {ct}"));
    }
    if rgt > 0 && rgr != rgt {
        return Some(format!("readiness gate check failed: {rgr} of {rgt}"));
    }
    if !ready {
        return Some("pod condition ready is false".to_owned());
    }
    if phase == TERMINATING {
        return Some("pod is terminating".to_owned());
    }
    None
}

impl PodRenderer {
    /// Un renderer avec les ressources GPU connues (`nvidia.com/gpu`…), lues dans cet ordre.
    #[must_use]
    pub fn new(gpu_vendors: impl IntoIterator<Item = String>) -> Self {
        Self {
            gpu_vendors: gpu_vendors.into_iter().collect(),
        }
    }

    fn extract_gpu(&self, rl: Option<&ResourceList>) -> Result<Quantity> {
        extract_gpu(&self.gpu_vendors, rl)
    }

    /// `gatherPodMX` : consommation (`c`) et requêtes/limites (`r`) des sidecars et conteneurs.
    fn gather_mx(&self, spec: &PodSpec, mx: Option<&PodMetrics>) -> Result<(Metric, Metric)> {
        let inits = spec.init_containers.as_deref().unwrap_or_default();
        let cc = inits
            .iter()
            .filter(|c| is_sidecar(c))
            .chain(spec.containers.iter());
        let mut r = Metric::default();
        let (mut rcpu, mut rmem, mut rgpu) = (Quantity::ZERO, Quantity::ZERO, Quantity::ZERO);
        let (mut lcpu, mut lmem, mut lgpu) = (Quantity::ZERO, Quantity::ZERO, Quantity::ZERO);
        for co in cc {
            let req = container_requests(co);
            rcpu += quantity(req, "cpu")?;
            rmem += quantity(req, "memory")?;
            rgpu += self.extract_gpu(req)?;
            let lim = non_empty(co.resources.as_ref().and_then(|r| r.limits.as_ref()));
            if lim.is_some() {
                lcpu += quantity(lim, "cpu")?;
                lmem += quantity(lim, "memory")?;
                lgpu += self.extract_gpu(lim)?;
            }
        }
        (r.cpu, r.mem, r.gpu) = (rcpu.milli_value(), rmem.value(), rgpu.value());
        (r.lcpu, r.lmem, r.lgpu) = (lcpu.milli_value(), lmem.value(), lgpu.value());

        let mut c = Metric::default();
        let (mut ccpu, mut cmem) = (Quantity::ZERO, Quantity::ZERO);
        for co in mx.map(|m| m.containers.as_slice()).unwrap_or_default() {
            ccpu += quantity(Some(&co.usage), "cpu")?;
            cmem += quantity(Some(&co.usage), "memory")?;
        }
        (c.cpu, c.mem) = (ccpu.milli_value(), cmem.value());
        Ok((c, r))
    }
}

/// `extractGPU` : la quantité du premier vendeur présent, sinon zéro.
pub(crate) fn extract_gpu(vendors: &[String], rl: Option<&ResourceList>) -> Result<Quantity> {
    for v in vendors {
        if let Some(q) = rl.and_then(|rl| rl.get(v)) {
            return Ok(Quantity::parse(&q.0)?);
        }
    }
    Ok(Quantity::ZERO)
}

/// `ContainerStats` : prêts, redémarrages et date du dernier arrêt.
fn container_stats(cc: &[ContainerStatus]) -> (usize, i64, Option<Timestamp>) {
    let mut ready = 0;
    let mut restarts = 0i64;
    let mut latest: Option<Timestamp> = None;
    for cs in cc {
        if cs.ready {
            ready += 1;
        }
        restarts += i64::from(cs.restart_count);
        if let Some(t) = cs.last_state.as_ref().and_then(|s| s.terminated.as_ref()) {
            let ts = t.finished_at.as_ref().map(|t| t.0);
            if latest.is_none() || ts > latest {
                latest = ts;
            }
        }
    }
    (ready, restarts, latest)
}

/// `initContainerStats` : les sidecars, comptés comme des conteneurs.
fn init_container_stats(spec: &PodSpec, st: &PodStatus) -> (usize, usize, i64) {
    let inits = spec.init_containers.as_deref().unwrap_or_default();
    let (mut ready, mut total, mut restarts) = (0, 0, 0i64);
    for cs in st.init_container_statuses.iter().flatten() {
        let Some(c) = inits.iter().find(|c| c.name == cs.name) else {
            continue;
        };
        if !is_sidecar(c) {
            continue;
        }
        total += 1;
        if cs.ready {
            ready += 1;
        }
        restarts += i64::from(cs.restart_count);
    }
    (ready, total, restarts)
}

impl Renderer for PodRenderer {
    type Input<'a> = PodWithMetrics<'a>;

    fn header(&self, _ns: &str) -> Header {
        pod_header()
    }

    fn render(&self, o: PodWithMetrics<'_>, _ns: &str, now: Timestamp) -> Result<Row> {
        let raw = o.raw;
        let st: PodStatus = decode(raw, "status", "pod status")?;
        let spec: PodSpec = decode(raw, "spec", "pod spec")?;
        let md = &raw.metadata;
        let deleted = md.deletion_timestamp.is_some();

        let statuses = st.container_statuses.as_deref().unwrap_or_default();
        let (mut c_ready, c_restarts, last_restart) = container_stats(statuses);
        let (i_ready, i_total, i_restarts) = init_container_stats(&spec, &st);
        c_ready += i_ready;
        let all = spec.containers.len() + i_total;
        let (rgr, rgt) = readiness_gate_stats(&spec, &st);
        let ready = has_pod_ready_condition(st.conditions.as_ref());

        let (c, r) = self.gather_mx(&spec, o.mx)?;
        let phase = phase(deleted, &spec, &st);
        let ns = md.namespace.clone().unwrap_or_default();
        let n = md.name.clone().unwrap_or_default();
        let created = md.creation_timestamp.as_ref().map(|t| t.0);

        let fields = vec![
            ns.clone(),
            n.clone(),
            NA_VALUE.to_owned(),
            "●".to_owned(),
            format!("{c_ready}/{all}"),
            phase.clone(),
            (c_restarts + i_restarts).to_string(),
            to_age(last_restart, now),
            to_mc(c.cpu),
            format!("{}:{}", to_mc(r.cpu), to_mc(r.lcpu)),
            to_percentage_str(c.cpu, r.cpu),
            to_percentage_str(c.cpu, r.lcpu),
            to_mi(c.mem),
            format!("{}:{}", to_mi(r.mem), to_mi(r.lmem)),
            to_percentage_str(c.mem, r.mem),
            to_percentage_str(c.mem, r.lmem),
            format!("{}:{}", to_mc(r.gpu), to_mc(r.lgpu)),
            na(st.pod_ip.as_deref().unwrap_or_default()),
            na(&pod_node_name(&spec)),
            na(spec.service_account_name.as_deref().unwrap_or_default()),
            missing(st.nominated_node_name.as_deref().unwrap_or_default()),
            as_readiness_gate(&spec, &st),
            map_qos(st.qos_class.as_deref()).to_owned(),
            map_to_str(md.labels.as_ref()),
            diagnose(&phase, c_ready, all, ready, rgr, rgt).unwrap_or_default(),
            to_age(created, now),
        ];
        Ok(Row {
            id: k9s_kube::fqn(&ns, &n),
            fields,
            age: created,
        })
    }

    /// Le colorer des pods : celui par défaut, corrigé par le statut.
    fn color(&self, ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
        let c = default_colorer(ns, h, re);
        let Some(status) = h
            .index_of("STATUS", true)
            .and_then(|i| re.row.fields.get(i))
        else {
            return c;
        };
        match status.trim() {
            "Pending" | "ContainerCreating" | SCHEDULING_GATED => RowStyle::Pending,
            "PodInitializing" => RowStyle::Added,
            "Initialized" => RowStyle::Highlight,
            COMPLETED => RowStyle::Completed,
            RUNNING if c != RowStyle::Error => RowStyle::Std,
            TERMINATING => RowStyle::Killed,
            _ => c,
        }
    }
}
