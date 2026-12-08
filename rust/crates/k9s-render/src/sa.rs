//! Rendu des comptes de service (`render/sa.go`).
//!
//! Non porté : les colonnes de `views.yaml`.

use jiff::Timestamp;
use kube::core::DynamicObject;
use serde::de::IgnoredAny;

use crate::Result;
use crate::age::to_age;
use crate::header::Header;
use crate::helpers::{core_header, created, decode, map_to_str};
use crate::renderer::Renderer;
use crate::row::Row;

/// Le renderer de comptes de service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceAccountRenderer;

impl Renderer for ServiceAccountRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&["NAMESPACE", "NAME", "SECRET", "LABELS", "VALID", "AGE"])
    }

    /// `SECRET` compte les `secrets`, pas les `imagePullSecrets`.
    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let secrets: Vec<IgnoredAny> = decode(raw, "secrets", "serviceaccount secrets")?;
        let md = &raw.metadata;
        let ns = md.namespace.clone().unwrap_or_default();
        let name = md.name.clone().unwrap_or_default();
        let fields = vec![
            ns.clone(),
            name.clone(),
            secrets.len().to_string(),
            map_to_str(md.labels.as_ref()),
            String::new(),
            to_age(created(md), now),
        ];
        Ok(Row {
            id: k9s_kube::meta_fqn(&ns, &name),
            fields,
            age: created(md),
        })
    }
}
