//! Cycle de vie du client, `CanI`, caches, discovery disque et Table, contre un API server simulé
//! (service tower écrit à la main). Aucun cluster réel, aucun kubeconfig réel : fixture
//! `internal/client/testdata/config`, `$HOME` et cache dans des dossiers temporaires.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use http::{Request, Response};
use http_body_util::BodyExt as _;
use k9s_kube::{
    ApiClient, Config, ConfigFlags, DialFuture, Dialer, Error, Gvr, IncludeObject, KubeEnv,
    LIST_ACCESS, RestConfig, TableRequest, get_table, known, list_table,
};
use serde_json::{Value, json};

type Handler = dyn Fn(&str, &str, &Value) -> (u16, Value) + Send + Sync;

/// Une requête vue par le serveur simulé.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    uri: String,
    accept: String,
    body: Value,
}

#[derive(Clone)]
struct Server {
    handler: Arc<Handler>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    fn new(h: impl Fn(&str, &str, &Value) -> (u16, Value) + Send + Sync + 'static) -> Self {
        Self {
            handler: Arc::new(h),
            seen: Arc::default(),
        }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn count(&self, prefix: &str) -> usize {
        self.seen()
            .iter()
            .filter(|s| s.uri.starts_with(prefix))
            .count()
    }

    fn client(&self) -> kube::Client {
        let me = self.clone();
        let svc = tower::service_fn(move |req: Request<kube::client::Body>| {
            let me = me.clone();
            async move {
                let method = req.method().to_string();
                let uri = req
                    .uri()
                    .path_and_query()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                let accept = req
                    .headers()
                    .get(http::header::ACCEPT)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                let bytes = req
                    .into_body()
                    .collect()
                    .await
                    .map(|b| b.to_bytes())
                    .unwrap_or_default();
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let (code, out) = (me.handler)(&method, &uri, &body);
                me.seen
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(Seen {
                        method,
                        uri,
                        accept,
                        body,
                    });
                let mut resp = Response::new(kube::client::Body::from(
                    serde_json::to_vec(&out).unwrap_or_default(),
                ));
                *resp.status_mut() = http::StatusCode::from_u16(code)
                    .unwrap_or(http::StatusCode::INTERNAL_SERVER_ERROR);
                resp.headers_mut().insert(
                    http::header::CONTENT_TYPE,
                    http::HeaderValue::from_static("application/json"),
                );
                Ok::<_, Infallible>(resp)
            }
        });
        kube::Client::new(svc, "default")
    }
}

struct MockDialer {
    server: Server,
    dials: AtomicUsize,
}

impl Dialer for MockDialer {
    fn dial<'a>(
        &'a self,
        _rc: &'a RestConfig,
        _ns: &'a str,
        _rt: Option<Duration>,
    ) -> DialFuture<'a> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        let c = self.server.client();
        Box::pin(async move { Ok(c) })
    }
}

fn status(code: u16, msg: &str) -> (u16, Value) {
    (
        code,
        json!({"kind": "Status", "apiVersion": "v1", "status": "Failure", "message": msg, "code": code}),
    )
}

fn version() -> Value {
    json!({"major": "1", "minor": "35", "gitVersion": "v1.35.0", "gitCommit": "", "gitTreeState": "",
           "buildDate": "", "goVersion": "", "compiler": "", "platform": "linux/amd64"})
}

fn groups(with_metrics: bool) -> Value {
    let mut gg = vec![
        json!({"name": "apps", "versions": [{"groupVersion": "apps/v1", "version": "v1"}],
                             "preferredVersion": {"groupVersion": "apps/v1", "version": "v1"}}),
    ];
    if with_metrics {
        gg.push(json!({"name": "metrics.k8s.io",
                       "versions": [{"groupVersion": "metrics.k8s.io/v1beta1", "version": "v1beta1"}],
                       "preferredVersion": {"groupVersion": "metrics.k8s.io/v1beta1", "version": "v1beta1"}}));
    }
    json!({"kind": "APIGroupList", "apiVersion": "v1", "groups": gg})
}

