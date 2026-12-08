//! Rendu des secrets (`render/secret.go`).
//!
//! Écart avec le Go : les valeurs de `data` ne sont pas décodées en base64 (seul leur nombre est
//! affiché) ; une valeur mal encodée, que le Go refuse, est rendue ici.
//!
//! Non porté : les colonnes de `views.yaml`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use kube::core::DynamicObject;
use serde::de::IgnoredAny;

use crate::Result;
use crate::age::to_age;
use crate::header::Header;
use crate::helpers::{core_header, created, decode};
use crate::renderer::Renderer;
use crate::row::Row;

/// Le renderer de secrets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecretRenderer;

impl Renderer for SecretRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&["NAMESPACE", "NAME", "TYPE", "DATA", "VALID", "AGE"])
    }

    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let typ: Option<String> = decode(raw, "type", "secret type")?;
        let data: BTreeMap<String, IgnoredAny> = decode(raw, "data", "secret data")?;
        let md = &raw.metadata;
        let ns = md.namespace.clone().unwrap_or_default();
        let name = md.name.clone().unwrap_or_default();
        let fields = vec![
            ns.clone(),
            name.clone(),
            typ.unwrap_or_default(),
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
