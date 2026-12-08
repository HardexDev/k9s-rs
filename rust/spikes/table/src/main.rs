//! Spike S2 (jetable) : le rendu Table côté serveur, comme `internal/dao/table.go`.
//! Lecture seule : un GET avec `Accept: ...;as=Table;v=v1;g=meta.k8s.io`, paginé.
//!
//! Usage : table <group/version/resource | version/resource> [namespace] [--max-rows N]

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;

const ACCEPT: &str = "application/json;as=Table;v=v1;g=meta.k8s.io,application/json";

/// `meta.k8s.io/v1 Table` : seuls les champs utiles à k9s.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Table {
    kind: String,
    #[serde(default)]
    metadata: ListMeta,
    column_definitions: Vec<ColumnDefinition>,
    #[serde(default)]
    rows: Vec<TableRow>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ListMeta {
    #[serde(rename = "continue")]
    continue_: Option<String>,
    resource_version: Option<String>,
}

#[derive(Deserialize, Clone)]
struct ColumnDefinition {
    name: String,
    #[serde(rename = "type")]
    type_: String,
    #[serde(default)]
    format: String,
    /// 0 = colonne normale, > 0 = colonne « wide ».
    #[serde(default)]
    priority: i32,
}

#[derive(Deserialize)]
struct TableRow {
    cells: Vec<Value>,
    /// `PartialObjectMetadata` avec `includeObject=Metadata`.
    object: Option<PartialObject>,
}

#[derive(Deserialize)]
struct PartialObject {
    metadata: ObjectMeta,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObjectMeta {
    name: String,
    namespace: Option<String>,
    uid: Option<String>,
    creation_timestamp: Option<String>,
}

fn path_for(gvr: &str, ns: Option<&str>) -> Result<String> {
    let parts: Vec<&str> = gvr.split('/').collect();
    let (prefix, resource) = match parts.as_slice() {
        [version, resource] => (format!("/api/{version}"), *resource),
        [group, version, resource] => (format!("/apis/{group}/{version}"), *resource),
        _ => bail!("GVR attendu : group/version/resource ou version/resource"),
    };
    Ok(match ns {
        Some(ns) => format!("{prefix}/namespaces/{ns}/{resource}"),
        None => format!("{prefix}/{resource}"),
    })
}

fn cell_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let gvr = args.next().context("usage : table <gvr> [namespace] [--max-rows N]")?;
    let mut ns = None;
    let mut max_rows = 15usize;
    while let Some(a) = args.next() {
        if a == "--max-rows" {
            max_rows = args.next().context("--max-rows N")?.parse()?;
        } else {
            ns = Some(a);
        }
    }

    let mut config = kube::Config::infer().await?;
    config.read_timeout = Some(Duration::from_secs(30));
    let client = kube::Client::try_from(config)?;
    let base = path_for(&gvr, ns.as_deref())?;

    let t0 = Instant::now();
    let mut columns: Vec<ColumnDefinition> = Vec::new();
    let mut rows: Vec<TableRow> = Vec::new();
    let mut cont: Option<String> = None;
    let mut pages = 0;
    let mut rv = None;
    loop {
        let mut url = format!("{base}?limit=500&includeObject=Metadata");
        if let Some(c) = &cont {
            url.push_str("&continue=");
            url.push_str(c);
        }
        let req = http::Request::get(&url).header(http::header::ACCEPT, ACCEPT).body(Vec::new())?;
        let table: Table = client.request(req).await.with_context(|| format!("GET {url}"))?;
        if table.kind != "Table" {
            bail!("le serveur a répondu {} au lieu de Table", table.kind);
        }
        pages += 1;
        if columns.is_empty() {
            columns = table.column_definitions;
        }
        rows.extend(table.rows);
        rv = table.metadata.resource_version.or(rv);
        cont = table.metadata.continue_.filter(|c| !c.is_empty());
        if cont.is_none() {
            break;
        }
    }
    let elapsed = t0.elapsed();

    // Comme render/table.go : l'âge part en dernière colonne, les colonnes wide sont masquées.
    let mut order: Vec<usize> = (0..columns.len()).filter(|&i| columns[i].priority == 0).collect();
    if let Some(pos) = order.iter().position(|&i| columns[i].name == "Age") {
        let age = order.remove(pos);
        order.push(age);
    }
    let wide: Vec<&str> = columns.iter().filter(|c| c.priority > 0).map(|c| c.name.as_str()).collect();

    println!("{gvr} {} · {} lignes · {pages} page(s) · {elapsed:?} · rv {}", ns.as_deref().unwrap_or("(tous ns)"), rows.len(), rv.unwrap_or_default());
    println!(
        "colonnes : {}",
        columns.iter().map(|c| format!("{}:{}{}", c.name, c.type_, if c.format.is_empty() { String::new() } else { format!("/{}", c.format) })).collect::<Vec<_>>().join(", ")
    );
    println!("wide (masquées) : {}", if wide.is_empty() { "-".into() } else { wide.join(", ") });

    let mut header = vec!["NAMESPACE".to_owned()];
    header.extend(order.iter().map(|&i| columns[i].name.to_uppercase()));
    let body: Vec<Vec<String>> = rows
        .iter()
        .take(max_rows)
        .map(|r| {
            let meta = r.object.as_ref().map(|o| &o.metadata);
            let mut line = vec![meta.and_then(|m| m.namespace.clone()).unwrap_or_default()];
            line.extend(order.iter().map(|&i| r.cells.get(i).map(cell_text).unwrap_or_default()));
            line
        })
        .collect();
    let widths: Vec<usize> = (0..header.len())
        .map(|c| body.iter().map(|l| l[c].chars().count()).chain([header[c].len()]).max().unwrap_or(0).min(40))
        .collect();
    let fmt = |l: &[String]| l.iter().zip(&widths).map(|(s, w)| format!("{:<w$}", s.chars().take(*w).collect::<String>(), w = w)).collect::<Vec<_>>().join("  ");
    println!("{}", fmt(&header));
    for l in &body {
        println!("{}", fmt(l));
    }

    // Les métadonnées partielles donnent l'identifiant de ligne et l'âge, sans l'objet complet.
    let missing_meta = rows.iter().filter(|r| r.object.as_ref().is_none_or(|o| o.metadata.uid.is_none() || o.metadata.creation_timestamp.is_none())).count();
    let first = rows.first().and_then(|r| r.object.as_ref()).map(|o| &o.metadata);
    println!(
        "métadonnées : {} lignes sans uid ou creationTimestamp · exemple {} / {} / {}",
        missing_meta,
        first.map(|m| m.name.as_str()).unwrap_or("-"),
        first.and_then(|m| m.uid.as_deref()).unwrap_or("-"),
        first.and_then(|m| m.creation_timestamp.as_deref()).unwrap_or("-"),
    );
    Ok(())
}
