//! Rendu des config maps (`render/cm.go`).
//!
//! Non porté : les colonnes de `views.yaml`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use kube::core::DynamicObject;

use crate::Result;
use crate::age::to_age;
use crate::header::Header;
use crate::helpers::{core_header, created, decode};
use crate::renderer::Renderer;
use crate::row::Row;

/// Le renderer de config maps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConfigMapRenderer;

impl Renderer for ConfigMapRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&["NAMESPACE", "NAME", "DATA", "VALID", "AGE"])
    }

    /// `DATA` compte les clés de `data`, pas celles de `binaryData`.
    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let data: BTreeMap<String, String> = decode(raw, "data", "configmap data")?;
        let md = &raw.metadata;
        let ns = md.namespace.clone().unwrap_or_default();
        let name = md.name.clone().unwrap_or_default();
        let fields = vec![
            ns.clone(),
            name.clone(),
            data.len().to_string(),
            String::new(),
            to_age(created(md), now),
        ];
        Ok(Row {
            id: k9s_kube::fqn(&ns, &name),
            fields,
            age: created(md),
        })
    }
}
