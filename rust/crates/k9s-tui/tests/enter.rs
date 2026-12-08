//! Entrée sur chaque ressource (`enterCmd` et les `SetEnterFn` de `internal/view`) et vue des
//! conteneurs d'un pod, sur `TestBackend` avec une source factice : aucun cluster, aucune config
//! lue sur disque.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
use k9s_cmd::labels::Selector;
use k9s_kube::{ColumnDefinition, Gvr, RowObject, Table, TableRow, known};
use k9s_tui::views::logs::LogTarget;
use k9s_tui::views::{Browser, BrowserEnv, DataSource, Fetch, Fetched, Got, Payload, Query, Spec};
use k9s_tui::{AppState, Cmd, Effect, FlashLevel, Key, KeyOutcome, Msg, Theme, View, update};
use kube::core::DynamicObject;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::{Value, json};

const W: u16 = 200;
const H: u16 = 12;

/// Source factice : une liste par ressource, un objet par `gvr|chemin`, et le journal des
/// requêtes et des lectures reçues.
#[derive(Default)]
struct Fake {
    lists: RefCell<HashMap<String, Fetch>>,
    objects: RefCell<HashMap<String, Got>>,
    queries: RefCell<Vec<Query>>,
    gets: RefCell<Vec<String>>,
}

impl Fake {
    fn list(&self, gvr: &str, f: Fetch) {
        self.lists.borrow_mut().insert(gvr.to_owned(), f);
    }

    fn object(&self, gvr: &str, path: &str, g: Got) {
        self.objects.borrow_mut().insert(format!("{gvr}|{path}"), g);
    }

    fn last(&self) -> Query {
        self.queries.borrow().last().cloned().expect("une requête")
    }
}

impl DataSource for Fake {
    fn fetch(&self, q: &Query) -> Fetch {
        self.queries.borrow_mut().push(q.clone());
        self.lists
            .borrow()
            .get(&q.gvr.to_string())
            .cloned()
            .unwrap_or(Fetch::Pending)
    }

    fn get(&self, gvr: &Gvr, path: &str) -> Got {
        let key = format!("{gvr}|{path}");
        self.gets.borrow_mut().push(key.clone());
        self.objects
            .borrow()
            .get(&key)
            .cloned()
            .unwrap_or_else(|| Got::Failed(format!("{path:?} not found")))
    }
}

fn env(src: &Rc<Fake>) -> Rc<BrowserEnv> {
    let source: Rc<dyn DataSource> = src.clone();
    Rc::new(BrowserEnv {
        source,
        refresh: Duration::from_secs(2),
        gpu_vendors: Vec::new(),
        clock: Rc::new(|| "2026-12-08T00:00:00Z".parse().expect("date")),
        namespaces: RefCell::default(),
        read_only: std::cell::Cell::new(false),
    })
}

fn objects(oo: Vec<Arc<DynamicObject>>, synced: bool) -> Fetch {
    Fetch::Ready(Fetched {
        payload: Payload::Objects(oo),
        synced,
        error: None,
    })
}

fn obj(v: Value) -> Arc<DynamicObject> {
    Arc::new(serde_json::from_value(v).expect("objet"))
}

/// Un pod à quatre conteneurs : un sidecar d'init, deux principaux, un éphémère.
fn api_pod() -> Arc<DynamicObject> {
    obj(json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": "api", "namespace": "default", "creationTimestamp": "2026-12-07T00:00:00Z"},
        "spec": {
            "initContainers": [{"name": "proxy", "image": "envoy", "restartPolicy": "Always"}],
            "containers": [
                {"name": "app", "image": "api:1", "livenessProbe": {"exec": {"command": ["true"]}},
                 "ports": [{"name": "http", "containerPort": 8080, "protocol": "TCP"}]},
                {"name": "worker", "image": "worker:1"},
            ],
            "ephemeralContainers": [{"name": "debug", "image": "busybox", "targetContainerName": "app"}],
        },
        "status": {
            "phase": "Running",
            "initContainerStatuses": [{"name": "proxy", "image": "envoy", "imageID": "", "ready": true,
                "restartCount": 0, "state": {"running": {}}}],
            "containerStatuses": [
                {"name": "app", "image": "api:1", "imageID": "", "ready": true, "restartCount": 0,
                 "state": {"running": {}}},
                {"name": "worker", "image": "worker:1", "imageID": "", "ready": false, "restartCount": 4,
                 "state": {"waiting": {"reason": "CrashLoopBackOff"}}},
            ],
        },
    }))
}

