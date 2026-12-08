//! Le navigateur sur `TestBackend`, branché sur une source factice : aucun cluster, aucune
//! config lue sur disque.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k9s_cmd::labels::Selector;
use k9s_kube::{ColumnDefinition, Gvr, Table, TableRow, known};
use k9s_render::{Header, HeaderColumn, Row};
use k9s_tui::theme::named;
use k9s_tui::views::{
    Browser, BrowserEnv, DataSource, Fetch, Fetched, Payload, Query, Spec, label_selector_string,
};
use k9s_tui::{
    AppState, Cmd, Effect, FlashLevel, Key, KeyOutcome, Msg, RowStyle, Theme, View, update,
};
use kube::core::DynamicObject;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use serde_json::json;

const W: u16 = 150;
const H: u16 = 12;
const REFRESH: Duration = Duration::from_secs(2);

/// Source factice : une réponse par ressource, et le journal des requêtes reçues.
#[derive(Default)]
struct Fake {
    answers: RefCell<HashMap<String, Fetch>>,
    queries: RefCell<Vec<Query>>,
}

impl Fake {
    fn set(&self, gvr: &str, f: Fetch) {
        self.answers.borrow_mut().insert(gvr.to_owned(), f);
    }

    fn last(&self) -> Query {
        self.queries.borrow().last().cloned().expect("une requête")
    }
}

impl DataSource for Fake {
    fn fetch(&self, q: &Query) -> Fetch {
        self.queries.borrow_mut().push(q.clone());
        self.answers
            .borrow()
            .get(&q.gvr.to_string())
            .cloned()
            .unwrap_or(Fetch::Pending)
    }
}

fn env(src: &Rc<Fake>) -> Rc<BrowserEnv> {
    let source: Rc<dyn DataSource> = src.clone();
    Rc::new(BrowserEnv {
        source,
        refresh: REFRESH,
        gpu_vendors: Vec::new(),
        clock: Rc::new(|| "2026-12-08T00:00:00Z".parse().expect("date")),
        namespaces: RefCell::default(),
        read_only: std::cell::Cell::new(false),
    })
}

fn pod(name: &str, app: &str, restarts: i32) -> Arc<DynamicObject> {
    let v = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {
            "name": name,
            "namespace": "default",
            "creationTimestamp": "2026-12-07T00:00:00Z",
            "labels": {"app": app},
        },
        "spec": {"containers": [{"name": "c", "image": "busybox"}]},
        "status": {
            "phase": "Running",
            "conditions": [{"type": "Ready", "status": "True"}],
            "containerStatuses": [{
                "name": "c", "image": "busybox", "imageID": "", "ready": true,
                "restartCount": restarts, "started": true, "state": {"running": {}},
            }],
        },
    });
    Arc::new(serde_json::from_value(v).expect("pod"))
}

fn deployment(name: &str) -> Arc<DynamicObject> {
    let v = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {
            "name": name,
            "namespace": "default",
            "creationTimestamp": "2026-12-07T00:00:00Z",
        },
        "spec": {
            "replicas": 1,
            "selector": {
                "matchLabels": {"app": name},
                "matchExpressions": [{"key": "tier", "operator": "In", "values": ["web"]}],
            },
            "template": {"spec": {"containers": [{"name": "c", "image": "nginx"}]}},
        },
        "status": {"replicas": 1, "readyReplicas": 1, "availableReplicas": 1, "updatedReplicas": 1},
    });
    Arc::new(serde_json::from_value(v).expect("deployment"))
}

fn ready(objects: Vec<Arc<DynamicObject>>) -> Fetch {
    Fetch::Ready(Fetched {
        payload: Payload::Objects(objects),
        synced: true,
        error: None,
    })
}

fn pods_browser(src: &Rc<Fake>, filter: &str) -> Browser {
    let mut spec = Spec::new(Gvr::new(known::POD), "Pod", true, "default");
    filter.clone_into(&mut spec.filter);
    let mut b = Browser::new(spec, env(src));
    b.start();
    b
}