/// Le serveur par défaut : version, groupes, SAR autorisées sauf le verbe `delete`, deux namespaces.
fn default_handler(method: &str, uri: &str, body: &Value) -> (u16, Value) {
    match (method, uri) {
        ("GET", "/version") => (200, version()),
        ("GET", "/apis") => (200, groups(false)),
        ("GET", "/api") => (
            200,
            json!({"kind": "APIVersions", "versions": ["v1"], "serverAddressByClientCIDRs": []}),
        ),
        ("POST", "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews?") => {
            let verb = body["spec"]["resourceAttributes"]["verb"]
                .as_str()
                .unwrap_or_default();
            let mut out = body.clone();
            out["status"] = json!({"allowed": verb != "delete"});
            (201, out)
        }
        ("GET", u) if u.starts_with("/api/v1/namespaces") => (
            200,
            json!({"kind": "NamespaceList", "apiVersion": "v1", "metadata": {},
                   "items": [{"metadata": {"name": "default"}}, {"metadata": {"name": "kube-system"}}]}),
        ),
        _ => status(404, "not found"),
    }
}

struct Fixture {
    _home: tempfile::TempDir,
    cache: tempfile::TempDir,
    server: Server,
    dialer: Arc<MockDialer>,
    now: Arc<Mutex<Instant>>,
    wall: Arc<Mutex<SystemTime>>,
}

fn kubeconfig_fixture() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../internal/client/testdata/config")
        .to_string_lossy()
        .into_owned()
}

impl Fixture {
    fn new(server: Server) -> Self {
        let dialer = Arc::new(MockDialer {
            server: server.clone(),
            dials: AtomicUsize::new(0),
        });
        Self {
            _home: tempfile::tempdir().unwrap_or_else(|e| panic!("{e}")),
            cache: tempfile::tempdir().unwrap_or_else(|e| panic!("{e}")),
            server,
            dialer,
            now: Arc::new(Mutex::new(Instant::now())),
            wall: Arc::new(Mutex::new(SystemTime::now())),
        }
    }

    fn config(&self, flags: ConfigFlags) -> Config {
        let env = KubeEnv {
            kubeconfig: None,
            home: Some(self._home.path().to_path_buf()),
            kubernetes_master: None,
            kube_cache_dir: Some(self.cache.path().to_path_buf()),
            cwd: None,
        };
        Config::with_env(
            ConfigFlags {
                kubeconfig: kubeconfig_fixture(),
                ..flags
            },
            env,
            "dev",
        )
    }

    fn client(&self, flags: ConfigFlags) -> ApiClient {
        let (n, w) = (Arc::clone(&self.now), Arc::clone(&self.wall));
        ApiClient::with_clocks(
            self.config(flags),
            Arc::clone(&self.dialer) as Arc<dyn Dialer>,
            Arc::new(move || *n.lock().unwrap_or_else(PoisonError::into_inner)),
            Arc::new(move || *w.lock().unwrap_or_else(PoisonError::into_inner)),
        )
    }

    fn advance(&self, d: Duration) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) += d;
        *self.wall.lock().unwrap_or_else(PoisonError::into_inner) += d;
    }
}

#[tokio::test]
async fn init_connection_without_metrics_server_is_ok() {
    let f = Fixture::new(Server::new(default_handler));
    let (a, res) =
        ApiClient::init_connection(f.config(ConfigFlags::default()), f.dialer.clone()).await;
    assert!(res.is_ok(), "{res:?}");
    assert!(a.connection_ok());
    assert!(!a.has_metrics().await);
    assert_eq!(f.server.count("/apis"), 1, "résultat metrics mis en cache");
    assert_eq!(a.active_context(), "fred");
    assert!(a.has_active_context());
    assert_eq!(a.active_namespace(), "");
    assert!(
        a.is_active_namespace("anything"),
        "namespace courant vide = tous"
    );
}

