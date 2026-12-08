//! Rendu des services (`render/svc.go`).
//!
//! Non porté : `Healthy` (xray, pulse), les colonnes de `views.yaml`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use kube::core::DynamicObject;
use serde::Deserialize;

use crate::Result;
use crate::age::to_age;
use crate::header::Header;
use crate::helpers::{core_header, created, decode, map_to_str};
use crate::renderer::Renderer;
use crate::row::Row;

const LOAD_BALANCER: &str = "LoadBalancer";

/// Le renderer de services.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceRenderer;

/// `ServiceSpec`, réduit à ce que lit le rendu.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Spec {
    #[serde(rename = "type")]
    type_: Option<String>,
    #[serde(rename = "clusterIP")]
    cluster_ip: Option<String>,
    #[serde(rename = "externalIPs")]
    external_ips: Option<Vec<String>>,
    external_name: Option<String>,
    selector: Option<BTreeMap<String, String>>,
    ports: Option<Vec<Port>>,
}

/// `ServicePort`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Port {
    name: Option<String>,
    port: Option<i32>,
    node_port: Option<i32>,
    protocol: Option<String>,
}

/// `ServiceStatus`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Status {
    load_balancer: Option<LoadBalancer>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LoadBalancer {
    ingress: Option<Vec<Ingress>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Ingress {
    ip: Option<String>,
    hostname: Option<String>,
}

/// `toIP` : `None` et rien deviennent vides.
fn to_ip(ip: &str) -> &str {
    if ip == "None" { "" } else { ip }
}

/// `lbIngressIP` : l'IP, sinon le nom d'hôte, de chaque entrée.
fn lb_ingress_ip(st: &Status) -> String {
    st.load_balancer
        .iter()
        .flat_map(|lb| lb.ingress.iter().flatten())
        .filter_map(|i| {
            let ip = i.ip.as_deref().unwrap_or_default();
            let host = i.hostname.as_deref().unwrap_or_default();
            if !ip.is_empty() {
                Some(ip)
            } else if !host.is_empty() {
                Some(host)
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// `getSvcExtIPS`.
fn ext_ips(spec: &Spec, st: &Status) -> Vec<String> {
    let external = spec.external_ips.clone().unwrap_or_default();
    match spec.type_.as_deref().unwrap_or_default() {
        "NodePort" | "ClusterIP" => external,
        LOAD_BALANCER => {
            let lb = lb_ingress_ip(st);
            let mut out = Vec::new();
            if !lb.is_empty() {
                out.push(lb);
            }
            out.extend(external);
            out
        }
        "ExternalName" => vec![spec.external_name.clone().unwrap_or_default()],
        _ => Vec::new(),
    }
}

/// `toIPs` : triées, `<pending>` pour un load balancer qui n'en a pas.
fn to_ips(svc_type: &str, mut ips: Vec<String>) -> String {
    if ips.is_empty() {
        return if svc_type == LOAD_BALANCER {
            "<pending>".to_owned()
        } else {
            String::new()
        };
    }
    ips.sort();
    ips.join(",")
}

/// `ToPorts` : `nom:port►nodePort`, suivi de `╱protocole` hors TCP (protocole vide compris).
fn to_ports(pp: &[Port]) -> String {
    pp.iter()
        .map(|p| {
            let mut s = String::new();
            if let Some(n) = p.name.as_deref().filter(|n| !n.is_empty()) {
                s.push_str(n);
                s.push(':');
            }
            s.push_str(&format!(
                "{}►{}",
                p.port.unwrap_or(0),
                p.node_port.unwrap_or(0)
            ));
            let proto = p.protocol.as_deref().unwrap_or_default();
            if proto != "TCP" {
                s.push('╱');
                s.push_str(proto);
            }
            s
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Renderer for ServiceRenderer {
    type Input<'a> = &'a DynamicObject;

    fn header(&self, _ns: &str) -> Header {
        core_header(&[
            "NAMESPACE",
            "NAME",
            "TYPE",
            "CLUSTER-IP",
            "EXTERNAL-IP",
            "SELECTOR",
            "PORTS",
            "LABELS",
            "VALID",
            "AGE",
        ])
    }

    fn render(&self, raw: &DynamicObject, _ns: &str, now: Timestamp) -> Result<Row> {
        let spec: Spec = decode(raw, "spec", "service spec")?;
        let st: Status = decode(raw, "status", "service status")?;
        let md = &raw.metadata;
        let ns = md.namespace.clone().unwrap_or_default();
        let name = md.name.clone().unwrap_or_default();
        let svc_type = spec.type_.clone().unwrap_or_default();
        let fields = vec![
            ns.clone(),
            name.clone(),
            svc_type.clone(),
            to_ip(spec.cluster_ip.as_deref().unwrap_or_default()).to_owned(),
            to_ips(&svc_type, ext_ips(&spec, &st)),
            map_to_str(spec.selector.as_ref()),
            to_ports(spec.ports.as_deref().unwrap_or_default()),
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
