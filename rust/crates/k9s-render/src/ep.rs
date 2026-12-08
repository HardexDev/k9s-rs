//! Rendu des endpoints (`render/ep.go`).
//!
//! Non porté : les colonnes de `views.yaml`.

use jiff::Timestamp;
use kube::core::DynamicObject;
use serde::Deserialize;

use crate::Result;
use crate::age::to_age;
use crate::header::Header;
use crate::helpers::{core_header, created, decode, missing};
use crate::renderer::Renderer;
use crate::row::Row;

/// `maxIPs` : au-delà, les ports d'une adresse sont tronqués.
const MAX_PORTS: usize = 3;

/// Le renderer d'endpoints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EndpointsRenderer;

/// `EndpointSubset`, réduit à ce que lit le rendu.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Subset {
    addresses: Option<Vec<Address>>,
    ports: Option<Vec<Port>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Address {
    ip: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Port {
    port: Option<i32>,
}

/// `processIPs` : `ip:ports` pour chaque adresse non vide. Le Go remplit un tableau de la taille
/// des adresses sans compter celles qu'il saute : leurs cases restent vides en fin de liste.
fn process_ips(addrs: &[Address], ports: &[String]) -> Vec<String> {
    let mut out: Vec<String> = addrs
        .iter()
        .filter_map(|a| a.ip.as_deref().filter(|ip| !ip.is_empty()))
        .map(|ip| {
            if ports.is_empty() {
                ip.to_owned()
            } else if ports.len() > MAX_PORTS {
                format!("{ip}:{}...", ports[..MAX_PORTS].join(","))
            } else {
                format!("{ip}:{}", ports.join(","))
            }
        })
        .collect();
    out.resize(addrs.len(), String::new());
    out
}

/// `toEPs`.
fn to_eps(ss: &[Subset]) -> String {
    ss.iter()
        .map(|s| {
            let ports: Vec<String> = s
                .ports
                .iter()
                .flatten()
                .map(|p| p.port.unwrap_or(0).to_string())
                .collect();
            process_ips(s.addresses.as_deref().unwrap_or_default(), &ports).join(",")
        })
        .collect::<Vec<_>>()
        .join(",")
}

impl Renderer for EndpointsRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&["NAMESPACE", "NAME", "ENDPOINTS", "AGE"])
    }

    /// Les adresses prêtes seulement (`notReadyAddresses` est ignoré).
    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let subsets: Vec<Subset> = decode(raw, "subsets", "endpoints subsets")?;
        let md = &raw.metadata;
        let ns = md.namespace.clone().unwrap_or_default();
        let name = md.name.clone().unwrap_or_default();
        let fields = vec![
            ns.clone(),
            name.clone(),
            missing(&to_eps(&subsets)),
            to_age(created(md), now),
        ];
        Ok(Row {
            id: k9s_kube::meta_fqn(&ns, &name),
            fields,
            age: created(md),
        })
    }
}
