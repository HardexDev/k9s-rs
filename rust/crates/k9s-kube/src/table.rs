//! Rendu `meta.k8s.io/v1 Table` côté serveur (`internal/dao/table.go`, spike S2) : un GET avec
//! `Accept: application/json;as=Table;...`, paginé, qui renvoie colonnes, cellules et métadonnées
//! partielles de chaque ligne.
//!
//! k9s (Go) ne pagine pas ; ici `limit` coupe la liste en pages (S2 : 15 000 events en 31 pages).
//! La colonne `Namespace` que k9s ajoute en tête est l'affaire du rendu, pas de cette requête.

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use serde::Deserialize;
use serde_json::Value;

use crate::Error;
use crate::gvr::Gvr;
use crate::ns::CLUSTER_SCOPE;

/// L'en-tête `Accept` d'une liste (`header` dans `dao/table.go`).
pub const LIST_ACCEPT: &str = "application/json;as=Table;v=v1;g=meta.k8s.io,application/json;as=Table;v=v1beta1;\
                               g=meta.k8s.io,application/json";
/// L'en-tête `Accept` d'un objet seul (`gvFmt` dans `dao/table.go`).
pub const GET_ACCEPT: &str = "application/json;as=Table;v=v1;g=meta.k8s.io, application/json";

/// Taille de page par défaut.
pub const DEFAULT_PAGE_SIZE: u32 = 500;

/// Ce que chaque ligne embarque de l'objet (`includeObject`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IncludeObject {
    /// Rien.
    None,
    /// `PartialObjectMetadata` : nom, namespace, uid, labels, dates… (défaut de k9s).
    #[default]
    Metadata,
    /// L'objet complet.
    Object,
}

impl IncludeObject {
    fn as_str(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Metadata => "Metadata",
            Self::Object => "Object",
        }
    }
}

/// Une requête de liste en Table.
#[derive(Clone, Debug)]
pub struct TableRequest {
    /// La ressource.
    pub gvr: Gvr,
    /// Le namespace ; vide ou `-` pour tous / ressource non namespacée.
    pub namespace: String,
    /// Sélecteur de labels.
    pub label_selector: Option<String>,
    /// Sélecteur de champs.
    pub field_selector: Option<String>,
    /// Contenu de l'objet de chaque ligne.
    pub include_object: IncludeObject,
    /// Taille de page ; `None` = une seule requête sans limite, comme k9s.
    pub limit: Option<u32>,
}

impl TableRequest {
    /// Une liste de `gvr` dans `namespace`, métadonnées incluses, pages de 500.
    #[must_use]
    pub fn new(gvr: Gvr, namespace: &str) -> Self {
        Self {
            gvr,
            namespace: namespace.to_owned(),
            label_selector: None,
            field_selector: None,
            include_object: IncludeObject::Metadata,
            limit: Some(DEFAULT_PAGE_SIZE),
        }
    }
}

/// Une colonne de la Table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ColumnDefinition {
    /// Nom affiché (« Name », « Ready »…).
    pub name: String,
    /// Type OpenAPI : `string`, `integer`, `number`, `boolean`, `date`.
    #[serde(rename = "type")]
    pub type_: String,
    /// Format OpenAPI (`name`, `date-time`…).
    pub format: String,
    /// Description.
    pub description: String,
    /// 0 = colonne normale ; > 0 = colonne « wide ».
    pub priority: i32,
}

/// L'objet d'une ligne : ses métadonnées typées et le JSON reçu.
#[derive(Clone, Debug, PartialEq)]
pub struct RowObject {
    /// `metadata` de l'objet (partiel ou complet).
    pub metadata: ObjectMeta,
    /// L'objet tel que reçu.
    pub raw: Value,
}

/// Une ligne de la Table.
#[derive(Clone, Debug, PartialEq)]
pub struct TableRow {
    /// Les cellules, dans l'ordre des colonnes.
    pub cells: Vec<Value>,
    /// L'objet, selon `includeObject`.
    pub object: Option<RowObject>,
}

