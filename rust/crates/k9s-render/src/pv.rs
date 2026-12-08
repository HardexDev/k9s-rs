//! Rendu des volumes persistants (`render/pv.go`).
//!
//! Écart avec le Go : seules les quantités lues (`capacity.storage`) sont vérifiées, alors que
//! `FromUnstructured` rejette toute quantité invalide de l'objet.
//!
//! Non porté : les colonnes de `views.yaml`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use kube::core::DynamicObject;
use serde::Deserialize;
use serde_json::Value;

use crate::age::to_age;
use crate::color::{RowStyle, default_colorer};
use crate::header::Header;
use crate::helpers::{MISSING_VALUE, core_header, created, decode, map_to_str};
use crate::quantity::canonical;
use crate::renderer::Renderer;
use crate::row::Row;
use crate::row_event::RowEvent;
use crate::{Error, Result};

/// `terminatingPhase`.
pub(crate) const TERMINATING_PHASE: &str = "Terminating";
/// `v1.BetaStorageClassAnnotation`.
pub(crate) const BETA_STORAGE_CLASS: &str = "volume.beta.kubernetes.io/storage-class";

/// Le renderer de volumes persistants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PersistentVolumeRenderer;

/// `PersistentVolumeSpec`, réduit à ce que lit le rendu.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Spec {
    capacity: Option<BTreeMap<String, Value>>,
    access_modes: Option<Vec<String>>,
    persistent_volume_reclaim_policy: Option<String>,
    claim_ref: Option<ClaimRef>,
    storage_class_name: Option<String>,
    volume_mode: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ClaimRef {
    namespace: Option<String>,
    name: Option<String>,
}

/// `PersistentVolumeStatus`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Status {
    phase: Option<String>,
    reason: Option<String>,
}

/// `ResourceList[storage].String()` : la quantité sous sa forme Go, `0` si elle manque.
///
/// # Errors
/// Une quantité invalide (`FromUnstructured` en Go).
pub(crate) fn storage(rl: Option<&BTreeMap<String, Value>>) -> Result<String> {
    let Some(v) = rl.and_then(|rl| rl.get("storage")) else {
        return Ok("0".to_owned());
    };
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Null => return Ok("0".to_owned()),
        other => {
            return Err(Error::Decode {
                what: "storage quantity",
                msg: format!("unexpected quantity {other}"),
            });
        }
    };
    Ok(canonical(s.trim())?)
}

/// `accessMode` : les modes dédoublonnés, en abrégé ; les modes inconnus sont ignorés.
pub(crate) fn access_mode(aa: Option<&[String]>) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for a in aa.unwrap_or_default() {
        if !seen.contains(&a.as_str()) {
            seen.push(a);
        }
    }
    seen.iter()
        .filter_map(|a| match *a {
            "ReadWriteOnce" => Some("RWO"),
            "ReadOnlyMany" => Some("ROX"),
            "ReadWriteMany" => Some("RWX"),
            "ReadWriteOncePod" => Some("RWOP"),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// `path.Join` de deux noms k8s (qui n'ont ni `/` ni `.` seul) : les parties vides disparaissent.
fn join(ns: &str, name: &str) -> String {
    [ns, name]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/")
}

impl Renderer for PersistentVolumeRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&[
            "NAME",
            "CAPACITY",
            "ACCESS MODES",
            "RECLAIM POLICY",
            "STATUS",
            "CLAIM",
            "STORAGECLASS",
            "REASON",
            "VOLUMEMODE",
            "LABELS",
            "VALID",
            "AGE",
        ])
    }

    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let spec: Spec = decode(raw, "spec", "persistentvolume spec")?;
        let st: Status = decode(raw, "status", "persistentvolume status")?;
        let md = &raw.metadata;
        let name = md.name.clone().unwrap_or_default();
        let mut phase = st.phase.unwrap_or_default();
        if md.deletion_timestamp.is_some() {
            TERMINATING_PHASE.clone_into(&mut phase);
        }
        let claim = spec.claim_ref.as_ref().map_or_else(String::new, |c| {
            join(
                c.namespace.as_deref().unwrap_or_default(),
                c.name.as_deref().unwrap_or_default(),
            )
        });
        let class = md
            .annotations
            .as_ref()
            .and_then(|a| a.get(BETA_STORAGE_CLASS))
            .cloned()
            .unwrap_or_else(|| spec.storage_class_name.clone().unwrap_or_default());
        let valid = if phase == "Failed" {
            "failed to delete or recycle"
        } else {
            ""
        };
        let fields = vec![
            name.clone(),
            storage(spec.capacity.as_ref())?,
            access_mode(spec.access_modes.as_deref()),
            spec.persistent_volume_reclaim_policy
                .clone()
                .unwrap_or_default(),
            phase.clone(),
            claim,
            class,
            st.reason.unwrap_or_default(),
            spec.volume_mode
                .clone()
                .unwrap_or_else(|| MISSING_VALUE.to_owned()),
            map_to_str(md.labels.as_ref()),
            valid.to_owned(),
            to_age(created(md), now),
        ];
        Ok(Row {
            id: k9s_kube::meta_fqn(md.namespace.as_deref().unwrap_or_default(), &name),
            fields,
            age: created(md),
        })
    }

    /// Couleur selon `STATUS` : `Bound` ordinaire, `Available` en vert (codé en dur),
    /// `Pending` en attente, `Terminating` terminé ; sinon le colorer par défaut.
    fn color(&self, ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
        let c = default_colorer(ns, h, re);
        let Some(status) = h
            .index_of("STATUS", true)
            .and_then(|i| re.row.fields.get(i))
        else {
            return c;
        };
        match status.trim() {
            "Bound" => RowStyle::Std,
            "Available" => RowStyle::Named("green"),
            "Pending" => RowStyle::Pending,
            TERMINATING_PHASE => RowStyle::Completed,
            _ => c,
        }
    }
}