#[tokio::test]
async fn init_connection_detects_metrics_and_fails_on_api_error() {
    let f = Fixture::new(Server::new(|m, u, b| {
        if u == "/apis" {
            (200, groups(true))
        } else {
            default_handler(m, u, b)
        }
    }));
    let (a, res) =
        ApiClient::init_connection(f.config(ConfigFlags::default()), f.dialer.clone()).await;
    assert!(res.is_ok());
    assert!(a.has_metrics().await);

    let f = Fixture::new(Server::new(|_, _, _| status(500, "boom")));
    let (a, res) =
        ApiClient::init_connection(f.config(ConfigFlags::default()), f.dialer.clone()).await;
    assert!(matches!(res, Err(Error::Kube(_))), "{res:?}");
    assert!(!a.connection_ok());
    assert_eq!(
        a.dial()
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default(),
        "no connection to dial"
    );
    // Comme le `defer` Go : l'échec est mis en cache, l'appel suivant répond « pas de metrics-server ».
    assert!(!a.has_metrics().await);
}

#[tokio::test]
async fn can_i_reviews_each_verb_and_caches_with_go_key() {
    let f = Fixture::new(Server::new(default_handler));
    let a = f.client(ConfigFlags::default());
    let dp = Gvr::new(known::DP);
    assert_eq!(
        k9s_kube::can_i_cache_key("ns1", &dp, "nginx", &["get", "list"]),
        "ns1:apps/v1/deployments:nginx::get,list"
    );

    assert!(matches!(
        a.can_i("ns1", &dp, "nginx", &["get", "list"]).await,
        Ok(true)
    ));
    let sars: Vec<Seen> = f
        .server
        .seen()
        .into_iter()
        .filter(|s| s.method == "POST")
        .collect();
    assert_eq!(sars.len(), 2);
    let attrs = &sars[0].body["spec"]["resourceAttributes"];
    assert_eq!(
        attrs,
        &json!({"namespace": "ns1", "group": "apps", "version": "v1", "resource": "deployments",
                              "name": "nginx", "verb": "get"})
    );
    assert!(matches!(
        a.can_i("ns1", &dp, "nginx", &["get", "list"]).await,
        Ok(true)
    ));
    assert_eq!(
        f.server.count("/apis/authorization"),
        2,
        "deuxième appel servi par le cache"
    );

    // Refus : erreur au premier appel, `Ok(false)` depuis le cache.
    let denied = a.can_i("all", &dp, "nginx", &["get", "delete"]).await;
    assert_eq!(
        denied.err().map(|e| e.to_string()).unwrap_or_default(),
        "(delete) access denied for user on resource \"nginx\":apps/v1/deployments in namespace \"\""
    );
    assert!(matches!(
        a.can_i("all", &dp, "nginx", &["get", "delete"]).await,
        Ok(false)
    ));

    // Expiration après 5 min.
    f.advance(Duration::from_secs(301));
    let before = f.server.count("/apis/authorization");
    assert!(matches!(
        a.can_i("ns1", &dp, "nginx", &["get", "list"]).await,
        Ok(true)
    ));
    assert_eq!(f.server.count("/apis/authorization"), before + 2);
}

#[tokio::test]
async fn can_i_special_cases_namespaces_and_helm() {
    let f = Fixture::new(Server::new(default_handler));
    let a = f.client(ConfigFlags::default());
    assert!(matches!(
        a.can_i("-", &Gvr::new(known::NS), "kube-system", &["get"])
            .await,
        Ok(true)
    ));
    assert!(matches!(
        a.can_i("ns1", &Gvr::new(known::HM), "rel", &["list"]).await,
        Ok(true)
    ));
    assert!(matches!(
        a.can_i("ns1", &Gvr::new("v1/pods:log"), "p", &["get"])
            .await,
        Ok(true)
    ));
    let attrs: Vec<Value> = f
        .server
        .seen()
        .into_iter()
        .filter(|s| s.method == "POST")
        .map(|s| s.body["spec"]["resourceAttributes"].clone())
        .collect();
    assert_eq!(
        attrs[0]["namespace"], "kube-system",
        "le nom du namespace sert de namespace"
    );
    assert_eq!(attrs[1]["resource"], "secrets", "helm vérifie les secrets");
    assert_eq!(attrs[2]["subresource"], "log");
}