fn screen(v: &dyn View) -> String {
    let mut t = Terminal::new(TestBackend::new(W, H)).expect("terminal");
    let theme = Theme::stock();
    t.draw(|f| v.render(f.area(), f.buffer_mut(), &theme))
        .expect("draw");
    let buf = t.backend().buffer().clone();
    (0..H)
        .map(|y| {
            (0..W)
                .map(|x| buf[(x, y)].symbol().to_owned())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn handled(o: KeyOutcome) -> Vec<Effect> {
    match o {
        KeyOutcome::Handled(fx) => fx,
        KeyOutcome::Ignored => panic!("touche ignorée"),
    }
}

/// Un navigateur démarré et rafraîchi une fois.
fn browser(src: &Rc<Fake>, gvr: &str, kind: &str, namespaced: bool, ns: &str) -> Browser {
    let mut b = Browser::new(Spec::new(Gvr::new(gvr), kind, namespaced, ns), env(src));
    b.start();
    b.tick(Instant::now());
    b
}

/// Une Table d'une ligne par objet `(namespace, nom, propriétaire)`.
fn table(rows: &[(&str, &str, Option<&str>)]) -> Fetch {
    let rows = rows
        .iter()
        .map(|(ns, name, owner)| {
            let metadata = ObjectMeta {
                name: Some((*name).to_owned()),
                namespace: (!ns.is_empty()).then(|| (*ns).to_owned()),
                owner_references: owner.map(|o| {
                    vec![OwnerReference {
                        name: o.to_owned(),
                        kind: "CronJob".to_owned(),
                        ..OwnerReference::default()
                    }]
                }),
                ..ObjectMeta::default()
            };
            TableRow {
                cells: vec![json!(name)],
                object: Some(RowObject {
                    metadata,
                    raw: Value::Null,
                }),
            }
        })
        .collect();
    Fetch::Ready(Fetched {
        payload: Payload::Table(Table {
            columns: vec![ColumnDefinition {
                name: "Name".to_owned(),
                type_: "string".to_owned(),
                format: "name".to_owned(),
                ..ColumnDefinition::default()
            }],
            rows,
            ..Table::default()
        }),
        synced: true,
        error: None,
    })
}

/// `[UseNamespace(ns), Push(vue)]` : la vue empilée, démarrée et rafraîchie une fois.
fn pushed_with_ns(mut fx: Vec<Effect>, ns: &str) -> Box<dyn View> {
    assert_eq!(fx.len(), 2, "{fx:?}");
    let Some(Effect::Push(mut v)) = fx.pop() else {
        panic!("une vue empilée : {fx:?}")
    };
    assert!(
        matches!(&fx[..], [Effect::Cmd(Cmd::UseNamespace(n))] if n == ns),
        "{fx:?}"
    );
    v.start();
    v.tick(Instant::now());
    v
}

fn flashes(fx: &[Effect]) -> Vec<(FlashLevel, String)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Flash(l, m) => Some((*l, m.clone())),
            _ => None,
        })
        .collect()
}

/// Entrée sur le pod `default/api` : la vue de ses conteneurs, démarrée.
fn containers_of(src: &Rc<Fake>) -> Box<dyn View> {
    let mut pods = browser(src, known::POD, "Pod", true, "default");
    let mut fx = handled(pods.handle_key(Key::Enter));
    let (Some(Effect::Push(mut co)), true) = (fx.pop(), fx.is_empty()) else {
        panic!("vue des conteneurs")
    };
    co.start();
    co
}

