//! Rendu des endpoint slices (`render/eps.go`).
//!
//! Non porté : les colonnes de `views.yaml`.

use jiff::Timestamp;
use kube::core::DynamicObject;
use serde::Deserialize;

use crate::Result;
use crate::age::to_age;
use crate::header::Header;
use crate::helpers::{UNSET_VALUE, core_header, created, decode};
use crate::renderer::Renderer;
use crate::row::Row;

/// Le renderer d'endpoint slices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EndpointSliceRenderer;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Endpoint {
    addresses: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Port {
    port: Option<i32>,
}

/// `toEPss` : toutes les adresses, `<unset>` sans endpoint.
fn to_epss(ee: &[Endpoint]) -> String {
    if ee.is_empty() {
        return UNSET_VALUE.to_owned();
    }
    ee.iter()
        .flat_map(|e| e.addresses.iter().flatten())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

/// `toPorts` : les ports numérotés, `<unset>` sans port.
fn to_ports(pp: &[Port]) -> String {
    if pp.is_empty() {
        return UNSET_VALUE.to_owned();
    }
    pp.iter()
        .filter_map(|p| p.port)
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

impl Renderer for EndpointSliceRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&[
            "NAMESPACE",
            "NAME",
            "ADDRESSTYPE",
            "PORTS",
            "ENDPOINTS",
            "AGE",
        ])
    }

    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let address_type: Option<String> =
            decode(raw, "addressType", "endpointslice address type")?;
        let ports: Vec<Port> = decode(raw, "ports", "endpointslice ports")?;
        let endpoints: Vec<Endpoint> = decode(raw, "endpoints", "endpointslice endpoints")?;
        let md = &raw.metadata;
        let ns = md.namespace.clone().unwrap_or_default();
        let name = md.name.clone().unwrap_or_default();
        let fields = vec![
            ns.clone(),
            name.clone(),
            address_type.unwrap_or_default(),
            to_ports(&ports),
            to_epss(&endpoints),
            to_age(created(md), now),
        ];
        Ok(Row {
            id: k9s_kube::meta_fqn(&ns, &name),
            fields,
            age: created(md),
        })
    }
}