#[tokio::test]
async fn valid_namespaces_are_listed_then_cached() {
    let f = Fixture::new(Server::new(default_handler));
    let a = f.client(ConfigFlags::default());
    let nn = a.valid_namespace_names().await.unwrap_or_default();
    assert_eq!(
        nn.into_iter().collect::<Vec<_>>(),
        vec!["default", "kube-system"]
    );
    assert!(a.is_valid_namespace("kube-system").await);
    assert!(!a.is_valid_namespace("nope").await);
    assert!(
        a.is_valid_namespace("all").await
            && a.is_valid_namespace("*").await
            && a.is_valid_namespace("-").await
    );
    assert_eq!(f.server.count("/api/v1/namespaces"), 1);
    let sar = f
        .server
        .seen()
        .into_iter()
        .find(|s| s.method == "POST")
        .map(|s| s.body)
        .unwrap_or_default();
    assert_eq!(sar["spec"]["resourceAttributes"]["verb"], LIST_ACCESS[0]);
}

#[tokio::test]
async fn namespaces_without_list_right_cache_an_empty_set() {
    let f = Fixture::new(Server::new(|m, u, b| {
        if m == "POST" {
            let mut out = b.clone();
            out["status"] = json!({"allowed": false});
            return (201, out);
        }
        default_handler(m, u, b)
    }));
    let a = f.client(ConfigFlags::default());
    let err = a
        .valid_namespace_names()
        .await
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert_eq!(err, "user not authorized to list all namespaces");
    assert!(
        a.valid_namespace_names().await.is_ok_and(|n| n.is_empty()),
        "comme en Go, l'ensemble vide est en cache"
    );
}

#[tokio::test]
async fn server_version_is_cached() {
    let f = Fixture::new(Server::new(default_handler));
    let a = f.client(ConfigFlags::default());
    assert_eq!(
        a.server_version()
            .await
            .map(|v| v.git_version)
            .unwrap_or_default(),
        "v1.35.0"
    );
    assert_eq!(
        a.server_version()
            .await
            .map(|v| v.git_version)
            .unwrap_or_default(),
        "v1.35.0"
    );
    assert_eq!(f.server.count("/version"), 1);
}

#[tokio::test]
async fn check_connectivity_failure_marks_connection_and_clears_cache() {
    let up = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let u = Arc::clone(&up);
    let f = Fixture::new(Server::new(move |m, uri, b| {
        if u.load(Ordering::SeqCst) {
            default_handler(m, uri, b)
        } else {
            status(503, "down")
        }
    }));
    let a = f.client(ConfigFlags::default());
    assert!(a.check_connectivity().await);
    assert!(a.server_version().await.is_ok());
    up.store(false, Ordering::SeqCst);
    assert!(!a.check_connectivity().await);
    assert!(!a.connection_ok());
    assert!(
        a.server_version().await.is_err(),
        "cache vidé, plus de connexion"
    );
    up.store(true, Ordering::SeqCst);
    assert!(
        a.check_connectivity().await,
        "reconnexion : état remis à zéro"
    );
    assert!(a.connection_ok());
}

#[tokio::test]
async fn switch_context_rebuilds_client_and_resets_caches() {
    let f = Fixture::new(Server::new(default_handler));
    let a = f.client(ConfigFlags::default());
    a.with_config_mut(|c| c.set_proxy(Some("http://proxy:3128".to_owned())));
    assert!(a.rest_config().is_ok_and(|r| r.proxy_url.is_some()));
    assert!(matches!(
        a.can_i("ns1", &Gvr::new(known::POD), "", &["list"]).await,
        Ok(true)
    ));
    let dials = f.dialer.dials.load(Ordering::SeqCst);

    a.switch_context("blee")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(a.active_context(), "blee");
    assert_eq!(a.with_config(|c| c.flags().cluster.clone()), "blee");
    assert_eq!(a.active_namespace(), "zorg");
    assert!(
        a.rest_config().is_ok_and(|r| r.proxy_url.is_none()),
        "NewConfig(flags) perd le proxy"
    );
    assert!(
        f.dialer.dials.load(Ordering::SeqCst) > dials,
        "client reconstruit"
    );
    let sars = f.server.count("/apis/authorization");
    assert!(matches!(
        a.can_i("ns1", &Gvr::new(known::POD), "", &["list"]).await,
        Ok(true)
    ));
    assert_eq!(
        f.server.count("/apis/authorization"),
        sars + 1,
        "cache CanI vidé"
    );

    assert!(
        matches!(a.switch_context("nope").await, Err(Error::Config(m)) if m == "context \"nope\" does not exist")
    );
}