#[test]
fn pod_vers_ses_conteneurs() {
    let src = Rc::new(Fake::default());
    src.list(known::POD, objects(vec![api_pod()], true));
    let mut st = AppState::default();
    st.push_view(Box::new(browser(&src, known::POD, "Pod", true, "default")));

    update(&mut st, Msg::Key(Key::Enter));
    assert_eq!(st.stack.crumbs(), ["Pod", "Containers"]);
    update(&mut st, Msg::Tick(Instant::now()));
    let q = src.last();
    assert_eq!(
        (q.gvr, q.ns.as_str(), q.labels, q.fields),
        (Gvr::new(known::POD), "default", None, None),
        "les conteneurs viennent du pod, relu dans le cache des pods"
    );

    let co = st.stack.top().expect("vue des conteneurs");
    let s = screen(co);
    assert!(s.contains(" containers(default/api)[4] "), "{s}");
    for h in [
        "IDX",
        "NAME",
        "PF",
        "IMAGE",
        "READY",
        "STATE",
        "RESTARTS",
        "PROBES(L:R:S)",
        "PORTS",
    ] {
        assert!(s.contains(h), "{h} : {s}");
    }
    // Tri par IDX croissant (`SetSortCol("IDX", true)`) : éphémères, init, principaux.
    let rows: Vec<_> = s
        .lines()
        .filter_map(|l| {
            ["E1", "I1", "M1", "M2"]
                .iter()
                .find(|i| l.contains(&format!(" {i} ")))
                .map(|i| (*i, l.to_owned()))
        })
        .collect();
    let order: Vec<_> = rows.iter().map(|(i, _)| *i).collect();
    assert_eq!(order, ["E1", "I1", "M1", "M2"], "{s}");
    assert!(rows[2].1.contains("on:off:off") && rows[2].1.contains("http:8080"));
    assert!(rows[3].1.contains("CrashLoopBackOff"), "{s}");

    // Ni YAML, ni describe, ni suppression (pseudo-ressource de k9s, sans verbes) ; les logs.
    let hints: Vec<_> = co.hints().into_iter().map(|h| h.description).collect();
    assert!(hints.iter().any(|h| h == "Logs") && hints.iter().any(|h| h == "Logs Previous"));
    for h in ["YAML", "Describe", "Delete", "Kill"] {
        assert!(!hints.iter().any(|x| x == h), "{h} : {hints:?}");
    }
}

#[test]
fn conteneur_vers_ses_logs() {
    let src = Rc::new(Fake::default());
    src.list(known::POD, objects(vec![api_pod()], true));
    let mut co = containers_of(&src);
    co.tick(Instant::now());
    // E1, I1, M1 : deux lignes plus bas, le conteneur `app`.
    co.handle_key(Key::Down);
    co.handle_key(Key::Down);
    for (k, prev) in [
        (Key::Enter, false),
        (Key::Char('l'), false),
        (Key::Char('p'), true),
    ] {
        let fx = handled(co.handle_key(k));
        let [Effect::Cmd(Cmd::Logs(r))] = &fx[..] else {
            panic!("{k:?} : {fx:?}")
        };
        assert_eq!(r.opts.path, "default/api");
        assert_eq!(r.opts.container, "app");
        assert!(r.opts.single_container && !r.opts.all_containers);
        assert!(r.opts.default_container.is_empty(), "pas de bascule `a`");
        assert_eq!(r.opts.previous, prev, "{k:?}");
        let LogTarget::Pod(cc) = &r.target else {
            panic!("logs d'un pod")
        };
        assert_eq!(cc.main, ["app", "worker"]);
    }
}

#[test]
fn conteneurs_d_un_pod_absent() {
    let src = Rc::new(Fake::default());
    src.list(known::POD, objects(vec![api_pod()], true));
    let mut co = containers_of(&src);
    // Cache pas encore synchronisé : on attend, sans erreur.
    src.list(known::POD, objects(Vec::new(), false));
    assert!(flashes(&co.tick(Instant::now())).is_empty());
    // Synchronisé et toujours absent : le pod a disparu.
    src.list(known::POD, objects(Vec::new(), true));
    let fx = co.tick(Instant::now() + Duration::from_secs(3));
    assert_eq!(
        flashes(&fx),
        [(
            FlashLevel::Err,
            "failed to locate pod \"default/api\": pods \"api\" not found".to_owned()
        )]
    );
}

