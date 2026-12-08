//! Cycle de vie des stores contre un API server simulé (service tower écrit à la main) : liste,
//! watch en flux (ajout, modification, suppression), erreurs, 410 Gone, refus RBAC, cache froid.
//! Aucun cluster, aucun kubeconfig réel : fixture `internal/client/testdata/config`, `$HOME` et
//! cache kube dans des dossiers temporaires.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use futures::Stream;
use http::{Request, Response};
use http_body::Frame;
use http_body_util::{BodyExt as _, StreamBody};
use k9s_cmd::labels::Selector;
use k9s_kube::{
    ApiClient, Config, ConfigFlags, DialFuture, Dialer, Gvr, KubeEnv, RestConfig, known,
};
use k9s_watch::{Error, Forwarder, Registry, Status, store_key};
use serde_json::{Value, json};
use tokio::sync::mpsc;

type Chunks = Pin<Box<dyn Stream<Item = Result<Frame<Bytes>, Infallible>> + Send>>;

/// L'état de l'API server simulé. Les objets sont rangés par collection (`/api/v1/pods`).
#[derive(Default)]
struct State {
    objects: BTreeMap<String, Vec<Value>>,
    rv: u64,
    watchers: Vec<(String, Option<String>, mpsc::UnboundedSender<Bytes>)>,
    list_fail: BTreeMap<String, u16>,
    list_hang: BTreeSet<String>,
    hung: Vec<mpsc::UnboundedSender<Bytes>>,
    denied: BTreeSet<String>,
    seen: Vec<String>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<State>>);

/// Une requête découpée : collection, namespace, nom.
struct Target {
    coll: String,
    ns: Option<String>,
    name: Option<String>,
}

fn parse(path: &str) -> Option<Target> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let (prefix, rest) = match segs.as_slice() {
        ["api", v, rest @ ..] => (format!("/api/{v}"), rest),
        ["apis", g, v, rest @ ..] => (format!("/apis/{g}/{v}"), rest),
        _ => return None,
    };
    let own = |s: &&str| Some((*s).to_owned());
    let (ns, res, name) = match rest {
        [res] => (None, *res, None),
        ["namespaces", ns, res] => (own(ns), *res, None),
        ["namespaces", ns, res, name] => (own(ns), *res, own(name)),
        [res, name] => (None, *res, own(name)),
        _ => return None,
    };
    Some(Target {
        coll: format!("{prefix}/{res}"),
        ns,
        name,
    })
}

fn ns_of(o: &Value) -> Option<&str> {
    o["metadata"]["namespace"].as_str()
}

fn name_of(o: &Value) -> &str {
    o["metadata"]["name"].as_str().unwrap_or_default()
}

fn status(code: u16, msg: &str) -> Value {
    json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
           "message": msg, "code": code})
}

fn once(v: &Value) -> Chunks {
    let b = Bytes::from(serde_json::to_vec(v).unwrap_or_default());
    Box::pin(futures::stream::iter([Ok(Frame::data(b))]))
}

fn channel(rx: mpsc::UnboundedReceiver<Bytes>) -> Chunks {
    Box::pin(futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|b| (Ok(Frame::data(b)), rx))
    }))
}

impl Fake {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Le nombre de requêtes dont `"MÉTHODE chemin?requête"` commence par `prefix`.
    fn count(&self, prefix: &str) -> usize {
        self.lock()
            .seen
            .iter()
            .filter(|s| s.starts_with(prefix))
            .count()
    }

    /// Le nombre de listes (hors watch) sur exactement ce chemin.
    fn lists(&self, path: &str) -> usize {
        self.lock()
            .seen
            .iter()
            .filter(|s| {
                s.strip_prefix("GET ")
                    .is_some_and(|u| u.split('?').next() == Some(path) && !u.contains("watch=true"))
            })
            .count()
    }

    fn open_watches(&self, coll: &str) -> usize {
        self.lock()
            .watchers
            .iter()
            .filter(|(c, _, tx)| c == coll && !tx.is_closed())
            .count()
    }

    fn deny(&self, res: &str) {
        self.lock().denied.insert(res.to_owned());
    }

