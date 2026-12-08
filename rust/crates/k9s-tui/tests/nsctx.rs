//! Namespaces et contextes dans le navigateur, sur `TestBackend` et une source factice :
//! touches `0`-`9` des favoris, vue des namespaces (`Entrée`, `u`, marques) et vue des
//! contextes. Aucun cluster, aucune config lue sur disque.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k9s_kube::{ColumnDefinition, Gvr, Table, TableRow, known};
use k9s_render::Row;
use k9s_tui::views::{
    Browser, BrowserEnv, CONTEXTS_NAME, DataSource, Fetch, Fetched, NsState, Payload, Query, Spec,
};
use k9s_tui::{Cmd, Effect, FlashLevel, Key, KeyOutcome, Theme, View};
use kube::core::DynamicObject;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use serde_json::json;

const W: u16 = 120;
const H: u16 = 12;

#[derive(Default)]
struct Fake {
    answers: RefCell<HashMap<String, Fetch>>,
    queries: RefCell<Vec<Query>>,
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

fn env(src: &Rc<Fake>, ns: NsState) -> Rc<BrowserEnv> {
    let source: Rc<dyn DataSource> = src.clone();
    Rc::new(BrowserEnv {
        source,
        refresh: Duration::from_secs(2),
        gpu_vendors: Vec::new(),
        clock: Rc::new(|| "2026-12-08T00:00:00Z".parse().expect("date")),
        namespaces: RefCell::new(ns),
        read_only: std::cell::Cell::new(false),
    })
}

fn ns_state(active: &str, favorites: &[&str], can_list_all: bool) -> NsState {
    NsState {
        active: active.to_owned(),
        favorites: favorites.iter().map(|s| (*s).to_owned()).collect(),
        can_list_all,
    }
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

fn effects(o: KeyOutcome) -> Vec<Effect> {
    match o {
        KeyOutcome::Handled(fx) => fx,
        KeyOutcome::Ignored => panic!("touche ignorée"),
    }
}

fn cmds(fx: &[Effect]) -> Vec<Cmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Cmd(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

fn hint(b: &Browser, key: &str) -> Option<String> {
    b.hints()
        .into_iter()
        .find(|h| h.mnemonic == key)
        .map(|h| h.description)
}

fn pod(name: &str) -> Arc<DynamicObject> {
    let v = json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": name, "namespace": "default", "creationTimestamp": "2026-12-07T00:00:00Z"},
        "spec": {"containers": [{"name": "c", "image": "busybox"}]},
        "status": {"phase": "Running"},
    });
    Arc::new(serde_json::from_value(v).expect("pod"))
}

#[test]
fn touches_des_favoris() {
    let src = Rc::new(Fake::default());
    src.answers.borrow_mut().insert(
        known::POD.to_owned(),
        Fetch::Ready(Fetched {
            payload: Payload::Objects(vec![pod("a")]),
            synced: true,
            error: None,
        }),
    );
    let env = env(
        &src,
        ns_state("default", &["default", "all", "kube-system"], true),
    );
    let mut b = Browser::new(
        Spec::new(Gvr::new(known::POD), "Pod", true, "default"),
        Rc::clone(&env),
    );
    b.start();
    assert_eq!(
        hint(&b, "0").as_deref(),
        Some("all"),
        "0 : tous les namespaces"
    );
    assert_eq!(hint(&b, "1").as_deref(), Some("default"));
    assert_eq!(hint(&b, "2").as_deref(), Some("kube-system"), "`all` sauté");
    assert_eq!(hint(&b, "3"), None);

    let t0 = Instant::now();
    b.tick(t0);
    let fx = effects(b.handle_key(Key::Char('2')));
    assert!(
        matches!(&fx[0], Effect::Flash(FlashLevel::Info, m)
            if m == "Viewing v1/pods in namespace `kube-system`..."),
        "{fx:?}"
    );
    assert_eq!(cmds(&fx), [Cmd::UseNamespace("kube-system".to_owned())]);
    b.tick(t0 + Duration::from_millis(250));
    assert_eq!(
        src.queries.borrow().last().map(|q| q.ns.clone()).as_deref(),
        Some("kube-system"),
        "la vue relit dans le nouveau namespace"
    );
    assert!(b.title().contains("pods(kube-system)"), "{}", b.title());

    // `0` : tous les namespaces.
    let fx = effects(b.handle_key(Key::Char('0')));
    assert_eq!(cmds(&fx), [Cmd::UseNamespace("all".to_owned())]);
    b.tick(t0 + Duration::from_millis(500));
    assert_eq!(
        src.queries.borrow().last().map(|q| q.ns.clone()).as_deref(),
        Some("")
    );

    // Le contrôleur change les favoris : les touches suivent au tick suivant.
    *env.namespaces.borrow_mut() = ns_state("kube-system", &["kube-system", "default"], false);
    b.tick(t0 + Duration::from_millis(750));
    assert_eq!(
        hint(&b, "0").as_deref(),
        Some("kube-system"),
        "sans droit sur all"
    );
    assert_eq!(hint(&b, "1").as_deref(), Some("default"));
    assert_eq!(hint(&b, "2"), None);
}

#[test]
fn pas_de_favoris_hors_ressource_namespacee() {
    let src = Rc::new(Fake::default());
    let env = env(&src, ns_state("default", &["default"], true));
    let mut b = Browser::new(
        Spec::new(Gvr::new(known::NODE), "Node", false, ""),
        Rc::clone(&env),
    );
    b.start();
    assert_eq!(hint(&b, "0"), None);
    assert!(matches!(b.handle_key(Key::Char('1')), KeyOutcome::Ignored));
}

fn ns_table(names: &[&str]) -> Fetch {
    let col = |n: &str, f: &str| ColumnDefinition {
        name: n.to_owned(),
        type_: "string".to_owned(),
        format: f.to_owned(),
        ..ColumnDefinition::default()
    };
    let table = Table {
        columns: vec![col("Name", "name"), col("Status", ""), col("Age", "")],
        rows: names
            .iter()
            .map(|n| TableRow {
                cells: vec![json!(n), json!("Active"), json!("3d")],
                object: None,
            })
            .collect(),
        ..Table::default()
    };
    Fetch::Ready(Fetched {
        payload: Payload::Table(table),
        synced: true,
        error: None,
    })
}

#[test]
fn vue_des_namespaces() {
    let src = Rc::new(Fake::default());
    src.answers
        .borrow_mut()
        .insert(known::NS.to_owned(), ns_table(&["default", "kube-system"]));
    let env = env(&src, ns_state("default", &["default", "team"], true));
    let mut b = Browser::new(
        Spec::new(Gvr::new(known::NS), "Namespace", false, ""),
        Rc::clone(&env),
    );
    b.start();
    let t0 = Instant::now();
    b.tick(t0);
    let s = screen(&draw(&b));
    assert!(s.contains("default+(*)"), "favori et actif marqués\n{s}");
    assert!(s.contains("kube-system "), "{s}");
    assert!(!s.contains("kube-system+"), "{s}");
    assert!(s.contains("all "), "ligne `all` ajoutée\n{s}");
    assert!(s.contains(" namespaces(all)[3] "), "{s}");
    assert_eq!(hint(&b, "u").as_deref(), Some("Use"));
    assert_eq!(
        hint(&b, "0"),
        None,
        "pas de favoris sur une ressource sans namespace"
    );

    // Lignes triées par nom : all, default, kube-system.
    let fx = effects(b.handle_key(Key::Enter));
    assert_eq!(cmds(&fx), [Cmd::Push("v1/pods all".to_owned())]);
    b.handle_key(Key::Down);
    assert!(
        cmds(&effects(b.handle_key(Key::Char('u')))).is_empty(),
        "`u` sur le namespace déjà actif : rien"
    );
    b.handle_key(Key::Down);
    assert_eq!(
        cmds(&effects(b.handle_key(Key::Char('u')))),
        [Cmd::UseNamespace("kube-system".to_owned())]
    );
    assert_eq!(
        cmds(&effects(b.handle_key(Key::Enter))),
        [Cmd::Push("v1/pods kube-system".to_owned())]
    );

    // Le contrôleur a changé le namespace actif : les marques suivent au tick suivant.
    *env.namespaces.borrow_mut() = ns_state("kube-system", &["kube-system", "default"], true);
    b.tick(t0 + Duration::from_millis(250));
    let s = screen(&draw(&b));
    assert!(s.contains("kube-system+(*)"), "{s}");
    assert!(s.contains("default+ "), "{s}");
}

#[test]
fn vue_des_contextes() {
    let src = Rc::new(Fake::default());
    let env = env(&src, NsState::default());
    let row = |n: &str, cur: bool| {
        let name = if cur { format!("{n}(*)") } else { n.to_owned() };
        Row::new(
            n,
            vec![
                name,
                format!("{n}-cluster"),
                format!("{n}-user"),
                "ns".to_owned(),
            ],
        )
    };
    let mut b = Browser::contexts(vec![row("prod", false), row("dev", true)], env);
    assert!(b.tick(Instant::now()).is_empty());
    assert!(
        src.queries.borrow().is_empty(),
        "lignes fixes : source non lue"
    );
    assert_eq!(b.name(), CONTEXTS_NAME);
    let buf = draw(&b);
    let s = screen(&buf);
    assert!(s.contains(" contexts(all)[2] "), "{s}");
    for col in ["NAME", "CLUSTER", "AUTHINFO", "NAMESPACE"] {
        assert!(s.contains(col), "{col}\n{s}");
    }
    // Le contexte courant est en évidence (`HighlightColor`), pas l'autre.
    let y_dev = (0..H)
        .find(|&y| line(&buf, y).contains("dev(*)"))
        .expect("dev");
    let y_prod = (0..H)
        .find(|&y| line(&buf, y).contains("prod "))
        .expect("prod");
    let x = u16::try_from(line(&buf, y_prod).find("prod").expect("x")).expect("x");
    assert_ne!(buf[(x, y_dev)].fg, buf[(x, y_prod)].fg, "{s}");
    assert!(matches!(b.handle_key(Key::Char('A')), KeyOutcome::Ignored));
    // Tri par nom : dev d'abord.
    assert_eq!(
        cmds(&effects(b.handle_key(Key::Enter))),
        [Cmd::UseContext("dev".to_owned())]
    );
    b.set_filter("prod");
    assert_eq!(
        cmds(&effects(b.handle_key(Key::Enter))),
        [Cmd::UseContext("prod".to_owned())]
    );
}