/// Les workloads et les services : l'objet entier est lu pour son sélecteur.
#[test]
fn workloads_et_services_vers_leurs_pods() {
    let label_selector = json!({
        "matchLabels": {"app": "web"},
        "matchExpressions": [{"key": "tier", "operator": "NotIn", "values": ["db"]}],
    });
    let cases = [
        (
            known::STS,
            "StatefulSet",
            label_selector.clone(),
            "app=web,tier notin (db)",
        ),
        (
            known::DS,
            "DaemonSet",
            label_selector.clone(),
            "app=web,tier notin (db)",
        ),
        (
            known::RS,
            "ReplicaSet",
            label_selector.clone(),
            "app=web,tier notin (db)",
        ),
        (
            known::JOB,
            "Job",
            json!({"matchLabels": {"batch.kubernetes.io/job-name": "web"}}),
            "batch.kubernetes.io/job-name=web",
        ),
        (
            known::SVC,
            "Service",
            json!({"b": "2", "app": "web"}),
            "app=web,b=2",
        ),
    ];
    for (gvr, kind, sel, want) in cases {
        let src = Rc::new(Fake::default());
        src.list(gvr, table(&[("default", "web", None)]));
        let o = obj(json!({
            "apiVersion": "v1", "kind": kind,
            "metadata": {"name": "web", "namespace": "default"},
            "spec": {"selector": sel},
        }));
        src.object(gvr, "default/web", Got::Ready(o));
        let mut b = browser(&src, gvr, kind, true, "default");
        let v = pushed_with_ns(handled(b.handle_key(Key::Enter)), "default");
        assert_eq!(src.gets.borrow().as_slice(), [format!("{gvr}|default/web")]);
        assert_eq!(v.name(), "Pod", "{kind}");
        let q = src.last();
        assert_eq!(q.gvr, Gvr::new(known::POD), "{kind}");
        assert_eq!(q.ns, "default", "{kind}");
        assert_eq!(
            q.labels,
            Some(Selector::parse(want).expect("sélecteur")),
            "{kind}"
        );
        assert_eq!(q.fields, None, "{kind}");
        assert!(
            v.title().starts_with(" pods(default/web)"),
            "{kind} : {}",
            v.title()
        );
    }
}

/// `Factory.Get` en attente : Entrée est reprise au tick suivant.
#[test]
fn entree_reprise_quand_l_objet_arrive() {
    let src = Rc::new(Fake::default());
    src.list(known::STS, table(&[("default", "db", None)]));
    src.object(known::STS, "default/db", Got::Pending);
    let mut b = browser(&src, known::STS, "StatefulSet", true, "default");
    assert!(handled(b.handle_key(Key::Enter)).is_empty());
    assert!(b.tick(Instant::now()).is_empty(), "toujours en attente");
    let o = obj(json!({
        "apiVersion": "apps/v1", "kind": "StatefulSet",
        "metadata": {"name": "db", "namespace": "default"},
        "spec": {"selector": {"matchLabels": {"app": "db"}}},
    }));
    src.object(known::STS, "default/db", Got::Ready(o));
    let v = pushed_with_ns(b.tick(Instant::now()), "default");
    assert!(v.title().starts_with(" pods(default/db)"), "{}", v.title());
    assert!(b.tick(Instant::now()).is_empty(), "une seule fois");
}