    fn fail_list(&self, coll: &str, code: Option<u16>) {
        let mut st = self.lock();
        match code {
            Some(c) => st.list_fail.insert(coll.to_owned(), c),
            None => st.list_fail.remove(coll),
        };
    }

    fn hang_list(&self, coll: &str) {
        self.lock().list_hang.insert(coll.to_owned());
    }

    /// Range l'objet sans prévenir les watchers.
    fn put(&self, coll: &str, mut o: Value) -> Value {
        let mut st = self.lock();
        st.rv += 1;
        o["metadata"]["resourceVersion"] = json!(st.rv.to_string());
        let items = st.objects.entry(coll.to_owned()).or_default();
        items.retain(|x| (ns_of(x), name_of(x)) != (ns_of(&o), name_of(&o)));
        items.push(o.clone());
        o
    }

    fn send(&self, coll: &str, ns: Option<&str>, event: &Value) {
        let mut line = serde_json::to_vec(event).unwrap_or_default();
        line.push(b'\n');
        let mut st = self.lock();
        st.watchers.retain(|(_, _, tx)| !tx.is_closed());
        for (c, wns, tx) in &st.watchers {
            if c == coll && (wns.is_none() || wns.as_deref() == ns) {
                let _ = tx.send(Bytes::from(line.clone()));
            }
        }
    }

    /// Ajoute ou modifie l'objet et prévient les watchers.
    fn apply(&self, coll: &str, o: Value, kind: &str) {
        let o = self.put(coll, o);
        self.send(coll, ns_of(&o), &json!({"type": kind, "object": o}));
    }

    fn delete(&self, coll: &str, ns: &str, name: &str) {
        let gone = {
            let mut st = self.lock();
            st.rv += 1;
            let rv = st.rv.to_string();
            let items = st.objects.entry(coll.to_owned()).or_default();
            let pos = items
                .iter()
                .position(|x| ns_of(x) == Some(ns) && name_of(x) == name);
            pos.map(|i| {
                let mut o = items.remove(i);
                o["metadata"]["resourceVersion"] = json!(rv);
                o
            })
        };
        if let Some(o) = gone {
            self.send(coll, Some(ns), &json!({"type": "DELETED", "object": o}));
        }
    }

    fn watch_error(&self, coll: &str, code: u16) {
        let ev = json!({"type": "ERROR", "object": status(code, "too old resource version")});
        self.send(coll, None, &ev);
    }

    fn handle(&self, method: &str, uri: &str, body: &Value) -> (u16, Chunks) {
        let mut st = self.lock();
        st.seen.push(format!("{method} {uri}"));
        let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
        if method == "POST" && path == "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews" {
            let res = body["spec"]["resourceAttributes"]["resource"]
                .as_str()
                .unwrap_or_default();
            let mut out = body.clone();
            out["status"] = json!({"allowed": !st.denied.contains(res)});
            return (201, once(&out));
        }
        let Some(t) = parse(path) else {
            return (404, once(&status(404, "not found")));
        };
        let watch = query.split('&').any(|p| p == "watch=true");
        if watch {
            let (tx, rx) = mpsc::unbounded_channel();
            st.watchers.push((t.coll, t.ns, tx));
            return (200, channel(rx));
        }
        let items: Vec<Value> = st
            .objects
            .get(&t.coll)
            .into_iter()
            .flatten()
            .filter(|o| t.ns.is_none() || ns_of(o) == t.ns.as_deref())
            .cloned()
            .collect();
        if let Some(name) = t.name {
            return match items.into_iter().find(|o| name_of(o) == name) {
                Some(o) => (200, once(&o)),
                None => (404, once(&status(404, "not found"))),
            };
        }
        if let Some(code) = st.list_fail.get(&t.coll) {
            return (*code, once(&status(*code, "boom")));
        }
        if st.list_hang.contains(&t.coll) {
            let (tx, rx) = mpsc::unbounded_channel();
            st.hung.push(tx);
            return (200, channel(rx));
        }
        // Comme l'API server, les éléments d'une liste n'ont ni `kind` ni `apiVersion`.
        let items: Vec<Value> = items
            .into_iter()
            .map(|mut o| {
                if let Some(m) = o.as_object_mut() {
                    m.remove("kind");
                    m.remove("apiVersion");
                }
                o
            })
            .collect();
        let list = json!({"kind": "List", "apiVersion": "v1",
                          "metadata": {"resourceVersion": st.rv.to_string()}, "items": items});
        (200, once(&list))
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
                let bytes = req
                    .into_body()
                    .collect()
                    .await
                    .map(|b| b.to_bytes())
                    .unwrap_or_default();
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let (code, chunks) = me.handle(&method, &uri, &body);
                let mut resp = Response::new(StreamBody::new(chunks));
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

struct MockDialer(Fake);

impl Dialer for MockDialer {
    fn dial<'a>(
        &'a self,
        _rc: &'a RestConfig,
        _ns: &'a str,
        _rt: Option<Duration>,
    ) -> DialFuture<'a> {
        let c = self.0.client();
        Box::pin(async move { Ok(c) })
    }
}