fn discovery_handler(_: &str, uri: &str, _: &Value) -> (u16, Value) {
    match uri {
        "/api" => (
            200,
            json!({"kind": "APIVersions", "versions": ["v1"], "serverAddressByClientCIDRs": []}),
        ),
        "/apis" => (200, groups(false)),
        "/api/v1" => (
            200,
            json!({"kind": "APIResourceList", "groupVersion": "v1", "resources": [
                {"name": "pods", "singularName": "pod", "namespaced": true, "kind": "Pod", "verbs": ["get", "list"]},
                {"name": "pods/log", "singularName": "", "namespaced": true, "kind": "Pod", "verbs": ["get"]}]}),
        ),
        "/apis/apps/v1" => (
            200,
            json!({"kind": "APIResourceList", "groupVersion": "apps/v1", "resources": [
                {"name": "deployments", "singularName": "deployment", "namespaced": true, "kind": "Deployment",
                 "verbs": ["get", "list"]}]}),
        ),
        _ => status(404, "not found"),
    }
}

#[tokio::test]
async fn discovery_is_cached_on_disk_for_five_minutes() {
    let f = Fixture::new(Server::new(discovery_handler));
    let a = f.client(ConfigFlags::default());
    let disco = a.cached_discovery().unwrap_or_else(|e| panic!("{e}"));
    assert!(
        disco
            .dir()
            .starts_with(f.cache.path().join("k9s-rs").join("discovery"))
    );
    assert!(disco.dir().ends_with("localhost_3002"));
    let client = a.dial().await.unwrap_or_else(|e| panic!("{e}"));

    let d = disco
        .server_groups_and_resources(&client)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let pref: Vec<(String, Vec<String>)> = d
        .preferred_resources()
        .into_iter()
        .map(|l| {
            (
                l.group_version,
                l.resources.into_iter().map(|r| r.name).collect(),
            )
        })
        .collect();
    assert_eq!(
        pref,
        vec![
            ("v1".into(), vec!["pods".into()]),
            ("apps/v1".into(), vec!["deployments".into()])
        ]
    );
    let calls = f.server.seen().len();

    // Un second client (nouveau processus) relit le disque.
    let b = f.client(ConfigFlags::default());
    let disco_b = b.cached_discovery().unwrap_or_else(|e| panic!("{e}"));
    let again = disco_b
        .server_groups_and_resources(&client)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(again.resources.len(), 2);
    assert_eq!(f.server.seen().len(), calls, "servi par le disque");

    f.advance(Duration::from_secs(301));
    disco_b
        .server_groups_and_resources(&client)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(f.server.seen().len() > calls, "expiré après 5 min");

    let calls = f.server.seen().len();
    disco_b.invalidate();
    disco_b
        .server_groups_and_resources(&client)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(f.server.seen().len() > calls, "invalidé");
}

fn table_page(rows: &[&str], cont: &str) -> Value {
    json!({
        "kind": "Table", "apiVersion": "meta.k8s.io/v1",
        "metadata": {"resourceVersion": "42", "continue": cont},
        "columnDefinitions": [
            {"name": "Name", "type": "string", "format": "name", "description": "", "priority": 0},
            {"name": "IP", "type": "string", "format": "", "description": "", "priority": 1}],
        "rows": rows.iter().map(|n| json!({
            "cells": [n, "10.0.0.1"],
            "object": {"kind": "PartialObjectMetadata", "apiVersion": "meta.k8s.io/v1",
                       "metadata": {"name": n, "namespace": "ns1", "uid": format!("uid-{n}"),
                                    "creationTimestamp": "2026-01-01T00:00:00Z"}}})).collect::<Vec<_>>(),
    })
}

