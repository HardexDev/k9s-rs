//! Rendu des demandes de volume (`render/pvc.go`).
//!
//! Écart avec le Go : seules les quantités `storage` des requêtes et de la capacité sont
//! vérifiées, alors que `FromUnstructured` rejette toute quantité invalide de l'objet.
//!
//! Non porté : les colonnes de `views.yaml`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use kube::core::DynamicObject;
use serde::Deserialize;
use serde_json::Value;

use crate::Result;
use crate::age::to_age;
use crate::header::Header;
use crate::helpers::{core_header, created, decode, map_to_str};
use crate::pv::{BETA_STORAGE_CLASS, TERMINATING_PHASE, access_mode, storage};
use crate::renderer::Renderer;
use crate::row::Row;

/// Le renderer de demandes de volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PersistentVolumeClaimRenderer;

/// `PersistentVolumeClaimSpec`, réduit à ce que lit le rendu.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Spec {
    resources: Option<Resources>,
    volume_name: Option<String>,
    storage_class_name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Resources {
    requests: Option<BTreeMap<String, Value>>,
}

/// `PersistentVolumeClaimStatus`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Status {
    phase: Option<String>,
    access_modes: Option<Vec<String>>,
    capacity: Option<BTreeMap<String, Value>>,
}

impl Renderer for PersistentVolumeClaimRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&[
            "NAMESPACE",
            "NAME",
            "STATUS",
            "VOLUME",
            "CAPACITY",
            "ACCESS MODES",
            "STORAGECLASS",
            "LABELS",
            "VALID",
            "AGE",
        ])
    }

    /// `CAPACITY` et `ACCESS MODES` ne sont remplis qu'une fois le volume lié (`spec.volumeName`).
    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let spec: Spec = decode(raw, "spec", "persistentvolumeclaim spec")?;
        let st: Status = decode(raw, "status", "persistentvolumeclaim status")?;
        // Le Go décode la requête même s'il ne l'affiche pas : une quantité invalide échoue.
        storage(spec.resources.as_ref().and_then(|r| r.requests.as_ref()))?;
        let bound_capacity = storage(st.capacity.as_ref())?;
        let md = &raw.metadata;
        let ns = md.namespace.clone().unwrap_or_default();
        let name = md.name.clone().unwrap_or_default();
        let mut phase = st.phase.unwrap_or_default();
        if md.deletion_timestamp.is_some() {
            TERMINATING_PHASE.clone_into(&mut phase);
        }
        let volume = spec.volume_name.clone().unwrap_or_default();
        let (capacity, modes) = if volume.is_empty() {
            (String::new(), String::new())
        } else {
            (bound_capacity, access_mode(st.access_modes.as_deref()))
        };
        let class = md
            .annotations
            .as_ref()
            .and_then(|a| a.get(BETA_STORAGE_CLASS))
            .cloned()
            .unwrap_or_else(|| spec.storage_class_name.clone().unwrap_or_default());
        let valid = if phase == "Bound" || phase == "Available" {
            String::new()
        } else {
            format!("unexpected status {phase}")
        };
        let fields = vec![
            ns.clone(),
            name.clone(),
            phase,
            volume,
            capacity,
            modes,
            class,
            map_to_str(md.labels.as_ref()),
            valid,
            to_age(created(md), now),
        ];
        Ok(Row {
            id: k9s_kube::meta_fqn(&ns, &name),
            fields,
            age: created(md),
        })
    }
}
