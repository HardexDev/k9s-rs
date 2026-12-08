//! Rendu des deployments (`render/dp.go`).
//!
//! Écarts avec le Go : `spec` ou `status` absent valent leur défaut ; colonne `VS` toujours `n/a`
//! (scan d'images hors MVP, ADR-007).

use jiff::Timestamp;
use k8s_openapi::api::apps::v1::{DeploymentSpec, DeploymentStatus};
use kube::core::DynamicObject;
use serde::Deserialize;

use crate::age::to_age;
use crate::color::{RowStyle, default_colorer};
use crate::header::{AGE_COL, Align, Attrs, Header, HeaderColumn};
use crate::helpers::{NA_VALUE, map_to_str};
use crate::renderer::Renderer;
use crate::row::Row;
use crate::row_event::RowEvent;
use crate::{Error, Result};

/// Le renderer de deployments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeploymentRenderer;

fn dp_header() -> Header {
    let none = Attrs::default();
    let right = Attrs {
        align: Align::Right,
        ..none
    };
    let wide = Attrs { wide: true, ..none };
    Header(vec![
        HeaderColumn::with("NAMESPACE", none),
        HeaderColumn::with("NAME", none),
        HeaderColumn::with("VS", Attrs { vs: true, ..none }),
        HeaderColumn::with("READY", right),
        HeaderColumn::with("UP-TO-DATE", right),
        HeaderColumn::with("AVAILABLE", right),
        HeaderColumn::with("LABELS", wide),
        HeaderColumn::with("VALID", wide),
        HeaderColumn::with(AGE_COL, Attrs { time: true, ..none }),
    ])
}

fn decode<T: for<'de> Deserialize<'de> + Default>(
    obj: &DynamicObject,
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

/// `diagnose`.
fn diagnose(desired: i32, current: i32, avail: i32) -> Option<String> {
    if current != avail {
        return Some(format!("desiring {current} replicas got {avail} available"));
    }
    if desired != avail {
        return Some(format!("want {desired} replicas got {avail} available"));
    }
    None
}

impl Renderer for DeploymentRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        dp_header()
    }

    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let spec: DeploymentSpec = decode(raw, "spec", "deployment spec")?;
        let st: DeploymentStatus = decode(raw, "status", "deployment status")?;
        let md = &raw.metadata;
        let ns = md.namespace.clone().unwrap_or_default();
        let name = md.name.clone().unwrap_or_default();
        let created = md.creation_timestamp.as_ref().map(|t| t.0);
        let desired = spec.replicas.unwrap_or(0);
        let avail = st.available_replicas.unwrap_or(0);
        let fields = vec![
            ns.clone(),
            name.clone(),
            NA_VALUE.to_owned(),
            format!("{avail}/{desired}"),
            st.updated_replicas.unwrap_or(0).to_string(),
            avail.to_string(),
            map_to_str(md.labels.as_ref()),
            diagnose(desired, st.replicas.unwrap_or(0), avail).unwrap_or_default(),
            to_age(created, now),
        ];
        Ok(Row {
            id: k9s_kube::meta_fqn(&ns, &name),
            fields,
            age: created,
        })
    }

    /// Le colorer des deployments : en attente quand zéro réplica est demandé.
    fn color(&self, ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
        let c = default_colorer(ns, h, re);
        let Some(ready) = h.index_of("READY", true).and_then(|i| re.row.fields.get(i)) else {
            return c;
        };
        let tt: Vec<&str> = ready.trim().split('/').collect();
        if tt.len() == 2 && tt[1] == "0" {
            return RowStyle::Pending;
        }
        c
    }
}