#[tokio::test]
async fn table_request_pages_and_decodes_metadata() {
    let server = Server::new(|_, uri, _| {
        if uri.contains("continue=c1") {
            (200, table_page(&["p3"], ""))
        } else if uri.starts_with("/api/v1/namespaces/ns1/pods?") {
            (200, table_page(&["p1", "p2"], "c1"))
        } else if uri == "/apis/apps/v1/namespaces/ns1/deployments/web" {
            (200, table_page(&["web"], ""))
        } else if uri.starts_with("/api/v1/nodes") {
            (
                200,
                json!({"kind": "NodeList", "apiVersion": "v1", "items": []}),
            )
        } else {
            status(404, "not found")
        }
    });
    let client = server.client();
    let mut req = TableRequest::new(Gvr::new(known::POD), "ns1");
    req.label_selector = Some("app in (a,b)".to_owned());
    req.limit = Some(2);
    let t = list_table(&client, &req)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(t.pages, 2);
    assert_eq!(t.rows.len(), 3);
    assert_eq!(
        t.columns
            .iter()
            .map(|c| (c.name.as_str(), c.priority))
            .collect::<Vec<_>>(),
        vec![("Name", 0), ("IP", 1)]
    );
    assert_eq!(t.resource_version, "42");
    let meta = t.rows[2]
        .object
        .as_ref()
        .map(|o| o.metadata.clone())
        .unwrap_or_default();
    assert_eq!(
        (meta.name.as_deref(), meta.uid.as_deref()),
        (Some("p3"), Some("uid-p3"))
    );
    let seen = server.seen();
    assert_eq!(
        seen[0].uri,
        "/api/v1/namespaces/ns1/pods?includeObject=Metadata&labelSelector=app+in+%28a%2Cb%29&limit=2"
    );
    assert_eq!(seen[0].accept, k9s_kube::LIST_ACCEPT);
    assert!(seen[1].uri.ends_with("&limit=2&continue=c1"));

    let one = get_table(&client, &Gvr::new(known::DP), "ns1/web")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(one.rows.len(), 1);
    assert_eq!(server.seen()[2].accept, k9s_kube::GET_ACCEPT);

    let mut nodes = TableRequest::new(Gvr::new(known::NODE), "-");
    nodes.include_object = IncludeObject::None;
    nodes.limit = None;
    let err = list_table(&client, &nodes)
        .await
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(err.contains("expected a Table"), "{err}");
    assert_eq!(server.seen()[3].uri, "/api/v1/nodes?includeObject=None");
}

#[tokio::test]
async fn rest_config_builds_a_kube_config() {
    let f = Fixture::new(Server::new(default_handler));
    let rc = f
        .config(ConfigFlags {
            context: "blee".to_owned(),
            ..ConfigFlags::default()
        })
        .rest_config();
    let rc = rc.unwrap_or_else(|e| panic!("{e}"));
    let kc = rc
        .to_kube_config("zorg", Some(k9s_kube::READ_TIMEOUT))
        .await;
    // Les données de certificat de la fixture (« fred ») ne sont pas des PEM : kube-rs refuse au
    // moment de construire le client, pas avant.
    let kc = kc.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(kc.cluster_url.to_string(), "https://localhost:3001/");
    assert_eq!(kc.default_namespace, "zorg");
    assert!(kc.accept_invalid_certs);
    assert_eq!(kc.read_timeout, Some(Duration::from_secs(20)));
    let ua = kc
        .headers
        .iter()
        .find(|(k, _)| k == http::header::USER_AGENT)
        .map(|(_, v)| v.clone());
    assert_eq!(
        ua.and_then(|v| v.to_str().ok().map(str::to_owned)),
        Some(k9s_kube::user_agent("dev"))
    );
}