struct Fixture {
    _home: tempfile::TempDir,
    _cache: tempfile::TempDir,
    fake: Fake,
    api: Arc<ApiClient>,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let cache = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let kubeconfig = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../internal/client/testdata/config")
            .to_string_lossy()
            .into_owned();
        let env = KubeEnv {
            kubeconfig: None,
            home: Some(home.path().to_path_buf()),
            kubernetes_master: None,
            kube_cache_dir: Some(cache.path().to_path_buf()),
            cwd: None,
        };
        let config = Config::with_env(
            ConfigFlags {
                kubeconfig,
                ..ConfigFlags::default()
            },
            env,
            "dev",
        );
        let fake = Fake::default();
        let api = Arc::new(ApiClient::new(config, Arc::new(MockDialer(fake.clone()))));
        Self {
            _home: home,
            _cache: cache,
            fake,
            api,
        }
    }

    fn registry(&self) -> Registry {
        Registry::new(Arc::clone(&self.api), tokio::runtime::Handle::current())
    }
}

const PODS: &str = "/api/v1/pods";
const SECRETS: &str = "/api/v1/secrets";
const RS: &str = "/apis/apps/v1/replicasets";

fn pod(ns: &str, name: &str, labels: &Value) -> Value {
    json!({"apiVersion": "v1", "kind": "Pod",
           "metadata": {"name": name, "namespace": ns, "labels": labels,
                        "creationTimestamp": "2020-01-01T00:00:00Z",
                        "managedFields": [{"manager": "kubectl", "operation": "Apply"}]},
           "spec": {"containers": [{"name": "c", "image": "nginx"}]}})
}

fn names(reg: &Registry, gvr: &Gvr, ns: &str, sel: Option<&Selector>) -> Vec<String> {
    let mut v: Vec<String> = reg
        .list(gvr, ns, sel)
        .objects
        .iter()
        .map(|o| {
            format!(
                "{}/{}",
                o.metadata.namespace.as_deref().unwrap_or("-"),
                o.metadata.name.as_deref().unwrap_or_default()
            )
        })
        .collect();
    v.sort();
    v
}

async fn wait(reg: &Registry, gvr: &Gvr, ns: &str, pred: impl FnMut(&Status) -> bool) -> Status {
    let mut rx = reg.subscribe(gvr, ns);
    let s = tokio::time::timeout(Duration::from_secs(120), rx.wait_for(pred)).await;
    match s {
        Ok(Ok(s)) => s.clone(),
        Ok(Err(e)) => panic!("statut fermé : {e}"),
        Err(_) => panic!(
            "délai dépassé, statut : {:?}",
            reg.list(gvr, ns, None).status
        ),
    }
}

#[test]
fn store_keys_follow_go_factories() {
    let po = Gvr::new(known::POD);
    let ns = Gvr::new(known::NS);
    assert_eq!(store_key(&po, "all").1, "");
    assert_eq!(store_key(&po, "").1, "");
    assert_eq!(store_key(&po, "-").1, "");
    assert_eq!(store_key(&po, "ns1").1, "ns1");
    assert_eq!(
        store_key(&ns, "ns1").1,
        "",
        "namespaces : toujours le store global"
    );
}