#[test]
fn services_sans_pods_et_lecture_en_echec() {
    let src = Rc::new(Fake::default());
    src.list(
        known::SVC,
        table(&[("default", "ext", None), ("default", "bare", None)]),
    );
    src.object(
        known::SVC,
        "default/ext",
        Got::Ready(obj(json!({
            "apiVersion": "v1", "kind": "Service",
            "metadata": {"name": "ext", "namespace": "default"},
            "spec": {"type": "ExternalName", "externalName": "example.com"},
        }))),
    );
    src.object(
        known::SVC,
        "default/bare",
        Got::Ready(obj(json!({
            "apiVersion": "v1", "kind": "Service",
            "metadata": {"name": "bare", "namespace": "default"},
            "spec": {"type": "ClusterIP"},
        }))),
    );
    let mut b = browser(&src, known::SVC, "Service", true, "default");
    // Lignes triées par nom : `bare`, puis `ext`.
    assert_eq!(
        flashes(&handled(b.handle_key(Key::Enter))),
        [(
            FlashLevel::Warn,
            "No matching pods. Service default/bare does not provide any selectors".to_owned()
        )]
    );
    b.handle_key(Key::Down);
    assert_eq!(
        flashes(&handled(b.handle_key(Key::Enter))),
        [(
            FlashLevel::Warn,
            "No matching pods. Service default/ext is an external service.".to_owned()
        )]
    );

    src.list(known::DS, table(&[("default", "gone", None)]));
    let mut d = browser(&src, known::DS, "DaemonSet", true, "default");
    assert_eq!(
        flashes(&handled(d.handle_key(Key::Enter))),
        [(FlashLevel::Err, "\"default/gone\" not found".to_owned())]
    );
}

#[test]
fn noeud_vers_ses_pods() {
    let src = Rc::new(Fake::default());
    src.list(known::NODE, table(&[("", "node-1", None)]));
    let mut b = browser(&src, known::NODE, "Node", false, "");
    let v = pushed_with_ns(handled(b.handle_key(Key::Enter)), "");
    assert!(src.gets.borrow().is_empty(), "pas de lecture d'objet");
    let q = src.last();
    assert_eq!(q.gvr, Gvr::new(known::POD));
    assert_eq!(q.ns, "", "tous les namespaces");
    assert_eq!(q.labels, None);
    assert_eq!(q.fields.as_deref(), Some("spec.nodeName=node-1"));
    assert!(v.title().starts_with(" pods(node-1)"), "{}", v.title());
}

#[test]
fn cronjob_vers_ses_jobs() {
    let src = Rc::new(Fake::default());
    src.list(known::CJ, table(&[("default", "nightly", None)]));
    src.list(
        known::JOB,
        table(&[
            ("default", "nightly-1", Some("nightly")),
            ("default", "other-1", Some("other")),
            ("default", "manual", None),
        ]),
    );
    let mut b = browser(&src, known::CJ, "CronJob", true, "default");
    let v = pushed_with_ns(handled(b.handle_key(Key::Enter)), "default");
    assert_eq!(v.name(), "Job");
    let q = src.last();
    assert_eq!((q.gvr, q.ns.as_str()), (Gvr::new(known::JOB), "default"));
    let s = screen(v.as_ref());
    assert!(s.contains(" jobs(default/nightly)[1] "), "{s}");
    assert!(
        s.contains("nightly-1") && !s.contains("other-1") && !s.contains("manual"),
        "{s}"
    );
}

#[test]
fn crd_vers_ses_ressources_et_describe_ailleurs() {
    let src = Rc::new(Fake::default());
    src.list(known::CRD, table(&[("", "foos.example.com", None)]));
    let mut b = browser(&src, known::CRD, "CustomResourceDefinition", false, "");
    let fx = handled(b.handle_key(Key::Enter));
    assert!(
        matches!(&fx[..], [Effect::Cmd(Cmd::Push(l))] if l == "foos.example.com"),
        "{fx:?}"
    );

    // Une ressource sans vue dédiée : describe (`describeResource`).
    src.list(known::SA, table(&[("default", "builder", None)]));
    let mut b = browser(&src, known::SA, "ServiceAccount", true, "default");
    let fx = handled(b.handle_key(Key::Enter));
    assert!(
        matches!(&fx[..], [Effect::Cmd(Cmd::Details(r))] if r.path == "default/builder"),
        "{fx:?}"
    );
}