fn ids(b: &Browser) -> Vec<String> {
    b.table().shown().rows().map(|r| r.row.id.clone()).collect()
}

fn draw(v: &dyn View) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(W, H)).expect("terminal");
    let theme = Theme::stock();
    t.draw(|f| v.render(f.area(), f.buffer_mut(), &theme))
        .expect("draw");
    t.backend().buffer().clone()
}

fn line(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
}

fn screen(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| line(buf, y))
        .collect::<Vec<_>>()
        .join("\n")
}

/// La position de `needle` sur l'écran.
fn find(buf: &Buffer, needle: &str) -> Option<(u16, u16)> {
    (0..buf.area.height).find_map(|y| {
        let l = line(buf, y);
        let i = l.find(needle)?;
        let x = l[..i].chars().count();
        Some((u16::try_from(x).ok()?, y))
    })
}

fn flashes(fx: &[Effect]) -> Vec<(FlashLevel, String)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Flash(l, m) => Some((*l, m.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn lignes_titre_et_flash_initial() {
    let src = Rc::new(Fake::default());
    src.set(
        known::POD,
        ready(vec![
            pod("web-b", "web", 0),
            pod("web-a", "web", 0),
            pod("api", "api", 0),
        ]),
    );
    let mut b = pods_browser(&src, "");
    let fx = b.tick(Instant::now());
    assert_eq!(
        flashes(&fx),
        [(
            FlashLevel::Info,
            "Viewing v1/pods in namespace default".to_owned()
        )]
    );
    assert_eq!(src.last().ns, "default");
    assert_eq!(src.last().labels, None);
    assert_eq!(ids(&b), ["default/api", "default/web-a", "default/web-b"]);

    let buf = draw(&b);
    let s = screen(&buf);
    assert!(s.contains(" pods(default)[3] "), "{s}");
    assert!(s.contains("NAME↑"), "colonne de tri marquée : {s}");
    assert!(s.contains("Running"), "{s}");
    assert!(
        !s.contains("NAMESPACE"),
        "un seul namespace : pas de colonne NAMESPACE\n{s}"
    );
    // Le curseur est sur la première ligne : fond de la couleur de ligne, en gras.
    let (x, y) = find(&buf, "api").expect("ligne api");
    assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    let (x, y) = find(&buf, "web-a").expect("ligne web-a");
    assert!(!buf[(x, y)].modifier.contains(Modifier::BOLD));
}

#[test]
fn rafraichissement_au_rythme_de_la_config() {
    let src = Rc::new(Fake::default());
    src.set(known::POD, ready(vec![pod("a", "a", 0)]));
    let mut b = pods_browser(&src, "");
    let t0 = Instant::now();
    b.tick(t0);
    b.tick(t0 + Duration::from_millis(500));
    assert_eq!(
        src.queries.borrow().len(),
        1,
        "pas avant la fin de la période"
    );
    b.tick(t0 + REFRESH);
    assert_eq!(src.queries.borrow().len(), 2);
    // Ctrl-R relit au tick suivant.
    let KeyOutcome::Handled(fx) = b.handle_key(Key::Ctrl('r')) else {
        panic!("Ctrl-R traité")
    };
    assert_eq!(
        flashes(&fx),
        [(FlashLevel::Info, "Refreshing...".to_owned())]
    );
    b.tick(t0 + REFRESH + Duration::from_millis(250));
    assert_eq!(src.queries.borrow().len(), 3);
}

#[test]
fn tri_par_touches() {
    let src = Rc::new(Fake::default());
    src.set(
        known::POD,
        ready(vec![pod("b", "x", 0), pod("a", "x", 0), pod("c", "x", 0)]),
    );
    let mut b = pods_browser(&src, "");
    b.tick(Instant::now());
    assert_eq!(ids(&b), ["default/a", "default/b", "default/c"]);
    b.handle_key(Key::Char('N'));
    assert_eq!(
        ids(&b),
        ["default/c", "default/b", "default/a"],
        "Shift-N inverse le sens"
    );
    assert!(screen(&draw(&b)).contains("NAME↓"));
    // Shift-P n'existe qu'en vue « tous les namespaces ».
    assert!(matches!(b.handle_key(Key::Char('P')), KeyOutcome::Ignored));
    // Shift-Droite déplace la colonne choisie, Shift-O trie dessus.
    let before = b.table().selected_column();
    b.handle_key(Key::ShiftRight);
    assert_eq!(b.table().selected_column(), before + 1);
    b.handle_key(Key::Char('O'));
    assert_ne!(b.table().sort_col().name, "NAME");
}

#[test]
fn filtres_regex_inverse_fuzzy_et_labels() {
    let src = Rc::new(Fake::default());
    src.set(
        known::POD,
        ready(vec![
            pod("web-1", "web", 0),
            pod("api-1", "api", 0),
            pod("web-2", "web", 0),
        ]),
    );
    let mut b = pods_browser(&src, "");
    let t0 = Instant::now();
    b.tick(t0);
    b.set_filter("WEB");
    assert_eq!(
        ids(&b),
        ["default/web-1", "default/web-2"],
        "regex insensible à la casse"
    );
    b.set_filter("!web");
    assert_eq!(ids(&b), ["default/api-1"]);
    b.set_filter("-f ap1");
    assert_eq!(ids(&b), ["default/api-1"]);
    assert!(screen(&draw(&b)).contains(" pods(default)[1] </-f ap1> "));

    // Un sélecteur de labels part dans la requête, au tick suivant.
    b.set_filter("-l app=web");
    b.tick(t0 + Duration::from_millis(250));
    assert_eq!(
        src.last().labels,
        Some(Selector::parse("app=web").expect("sélecteur"))
    );
    assert!(screen(&draw(&b)).contains("</app=web>"));

    // Échap efface d'abord le filtre (et le sélecteur), puis dépile.
    let KeyOutcome::Handled(fx) = b.handle_key(Key::Esc) else {
        panic!("Échap traité")
    };
    assert!(fx.is_empty());
    assert_eq!(b.table().filter(), "");
    b.tick(t0 + Duration::from_millis(500));
    assert_eq!(src.last().labels, None);
    let KeyOutcome::Handled(fx) = b.handle_key(Key::Esc) else {
        panic!("Échap traité")
    };
    assert!(matches!(fx.as_slice(), [Effect::Pop]));
}

#[test]
fn filtre_en_argument_de_commande() {
    let src = Rc::new(Fake::default());
    src.set(
        known::POD,
        ready(vec![pod("web-1", "web", 0), pod("api-1", "api", 0)]),
    );
    let mut b = pods_browser(&src, "api");
    b.tick(Instant::now());
    assert_eq!(ids(&b), ["default/api-1"]);
}

#[test]
fn curseur_garde_sa_ligne_au_rafraichissement() {
    let src = Rc::new(Fake::default());
    src.set(
        known::POD,
        ready(vec![pod("a", "x", 0), pod("b", "x", 0), pod("c", "x", 0)]),
    );
    let mut b = pods_browser(&src, "");
    let t0 = Instant::now();
    b.tick(t0);
    b.handle_key(Key::Char('j'));
    assert_eq!(b.table().selected_item(), Some("default/b"));
    src.set(
        known::POD,
        ready(vec![
            pod("a", "x", 0),
            pod("a0", "x", 0),
            pod("b", "x", 0),
            pod("c", "x", 0),
        ]),
    );
    b.tick(t0 + REFRESH);
    assert_eq!(b.table().selected_item(), Some("default/b"));
    assert_eq!(b.table().cursor(), 2);
    // La ligne disparue : le curseur reste à sa place.
    src.set(known::POD, ready(vec![pod("a", "x", 0), pod("c", "x", 0)]));
    b.tick(t0 + REFRESH * 2);
    assert_eq!(b.table().selected_item(), Some("default/c"));
}

#[test]
fn deltas_et_couleurs_de_ligne() {
    let src = Rc::new(Fake::default());
    src.set(known::POD, ready(vec![pod("a", "x", 0), pod("b", "x", 0)]));
    let mut b = pods_browser(&src, "");
    let t0 = Instant::now();
    b.tick(t0);
    src.set(known::POD, ready(vec![pod("a", "x", 0), pod("b", "x", 3)]));
    b.tick(t0 + REFRESH);
    let buf = draw(&b);
    let (x, y) = find(&buf, "3↑").expect("delta de RESTARTS");
    let arrow = &buf[(x + 1, y)];
    assert_eq!(arrow.fg, named("red"));
    assert!(arrow.modifier.contains(Modifier::BOLD));
    // Pod Running : couleur standard, quelle que soit la mise à jour (colorer des pods).
    let theme = Theme::stock();
    let (x, y) = find(&buf, " b ").expect("ligne b");
    assert_eq!(buf[(x + 1, y)].fg, theme.row_color(RowStyle::Std));
}

#[test]
fn table_serveur_pour_les_autres_ressources() {
    let src = Rc::new(Fake::default());
    let col = |n: &str, t: &str, f: &str| ColumnDefinition {
        name: n.to_owned(),
        type_: t.to_owned(),
        format: f.to_owned(),
        ..ColumnDefinition::default()
    };
    let table = Table {
        columns: vec![col("Name", "string", "name"), col("Data", "integer", "")],
        rows: vec![TableRow {
            cells: vec![json!("cm-1"), json!(2)],
            object: None,
        }],
        ..Table::default()
    };
    src.set(
        known::CM,
        Fetch::Ready(Fetched {
            payload: Payload::Table(table),
            synced: true,
            error: None,
        }),
    );
    let mut b = Browser::new(
        Spec::new(Gvr::new(known::CM), "ConfigMap", true, "all"),
        env(&src),
    );
    b.start();
    b.tick(Instant::now());
    assert_eq!(
        src.last().ns,
        "",
        "tous les namespaces : requête sans namespace"
    );
    let s = screen(&draw(&b));
    assert!(s.contains(" configmaps(all)[1] "), "{s}");
    assert!(s.contains("cm-1"), "{s}");
    assert!(s.contains("DATA"), "{s}");
    // En vue « tous les namespaces », Shift-P existe.
    assert!(matches!(
        b.handle_key(Key::Char('P')),
        KeyOutcome::Handled(_)
    ));
    // Entrée ailleurs que sur un deployment : describe (`describeResource`).
    let KeyOutcome::Handled(fx) = b.handle_key(Key::Enter) else {
        panic!("Entrée traitée")
    };
    assert!(
        matches!(&fx[..], [Effect::Cmd(Cmd::Details(r))] if r.kind_name == "ConfigMap"),
        "{fx:?}"
    );
}

#[test]
fn entree_sur_un_deployment_montre_ses_pods() {
    let src = Rc::new(Fake::default());
    src.set(known::DP, ready(vec![deployment("nginx")]));
    src.set(known::POD, ready(vec![pod("nginx-1", "nginx", 0)]));
    let mut dp = Browser::new(
        Spec::new(Gvr::new(known::DP), "Deployment", true, "default"),
        env(&src),
    );
    dp.start();
    dp.tick(Instant::now());
    assert!(screen(&draw(&dp)).contains(" deployments(default)[1] "));

    let KeyOutcome::Handled(mut fx) = dp.handle_key(Key::Enter) else {
        panic!("Entrée traitée")
    };
    assert_eq!(fx.len(), 2);
    let Some(Effect::Push(mut pods)) = fx.pop() else {
        panic!("une vue empilée")
    };
    // `showPods` : le namespace du deployment devient l'actif.
    assert!(matches!(&fx[..], [Effect::Cmd(Cmd::UseNamespace(ns))] if ns == "default"));
    assert_eq!(pods.name(), "Pod");
    pods.start();
    pods.tick(Instant::now());
    let q = src.last();
    assert_eq!(q.gvr, Gvr::new(known::POD));
    assert_eq!(q.ns, "default");
    let want = Selector::parse("app=nginx,tier in (web)").expect("sélecteur");
    assert_eq!(q.labels, Some(want));
    let title = pods.title();
    assert!(title.starts_with(" pods(default/nginx)[1] <"), "{title}");
    assert!(title.contains("app=nginx"), "{title}");
}

#[test]
fn texte_des_selecteurs_de_deployment() {
    let sel = serde_json::from_value(json!({
        "matchLabels": {"b": "2", "a": "1"},
        "matchExpressions": [
            {"key": "t", "operator": "NotIn", "values": ["x", "y"]},
            {"key": "e", "operator": "Exists"},
            {"key": "d", "operator": "DoesNotExist"},
        ],
    }))
    .expect("sélecteur");
    assert_eq!(label_selector_string(&sel), "a=1,b=2,t notin (x,y),e,!d");
    assert_eq!(label_selector_string(&Default::default()), "");
}

#[test]
fn erreurs_et_synchronisation() {
    let src = Rc::new(Fake::default());
    let mut b = pods_browser(&src, "");
    let t0 = Instant::now();
    assert!(b.tick(t0).is_empty(), "rien encore : on attend");
    assert!(b.tick(t0 + Duration::from_millis(250)).is_empty());
    assert_eq!(
        src.queries.borrow().len(),
        2,
        "en attente : redemandé à chaque tick"
    );

    src.set(known::POD, Fetch::Failed("boom".to_owned()));
    let fx = b.tick(t0 + Duration::from_millis(500));
    assert_eq!(flashes(&fx), [(FlashLevel::Err, "boom".to_owned())]);

    let empty = |synced, error: Option<&str>| {
        Fetch::Ready(Fetched {
            payload: Payload::Objects(Vec::new()),
            synced,
            error: error.map(str::to_owned),
        })
    };
    src.set(known::POD, empty(false, Some("forbidden")));
    let fx = b.tick(t0 + REFRESH * 2);
    assert_eq!(
        flashes(&fx),
        [(
            FlashLevel::Warn,
            "Unable to sync v1/pods: forbidden".to_owned()
        )]
    );
    src.set(known::POD, empty(false, None));
    let fx = b.tick(t0 + REFRESH * 3);
    assert_eq!(
        flashes(&fx),
        [(
            FlashLevel::Info,
            "Synchronizing v1/pods in \"default\" namespace...".to_owned()
        )]
    );
    src.set(known::POD, empty(true, None));
    let fx = b.tick(t0 + REFRESH * 4);
    assert_eq!(
        flashes(&fx),
        [(
            FlashLevel::Warn,
            "No resources found for v1/pods in \"default\" namespace".to_owned()
        )]
    );
    src.set(
        known::POD,
        Fetch::Ready(Fetched {
            payload: Payload::Objects(vec![pod("a", "x", 0)]),
            synced: true,
            error: Some("connection reset".to_owned()),
        }),
    );
    let fx = b.tick(t0 + REFRESH * 5);
    assert_eq!(
        flashes(&fx)[0],
        (
            FlashLevel::Err,
            "Watcher failed for v1/pods -- connection reset".to_owned()
        )
    );
    assert_eq!(
        b.table().row_count(),
        1,
        "les objets d'avant l'erreur restent affichés"
    );
}

#[test]
fn vue_des_alias() {
    let src = Rc::new(Fake::default());
    let header = Header(
        ["RESOURCE", "GROUP", "VERSION", "COMMAND"]
            .into_iter()
            .map(HeaderColumn::new)
            .collect(),
    );
    let rows = vec![
        Row::new(
            "v1/pods",
            ["pods", "", "v1", "po,pod,pods"].map(String::from).to_vec(),
        ),
        Row::new(
            "apps/v1/deployments",
            ["deployments", "apps", "v1", "deploy,dp"]
                .map(String::from)
                .to_vec(),
        ),
    ];
    let mut b = Browser::aliases(header, rows, "", env(&src));
    assert!(b.tick(Instant::now()).is_empty());
    assert!(
        src.queries.borrow().is_empty(),
        "lignes fixes : la source n'est pas lue"
    );
    assert_eq!(b.name(), k9s_tui::ALIASES_NAME);
    let s = screen(&draw(&b));
    assert!(s.contains(" aliases(all)[2] "), "{s}");
    let KeyOutcome::Handled(fx) = b.handle_key(Key::Enter) else {
        panic!("Entrée traitée")
    };
    assert!(
        matches!(fx.as_slice(), [Effect::Cmd(Cmd::Command(c))] if c == "apps/v1/deployments"),
        "{fx:?}"
    );
    b.set_filter("pod");
    assert_eq!(ids(&b), ["v1/pods"]);
}

#[test]
fn filtre_par_l_application() {
    // `/` sur un navigateur ouvre le filtre ; chaque frappe filtre, Entrée garde le filtre.
    let src = Rc::new(Fake::default());
    src.set(
        known::POD,
        ready(vec![pod("web-1", "web", 0), pod("api-1", "api", 0)]),
    );
    let mut b = pods_browser(&src, "");
    b.tick(Instant::now());
    let mut st = AppState::default();
    st.push_view(Box::new(b));
    for k in [
        Key::Char('/'),
        Key::Char('a'),
        Key::Char('p'),
        Key::Char('i'),
        Key::Enter,
    ] {
        update(&mut st, Msg::Key(k));
    }
    let top = st.stack.top().expect("vue");
    assert!(top.title().contains("[1] </api>"), "{}", top.title());
    // `?` empile l'aide avec les raccourcis du navigateur.
    update(&mut st, Msg::Key(Key::Char('?')));
    assert_eq!(st.stack.top().map(View::name), Some(k9s_tui::HELP_NAME));
}

#[test]
fn logs_d_un_pod_et_d_un_deployment() {
    use k9s_tui::views::logs::LogTarget;

    let src = Rc::new(Fake::default());
    src.set(known::POD, ready(vec![pod("api", "api", 0)]));
    let mut b = pods_browser(&src, "");
    b.tick(Instant::now());
    let KeyOutcome::Handled(fx) = b.handle_key(Key::Char('p')) else {
        panic!("p ignoré")
    };
    let [Effect::Cmd(Cmd::Logs(r))] = &fx[..] else {
        panic!("{fx:?}")
    };
    assert_eq!(r.opts.path, "default/api");
    assert!(r.opts.previous && r.opts.single_container);
    assert_eq!(r.opts.container, "c");

    src.set(known::DP, ready(vec![deployment("web")]));
    let spec = Spec::new(Gvr::new(known::DP), "Deployment", true, "default");
    let mut d = Browser::new(spec, env(&src));
    d.start();
    d.tick(Instant::now());
    let KeyOutcome::Handled(fx) = d.handle_key(Key::Char('l')) else {
        panic!("l ignoré")
    };
    let [Effect::Cmd(Cmd::Logs(r))] = &fx[..] else {
        panic!("{fx:?}")
    };
    assert_eq!(
        r.target,
        LogTarget::Pods {
            selector: "app=web".into()
        }
    );

    let spec = Spec::new(Gvr::new("v1/nodes"), "Node", false, "");
    let n = Browser::new(spec, env(&src));
    assert!(!n.hints().iter().any(|h| h.description == "Logs"));
}
