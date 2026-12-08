//! Rendu des namespaces (`render/ns.go`).
//!
//! Non porté : `Healthy` (xray, pulse), les colonnes de `views.yaml`.

use jiff::Timestamp;
use kube::core::DynamicObject;
use serde::Deserialize;

use crate::Result;
use crate::age::to_age;
use crate::color::{RowStyle, default_colorer};
use crate::header::Header;
use crate::helpers::{core_header, created, decode, map_to_str};
use crate::renderer::Renderer;
use crate::row::Row;
use crate::row_event::{ResEvent, RowEvent};

/// Le renderer de namespaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NamespaceRenderer;

/// `NamespaceStatus`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Status {
    phase: Option<String>,
}

/// `diagnose` : seuls `Active` et `Terminating` sont prêts.
fn diagnose(phase: &str) -> &'static str {
    if phase == "Active" || phase == "Terminating" {
        ""
    } else {
        "namespace not ready"
    }
}

impl Renderer for NamespaceRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&["NAME", "STATUS", "LABELS", "VALID", "AGE"])
    }

    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let st: Status = decode(raw, "status", "namespace status")?;
        let md = &raw.metadata;
        let name = md.name.clone().unwrap_or_default();
        let phase = st.phase.unwrap_or_default();
        let fields = vec![
            name.clone(),
            phase.clone(),
            map_to_str(md.labels.as_ref()),
            diagnose(&phase).to_owned(),
            to_age(created(md), now),
        ];
        Ok(Row {
            id: k9s_kube::meta_fqn(md.namespace.as_deref().unwrap_or_default(), &name),
            fields,
            age: created(md),
        })
    }

    /// Une mise à jour reste ordinaire ; le namespace actif (`(*)` ajouté par la vue) est mis en
    /// avant, sauf s'il est invalide.
    fn color(&self, ns: &str, h: &Header, re: &RowEvent) -> RowStyle {
        let mut c = default_colorer(ns, h, re);
        if c == RowStyle::Error {
            return c;
        }
        if re.kind == ResEvent::Update {
            c = RowStyle::Std;
        }
        if re
            .row
            .fields
            .first()
            .is_some_and(|f| f.trim().contains('*'))
        {
            c = RowStyle::Highlight;
        }
        c
    }
}