#[tokio::test(start_paused = true)]
async fn stores_start_lazily_one_per_gvr_and_namespace() {
    let f = Fixture::new();
    f.fake.put(PODS, pod("ns1", "p1", &json!({"app": "web"})));
    f.fake.put(PODS, pod("ns1", "p2", &json!({"app": "db"})));
    f.fake.put(PODS, pod("ns2", "p3", &json!({"app": "web"})));
    let reg = f.registry();
    let po = Gvr::new(known::POD);
    assert!(reg.keys().is_empty());
    assert_eq!(
        f.fake.count(""),
        0,
        "aucune requête avant la première demande"
    );

    let first = reg.list(&po, "ns1", None);
    assert!(!first.status.synced);
    assert!(first.objects.is_empty());
    assert!(first.status.running);

    wait(&reg, &po, "ns1", |s| s.synced).await;
    assert_eq!(names(&reg, &po, "ns1", None), ["ns1/p1", "ns1/p2"]);
    let p2 = reg
        .get(&po, "ns1/p2")
        .unwrap_or_else(|| panic!("p2 absent"));
    assert!(
        p2.metadata.managed_fields.is_none(),
        "managedFields retirés"
    );
    assert!(reg.get(&po, "ns1/nope").is_none());

    // `all` et `-` partagent le store global ; `ns1` garde le sien (une factory par namespace).
    let _ = reg.list(&po, "all", None);
    wait(&reg, &po, "", |s| s.synced).await;
    assert_eq!(names(&reg, &po, "-", None), ["ns1/p1", "ns1/p2", "ns2/p3"]);
    let web = Selector::parse("app=web").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(names(&reg, &po, "all", Some(&web)), ["ns1/p1", "ns2/p3"]);
    assert_eq!(
        reg.keys(),
        [(po.clone(), String::new()), (po.clone(), "ns1".to_owned())]
    );
    assert_eq!(
        f.fake.lists("/api/v1/namespaces/ns1/pods"),
        1,
        "store réutilisé"
    );
    assert_eq!(f.fake.lists(PODS), 1);
}

