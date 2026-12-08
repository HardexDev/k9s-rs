//! Le navigateur sur les renderers natifs du cœur (ticket 31) et le Ctrl-Z des événements, avec une
//! source factice : aucun cluster, aucune config lue sur disque.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k9s_kube::{ColumnDefinition, Gvr, RowObject, Table, TableRow, known};
use k9s_tui::theme::named;
use k9s_tui::views::{Browser, BrowserEnv, DataSource, Fetch, Fetched, Payload, Query, Spec};
use k9s_tui::{Key, KeyOutcome, Theme, View};
use kube::core::DynamicObject;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use serde_json::{Value, json};

/// Source factice : une réponse par ressource.
#[derive(Default)]
struct Fake {
    answers: RefCell<HashMap<String, Fetch>>,
}

impl DataSource for Fake {
    fn fetch(&self, q: &Query) -> Fetch {
        self.answers
            .borrow()
            .get(&q.gvr.to_string())
            .cloned()
            .unwrap_or(Fetch::Pending)
    }
}

fn browser(gvr: &str, payload: Payload, namespaced: bool, ns: &str) -> Browser {
    let src = Rc::new(Fake::default());
    src.answers.borrow_mut().insert(
        gvr.to_owned(),
        Fetch::Ready(Fetched {
            payload,
            synced: true,
            error: None,
        }),
    );
    let source: Rc<dyn DataSource> = src;
    let env = Rc::new(BrowserEnv {
        source,
        refresh: Duration::from_secs(2),
        gpu_vendors: Vec::new(),
        clock: Rc::new(|| "2026-12-08T00:00:00Z".parse().expect("date")),
        namespaces: RefCell::default(),
        read_only: std::cell::Cell::new(false),
    });
    let mut b = Browser::new(Spec::new(Gvr::new(gvr), "X", namespaced, ns), env);
    b.start();
    b.tick(Instant::now());
    b
}

fn object(v: Value) -> Arc<DynamicObject> {
    Arc::new(serde_json::from_value(v).expect("objet"))
}

fn ids(b: &Browser) -> Vec<String> {
    b.table().shown().rows().map(|r| r.row.id.clone()).collect()
}

fn draw(v: &dyn View) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(150, 10)).expect("terminal");
    let theme = Theme::stock();
    t.draw(|f| v.render(f.area(), f.buffer_mut(), &theme))
        .expect("draw");
    t.backend().buffer().clone()
}

fn find(buf: &Buffer, needle: &str) -> Option<(u16, u16)> {
    (0..buf.area.height).find_map(|y| {
        let l: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        let i = l.find(needle)?;
        Some((u16::try_from(l[..i].chars().count()).ok()?, y))
    })
}

#[test]
fn services_rendus_depuis_le_cache() {
    let svc = object(json!({
        "apiVersion": "v1", "kind": "Service",
        "metadata": {"name": "web", "namespace": "default",
                     "creationTimestamp": "2026-12-07T00:00:00Z"},
        "spec": {"type": "ClusterIP", "clusterIP": "10.0.0.1",
                 "ports": [{"name": "http", "port": 80, "protocol": "TCP"}]},
    }));
    let b = browser(known::SVC, Payload::Objects(vec![svc]), true, "default");
    assert_eq!(ids(&b), ["default/web"]);
    let h = b.table().shown().header().column_names(true);
    assert!(h.contains(&"CLUSTER-IP".to_owned()), "{h:?}");
    let buf = draw(&b);
    assert!(find(&buf, "http:80►0").is_some());
}

/// Un volume `Available` est en vert codé en dur (`tcell.ColorGreen`), hors skin.
#[test]
fn volume_disponible_en_vert() {
    let pv = |name: &str, phase: &str| {
        object(json!({
            "apiVersion": "v1", "kind": "PersistentVolume",
            "metadata": {"name": name, "creationTimestamp": "2026-12-07T00:00:00Z"},
            "spec": {"capacity": {"storage": "2048Mi"}, "accessModes": ["ReadWriteOnce"]},
            "status": {"phase": phase},
        }))
    };
    let b = browser(
        known::PV,
        Payload::Objects(vec![pv("a-bound", "Bound"), pv("b-free", "Available")]),
        false,
        "",
    );
    assert_eq!(ids(&b), ["-/a-bound", "-/b-free"]);
    let buf = draw(&b);
    let (x, y) = find(&buf, "b-free").expect("ligne b-free");
    assert_eq!(buf[(x, y)].fg, named("green"));
    assert!(find(&buf, "2Gi").is_some());
}

fn events() -> Table {
    let col = |n: &str| ColumnDefinition {
        name: n.to_owned(),
        type_: "string".to_owned(),
        ..ColumnDefinition::default()
    };
    let row = |last: &str, typ: &str, msg: &str, name: &str| TableRow {
        cells: vec![json!(last), json!(typ), json!(msg), json!(name)],
        object: Some(RowObject {
            metadata: ObjectMeta {
                name: Some(name.to_owned()),
                namespace: Some("default".to_owned()),
                ..ObjectMeta::default()
            },
            raw: Value::Null,
        }),
    };
    Table {
        columns: vec![col("Last Seen"), col("Type"), col("Message"), col("Name")],
        rows: vec![
            row("2m", "Normal", "Pulled", "a"),
            row("10s", "Warning", "BackOff", "b"),
            row("1h", "Normal", "Error: retry", "c"),
        ],
        ..Table::default()
    }
}

/// Ctrl-Z des événements : seules les lignes `Warning|Error`, puis toutes ; tri par `LAST SEEN`
/// décroissant (`view/event.go`).
#[test]
fn evenements_ctrl_z_et_tri() {
    let mut b = browser(known::EV, Payload::Table(events()), true, "default");
    assert_eq!(b.table().sort_col().name, "LAST SEEN");
    assert!(!b.table().sort_col().asc);
    assert_eq!(
        ids(&b),
        ["default/c", "default/a", "default/b"],
        "1h, 2m, 10s"
    );
    assert!(matches!(
        b.handle_key(Key::Ctrl('z')),
        KeyOutcome::Handled(_)
    ));
    assert_eq!(b.table().filter(), "Warning|Error");
    assert!(!b.table().is_toast());
    assert_eq!(ids(&b), ["default/c", "default/b"]);
    assert!(matches!(
        b.handle_key(Key::Ctrl('z')),
        KeyOutcome::Handled(_)
    ));
    assert_eq!(b.table().filter(), "");
    assert_eq!(ids(&b).len(), 3);
}