/// Une Table complète (toutes pages).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    /// Les colonnes (celles de la première page).
    pub columns: Vec<ColumnDefinition>,
    /// Les lignes de toutes les pages.
    pub rows: Vec<TableRow>,
    /// `resourceVersion` de la dernière page.
    pub resource_version: String,
    /// Nombre de requêtes faites.
    pub pages: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireTable {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    metadata: WireListMeta,
    #[serde(default)]
    column_definitions: Vec<ColumnDefinition>,
    #[serde(default)]
    rows: Vec<WireRow>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct WireListMeta {
    #[serde(rename = "continue")]
    continue_: Option<String>,
    resource_version: Option<String>,
}

#[derive(Deserialize)]
struct WireRow {
    #[serde(default)]
    cells: Vec<Value>,
    #[serde(default)]
    object: Option<Value>,
}

/// Le chemin REST : `/api/v1` ou `/apis/<g>/<v>`, puis le namespace, la ressource et le nom.
#[must_use]
pub fn resource_path(gvr: &Gvr, ns: &str, name: Option<&str>) -> String {
    let mut p = if gvr.g().is_empty() {
        format!("/api/{}", gvr.v())
    } else {
        format!("/apis/{}/{}", gvr.g(), gvr.v())
    };
    if !ns.is_empty() && ns != CLUSTER_SCOPE {
        p.push_str("/namespaces/");
        p.push_str(ns);
    }
    p.push('/');
    p.push_str(gvr.r());
    if let Some(n) = name {
        p.push('/');
        p.push_str(n);
    }
    p
}

fn decode_row(r: WireRow) -> TableRow {
    let object = r.object.filter(|o| !o.is_null()).map(|raw| {
        let metadata = raw
            .get("metadata")
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        RowObject { metadata, raw }
    });
    TableRow {
        cells: r.cells,
        object,
    }
}

async fn fetch_page(client: &kube::Client, url: &str, accept: &str) -> Result<WireTable, Error> {
    let req = http::Request::get(url)
        .header(http::header::ACCEPT, accept)
        .body(Vec::new())
        .map_err(|e| Error::Config(e.to_string()))?;
    let t: WireTable = client.request(req).await?;
    if t.kind != "Table" {
        return Err(Error::Config(format!(
            "expected a Table from {url}, got kind {:?}",
            t.kind
        )));
    }
    Ok(t)
}

/// Liste une ressource en Table, page après page.
///
/// # Errors
/// Erreur d'API, ou réponse qui n'est pas une Table.
pub async fn list_table(client: &kube::Client, req: &TableRequest) -> Result<Table, Error> {
    let base = resource_path(&req.gvr, &req.namespace, None);
    let mut table = Table::default();
    let mut cont: Option<String> = None;
    loop {
        // Le sérialiseur n'est pas `Send` : il vit dans un bloc, pas à travers l'`await`.
        let url = {
            let mut q = form_urlencoded::Serializer::new(String::new());
            q.append_pair("includeObject", req.include_object.as_str());
            if let Some(l) = req.label_selector.as_deref().filter(|s| !s.is_empty()) {
                q.append_pair("labelSelector", l);
            }
            if let Some(f) = req.field_selector.as_deref().filter(|s| !s.is_empty()) {
                q.append_pair("fieldSelector", f);
            }
            if let Some(limit) = req.limit {
                q.append_pair("limit", &limit.to_string());
            }
            if let Some(c) = &cont {
                q.append_pair("continue", c);
            }
            format!("{base}?{}", q.finish())
        };
        let page = fetch_page(client, &url, LIST_ACCEPT).await?;
        table.pages += 1;
        if table.columns.is_empty() {
            table.columns = page.column_definitions;
        }
        table.rows.extend(page.rows.into_iter().map(decode_row));
        if let Some(rv) = page.metadata.resource_version {
            table.resource_version = rv;
        }
        cont = page.metadata.continue_.filter(|c| !c.is_empty());
        if cont.is_none() || req.limit.is_none() {
            return Ok(table);
        }
    }
}

/// Un seul objet en JSON, tel que le serveur le rend (`Generic.Get` de k9s, vue YAML) ; `path`
/// est `ns/name` ou `-/name`. Le serveur remplit `kind` et `apiVersion`.
///
/// # Errors
/// Erreur d'API.
pub async fn get_object(
    client: &kube::Client,
    gvr: &Gvr,
    path: &str,
) -> Result<serde_json::Value, Error> {
    let (ns, n) = crate::ns::namespaced(path);
    let url = resource_path(gvr, ns, Some(n));
    let req = http::Request::get(url)
        .header(http::header::ACCEPT, "application/json")
        .body(Vec::new())
        .map_err(|e| Error::Config(e.to_string()))?;
    Ok(client.request(req).await?)
}

/// Un seul objet en Table (`Table.Get` de k9s) ; `path` est `ns/name` ou `-/name`.
///
/// # Errors
/// Erreur d'API, ou réponse qui n'est pas une Table.
pub async fn get_table(client: &kube::Client, gvr: &Gvr, path: &str) -> Result<Table, Error> {
    let (ns, n) = crate::ns::namespaced(path);
    let url = resource_path(gvr, ns, Some(n));
    let page = fetch_page(client, &url, GET_ACCEPT).await?;
    Ok(Table {
        columns: page.column_definitions,
        rows: page.rows.into_iter().map(decode_row).collect(),
        resource_version: page.metadata.resource_version.unwrap_or_default(),
        pages: 1,
    })
}