/// `l` / `p` sur sts, ds, job et svc (`LogsExtender`, `sts.go:29`, `ds.go:28`, `job.go:29`,
/// `svc.go:40`) : les logs des pods du sélecteur, l'objet lu à la source (rendu en Table).
#[test]
fn logs_des_workloads_et_des_services() {
    let template = json!({"spec": {"containers": [{"name": "app", "image": "a"}]}});
    let cases = [
        (
            known::STS,
            "StatefulSet",
            json!({"matchLabels": {"app": "web"}}),
            true,
        ),
        (
            known::DS,
            "DaemonSet",
            json!({"matchLabels": {"app": "web"}}),
            true,
        ),
        (
            known::JOB,
            "Job",
            json!({"matchLabels": {"app": "web"}}),
            true,
        ),
        (known::SVC, "Service", json!({"app": "web"}), false),
    ];
    for (gvr, kind, sel, single) in cases {
        let src = Rc::new(Fake::default());
        src.list(gvr, table(&[("default", "web", None)]));
        src.object(
            gvr,
            "default/web",
            Got::Ready(obj(json!({
                "apiVersion": "v1", "kind": kind,
                "metadata": {"name": "web", "namespace": "default"},
                "spec": {"selector": sel, "template": template},
            }))),
        );
        let mut b = browser(&src, gvr, kind, true, "default");
        let hints = b.hints();
        assert!(
            hints.iter().any(|h| h.description == "Logs Previous"),
            "{kind}"
        );
        let fx = handled(b.handle_key(Key::Char('p')));
        let [Effect::Cmd(Cmd::Logs(req))] = fx.as_slice() else {
            panic!("{kind} : {fx:?}")
        };
        assert_eq!(
            req.target,
            LogTarget::Pods {
                selector: "app=web".to_owned()
            },
            "{kind}"
        );
        assert_eq!(req.opts.path, "default/web");
        assert!(req.opts.previous, "{kind}");
        assert_eq!(req.opts.single_container, single, "{kind}");
        assert_eq!(
            req.opts.all_containers, !single,
            "{kind} : un seul conteneur, sauf svc (`buildLogOpts`)"
        );
    }

    // Sans sélecteur : les messages de `TailLogs` de chaque ressource.
    let cases = [
        (
            known::STS,
            "no valid selector found on statefulset: default/bare",
        ),
        (
            known::DS,
            "no valid selector found on daemonset \"default/bare\"",
        ),
        (known::JOB, "no valid selector found for job: default/bare"),
        (
            known::SVC,
            "no valid selector found on Service default/bare",
        ),
    ];
    for (gvr, want) in cases {
        let src = Rc::new(Fake::default());
        src.list(gvr, table(&[("default", "bare", None)]));
        src.object(
            gvr,
            "default/bare",
            Got::Ready(obj(json!({
                "apiVersion": "v1", "kind": "X",
                "metadata": {"name": "bare", "namespace": "default"},
                "spec": {},
            }))),
        );
        let mut b = browser(&src, gvr, "X", true, "default");
        assert_eq!(
            flashes(&handled(b.handle_key(Key::Char('l')))),
            [(FlashLevel::Err, want.to_owned())]
        );
    }

    // Objet en attente : `l` est repris au tick.
    let src = Rc::new(Fake::default());
    src.list(known::DS, table(&[("default", "web", None)]));
    src.object(known::DS, "default/web", Got::Pending);
    let mut b = browser(&src, known::DS, "DaemonSet", true, "default");
    assert!(handled(b.handle_key(Key::Char('l'))).is_empty());
    src.object(
        known::DS,
        "default/web",
        Got::Ready(obj(json!({
            "apiVersion": "apps/v1", "kind": "DaemonSet",
            "metadata": {"name": "web", "namespace": "default"},
            "spec": {"selector": {"matchLabels": {"app": "web"}}},
        }))),
    );
    let fx = b.tick(Instant::now());
    assert!(
        matches!(fx.as_slice(), [Effect::Cmd(Cmd::Logs(r))] if !r.opts.previous),
        "{fx:?}"
    );
}