#[tokio::test(start_paused = true)]
async fn watch_events_add_modify_delete() {
    let f = Fixture::new();
    f.fake.put(PODS, pod("ns1", "p1", &json!({})));
    let reg = f.registry();
    let po = Gvr::new(known::POD);
    let _ = reg.list(&po, "ns1", None);
    let synced = wait(&reg, &po, "ns1", |s| s.synced).await;
    tokio::time::timeout(Duration::from_secs(60), async {
        while f.fake.open_watches(PODS) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("pas de watch ouvert"));

    f.fake.apply(PODS, pod("ns1", "p2", &json!({})), "ADDED");
    f.fake.apply(PODS, pod("ns2", "other", &json!({})), "ADDED");
    let v = wait(&reg, &po, "ns1", |s| s.version > synced.version)
        .await
        .version;
    assert_eq!(names(&reg, &po, "ns1", None), ["ns1/p1", "ns1/p2"]);

    f.fake
        .apply(PODS, pod("ns1", "p2", &json!({"tier": "new"})), "MODIFIED");
    let v = wait(&reg, &po, "ns1", |s| s.version > v).await.version;
    let p2 = reg
        .get(&po, "ns1/p2")
        .unwrap_or_else(|| panic!("p2 absent"));
    assert_eq!(
        p2.metadata
            .labels
            .as_ref()
            .and_then(|l| l.get("tier"))
            .map(String::as_str),
        Some("new")
    );
    assert!(p2.metadata.managed_fields.is_none());

    f.fake.delete(PODS, "ns1", "p1");
    wait(&reg, &po, "ns1", |s| s.version > v).await;
    assert_eq!(names(&reg, &po, "ns1", None), ["ns1/p2"]);
}

#[tokio::test(start_paused = true)]
async fn list_error_is_reported_then_cleared_after_backoff() {
    let f = Fixture::new();
    f.fake
        .put(RS, json!({"metadata": {"name": "rs1", "namespace": "ns1"}}));
    f.fake.fail_list(RS, Some(500));
    let reg = f.registry();
    let rs = Gvr::new(known::RS);
    let _ = reg.list(&rs, "ns1", None);
    let s = wait(&reg, &rs, "ns1", |s| s.error.is_some()).await;
    let err = s.error.unwrap_or_else(|| panic!("pas d'erreur"));
    assert_eq!(err.code, Some(500));
    assert!(err.message.contains("boom"), "{}", err.message);
    assert!(!s.synced);
    assert!(s.running, "le backoff relance la liste");

    f.fake.fail_list(RS, None);
    let s = wait(&reg, &rs, "ns1", |s| s.synced).await;
    assert!(s.error.is_none(), "erreur effacée par la synchro");
    assert_eq!(names(&reg, &rs, "ns1", None), ["ns1/rs1"]);
    assert!(f.fake.lists("/apis/apps/v1/namespaces/ns1/replicasets") >= 2);
}

#[tokio::test(start_paused = true)]
async fn gone_410_relists() {
    let f = Fixture::new();
    f.fake.put(PODS, pod("ns1", "p1", &json!({})));
    let reg = f.registry();
    let po = Gvr::new(known::POD);
    let _ = reg.list(&po, "", None);
    wait(&reg, &po, "", |s| s.synced).await;
    tokio::time::timeout(Duration::from_secs(60), async {
        while f.fake.open_watches(PODS) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("pas de watch ouvert"));

    // Des changements perdus pendant une coupure, puis l'API server répond 410 Gone.
    f.fake.delete(PODS, "nowhere", "x");
    {
        let mut st = f.fake.lock();
        st.objects.insert(PODS.to_owned(), Vec::new());
    }
    f.fake.put(PODS, pod("ns1", "p9", &json!({})));
    f.fake.watch_error(PODS, 410);
    let s = wait(&reg, &po, "", |s| {
        s.error.as_ref().is_some_and(|e| e.code == Some(410))
    })
    .await;
    assert!(
        s.synced,
        "le store garde l'ancien contenu pendant la relance"
    );
    wait(&reg, &po, "", |s| s.error.is_none()).await;
    assert_eq!(f.fake.lists(PODS), 2, "410 : nouvelle liste");
    assert_eq!(names(&reg, &po, "", None), ["ns1/p9"]);
}

#[tokio::test(start_paused = true)]
async fn denied_resource_reports_error_and_is_retried() {
    let f = Fixture::new();
    f.fake.deny("secrets");
    let reg = f.registry();
    let sec = Gvr::new(known::SEC);
    let _ = reg.list(&sec, "ns1", None);
    let s = wait(&reg, &sec, "ns1", |s| !s.running).await;
    let msg = s.error.map(|e| e.message).unwrap_or_default();
    assert!(msg.contains("(list) access denied"), "{msg}");
    assert_eq!(f.fake.count("GET /api/v1/namespaces/ns1/secrets"), 0);

    // Demande suivante : le store repart, avec l'erreur précédente en attendant. Le refus est
    // maintenant en cache côté ApiClient : message de k9s.
    let again = reg.list(&sec, "ns1", None);
    assert!(again.status.running);
    assert!(
        again.status.error.is_some(),
        "erreur gardée pendant la relance"
    );
    let s = wait(&reg, &sec, "ns1", |s| !s.running).await;
    assert_eq!(
        s.error.map(|e| e.message).as_deref(),
        Some(r#"[list] access denied on resource "ns1":"v1/secrets""#)
    );

    let e = reg.list_wait(&sec, "ns1", None).await;
    assert!(matches!(e, Err(Error::Access(_))), "{e:?}");
}

#[tokio::test(start_paused = true)]
async fn secrets_are_watched_like_any_resource() {
    let f = Fixture::new();
    f.fake.put(
        SECRETS,
        json!({"metadata": {"name": "s1", "namespace": "ns1"}, "type": "Opaque",
               "data": {"k": "dg=="}}),
    );
    let reg = f.registry();
    let sec = Gvr::new(known::SEC);
    let snap = reg
        .list_wait(&sec, "ns1", None)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(snap.status.synced);
    assert_eq!(snap.objects.len(), 1);
    assert_eq!(snap.objects[0].data["data"]["k"], "dg==");
}

/// Port de `TestFactoryGetColdCache` : la liste ne finit jamais, `get_wait` demande l'objet à
/// l'API server après 500 ms.
#[tokio::test(start_paused = true)]
async fn get_wait_on_cold_cache_asks_the_api_server() {
    let f = Fixture::new();
    f.fake.put(
        RS,
        json!({"apiVersion": "apps/v1", "kind": "ReplicaSet",
                          "metadata": {"name": "rs1", "namespace": "ns1"}}),
    );
    f.fake.hang_list(RS);
    let reg = f.registry();
    let rs = Gvr::new(known::RS);
    let o = reg
        .get_wait(&rs, "ns1/rs1")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(o.metadata.name.as_deref(), Some("rs1"));
    assert_eq!(
        f.fake
            .count("GET /apis/apps/v1/namespaces/ns1/replicasets/rs1"),
        1
    );
    assert!(!reg.list(&rs, "ns1", None).status.synced);
}

#[tokio::test(start_paused = true)]
async fn get_wait_on_synced_cache_reports_not_found() {
    let f = Fixture::new();
    f.fake.put(PODS, pod("ns1", "p1", &json!({})));
    let reg = f.registry();
    let po = Gvr::new(known::POD);
    let p1 = reg
        .get_wait(&po, "ns1/p1")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(p1.metadata.name.as_deref(), Some("p1"));
    let e = reg.get_wait(&po, "ns1/zz").await;
    assert_eq!(
        e.map(|_| ()).map_err(|e| e.to_string()),
        Err(r#"pods "zz" not found"#.to_owned())
    );
    let rs = Gvr::new(known::RS);
    f.fake
        .put(RS, json!({"metadata": {"name": "a", "namespace": "ns1"}}));
    let e = reg.get_wait(&rs, "ns1/zz").await;
    assert_eq!(
        e.map(|_| ()).map_err(|e| e.to_string()),
        Err(r#"replicasets.apps "zz" not found"#.to_owned())
    );
    assert_eq!(
        f.fake.count("GET /api/v1/namespaces/ns1/pods/"),
        0,
        "lu dans le cache"
    );
}

struct Fwd {
    id: String,
    age: SystemTime,
    stops: AtomicUsize,
}

impl Fwd {
    fn new(id: &str, age: SystemTime) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_owned(),
            age,
            stops: AtomicUsize::new(0),
        })
    }

    fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }
}

impl Forwarder for Fwd {
    fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }
    fn id(&self) -> String {
        self.id.clone()
    }
    fn container(&self) -> String {
        "c".to_owned()
    }
    fn port(&self) -> String {
        "8080:80".to_owned()
    }
    fn address(&self) -> String {
        "localhost".to_owned()
    }
    fn fqn(&self) -> String {
        self.id.clone()
    }
    fn active(&self) -> bool {
        true
    }
    fn set_active(&self, _: bool) {}
    fn age(&self) -> SystemTime {
        self.age
    }
    fn has_port_mapping(&self, m: &str) -> bool {
        m == "8080:80"
    }
}

#[tokio::test(start_paused = true)]
async fn stop_and_terminate() {
    let f = Fixture::new();
    let reg = f.registry();
    let po = Gvr::new(known::POD);
    let rs = Gvr::new(known::RS);
    let _ = reg.list(&po, "ns1", None);
    let _ = reg.list(&rs, "", None);
    wait(&reg, &po, "ns1", |s| s.synced).await;
    wait(&reg, &rs, "", |s| s.synced).await;
    let fw = Fwd::new("ns1/p1|c|8080:80", SystemTime::now());
    reg.add_forwarder(Arc::clone(&fw) as Arc<dyn Forwarder>);
    assert!(reg.forwarder_for("ns1/p1|c|8080:80").is_some());
    assert!(reg.forwarders().is_pod_forwarded("ns1/p1"));

    reg.stop(&po, "ns1");
    assert_eq!(reg.keys(), [(rs.clone(), String::new())]);
    tokio::time::timeout(Duration::from_secs(60), async {
        while f.fake.open_watches(PODS) > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("watch des pods toujours ouvert"));

    reg.terminate();
    assert!(reg.keys().is_empty());
    assert!(reg.forwarders().is_empty());
    assert_eq!(fw.stops(), 1);

    // Le registre resert après un changement de contexte.
    let _ = reg.list(&po, "ns1", None);
    wait(&reg, &po, "ns1", |s| s.synced).await;
    assert_eq!(f.fake.lists("/api/v1/namespaces/ns1/pods"), 2);
}

#[tokio::test(start_paused = true)]
async fn delete_forwarder_kills_by_pod_path() {
    let f = Fixture::new();
    let reg = f.registry();
    let a = Fwd::new("ns1/p1|c|8080:80", SystemTime::now());
    let b = Fwd::new("ns1/p1_1|c|8080:80", SystemTime::now());
    reg.add_forwarder(Arc::clone(&a) as Arc<dyn Forwarder>);
    reg.add_forwarder(Arc::clone(&b) as Arc<dyn Forwarder>);
    assert_eq!(reg.delete_forwarder("ns1/p1"), 1);
    assert_eq!((a.stops(), b.stops()), (1, 0));
    assert_eq!(
        reg.forwarders().keys().collect::<Vec<_>>(),
        ["ns1/p1_1|c|8080:80"]
    );
}

#[tokio::test(start_paused = true)]
async fn validate_port_forwards_drops_dead_or_recreated_pods() {
    let f = Fixture::new();
    let mut young = pod("ns1", "young", &json!({}));
    young["metadata"]["creationTimestamp"] = json!("2999-01-01T00:00:00Z");
    f.fake.put(PODS, pod("ns1", "old", &json!({})));
    f.fake.put(PODS, young);
    let reg = f.registry();
    let now = SystemTime::now();
    let old = Fwd::new("ns1/old|c|8080:80", now);
    let young = Fwd::new("ns1/young|c|8080:80", now);
    let gone = Fwd::new("ns1/gone|c|8080:80", now);
    for fw in [&old, &young, &gone] {
        reg.add_forwarder(Arc::clone(fw) as Arc<dyn Forwarder>);
    }

    // Cache froid : rien n'est tué (écart assumé avec Go).
    reg.validate_port_forwards();
    assert_eq!(reg.forwarders().len(), 3);

    wait(&reg, &Gvr::new(known::POD), "ns1", |s| s.synced).await;
    reg.validate_port_forwards();
    assert_eq!(
        reg.forwarders().keys().collect::<Vec<_>>(),
        ["ns1/old|c|8080:80"]
    );
    assert_eq!((old.stops(), young.stops(), gone.stops()), (0, 1, 1));

    // Une clé mal formée arrête la vérification, comme le `return` de Go.
    reg.add_forwarder(Fwd::new("a-bad-key", now) as Arc<dyn Forwarder>);
    reg.add_forwarder(Fwd::new("ns1/gone2|c|1:1", now) as Arc<dyn Forwarder>);
    reg.validate_port_forwards();
    assert_eq!(reg.forwarders().len(), 3);
}

/// L'UI n'est pas `async` : le registre se pilote depuis un thread hors runtime.
#[test]
fn usable_from_a_thread_without_runtime() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap_or_else(|e| panic!("{e}"));
    let f = Fixture::new();
    f.fake.put(PODS, pod("ns1", "p1", &json!({})));
    let reg = Registry::new(Arc::clone(&f.api), rt.handle().clone());
    let po = Gvr::new(known::POD);
    let ui = reg.clone();
    let synced = std::thread::spawn(move || {
        for _ in 0..500 {
            let s = ui.list(&po, "ns1", None);
            if s.status.synced {
                return s.objects.len();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        0
    })
    .join()
    .unwrap_or_else(|_| panic!("thread UI en panique"));
    assert_eq!(synced, 1);
    reg.terminate();
}
