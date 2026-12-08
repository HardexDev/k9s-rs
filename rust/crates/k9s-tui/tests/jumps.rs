//! Sauts : Shift-J vers le propriétaire (`view/owner_extender.go:40`), sauts personnalisés lus
//! avant la fonction d'Entrée (`view/browser.go:469`, `view/custom_jump.go`), et vue d'une seule
//! instance (`model/table.go:278`).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k9s_cmd::labels::Selector;
use k9s_config::jumps::{CustomJumps, JumpRule};
use k9s_kube::{Gvr, known};
use k9s_tui::flash::FlashLevel;
use k9s_tui::views::{
    Browser, BrowserEnv, DataSource, Fetch, Fetched, Jump, OwnerJump, Payload, Query, Spec,
};
use k9s_tui::{AppState, Cmd, Key, Msg, View, update};
use kube::core::DynamicObject;
use serde_json::{Value, json};

struct Pods(Vec<Arc<DynamicObject>>);

impl DataSource for Pods {
    fn fetch(&self, _q: &Query) -> Fetch {
        Fetch::Ready(Fetched {
            payload: Payload::Objects(self.0.clone()),
            synced: true,
            error: None,
        })
    }
}

fn owner(kind: &str, api: &str, name: &str) -> Value {
    json!({"apiVersion": api, "kind": kind, "name": name, "uid": format!("uid-{name}")})
}

fn pod(name: &str, owners: &[Value]) -> Arc<DynamicObject> {
    let v = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {
            "name": name,
            "namespace": "default",
            "labels": {"app": "web", "app.kubernetes.io/name": "front"},
            "ownerReferences": owners,
            "creationTimestamp": "2026-12-07T00:00:00Z",
        },
        "spec": {"nodeName": "n1", "containers": [{"name": "c", "image": "busybox"}]},
        "status": {"phase": "Running"},
    });
    Arc::new(serde_json::from_value(v).expect("pod"))
}

fn env() -> Rc<BrowserEnv> {
    let pods = vec![
        pod("pa", &[]),
        pod("pb", &[owner("ReplicaSet", "apps/v1", "web-abc")]),
        pod(
            "pc",
            &[
                owner("ReplicaSet", "apps/v1", "web-abc"),
                owner("Job", "batch/v1", "once"),
            ],
        ),
    ];
    Rc::new(BrowserEnv {
        source: Rc::new(Pods(pods)),
        refresh: Duration::from_secs(2),
        gpu_vendors: Vec::new(),
        clock: Rc::new(|| "2026-12-08T00:00:00Z".parse().expect("date")),
        namespaces: RefCell::default(),
        read_only: Cell::new(false),
    })
}

fn app_with(spec: Spec, jumps: CustomJumps) -> AppState {
    let mut b = Browser::new(spec, env()).with_jumps(Rc::new(jumps));
    b.start();
    b.tick(Instant::now());
    let mut st = AppState::default();
    st.push_view(Box::new(b));
    st
}

fn pods_spec() -> Spec {
    Spec::new(Gvr::new(known::POD), "Pod", true, "default")
}

fn keys(st: &mut AppState, kk: &[Key]) -> Vec<Cmd> {
    kk.iter().flat_map(|k| update(st, Msg::Key(*k))).collect()
}

fn flash(st: &AppState) -> Option<(FlashLevel, String)> {
    st.flash().message().map(|(l, m)| (l, m.to_owned()))
}

fn owner_jump(kind: &str, api: &str, name: &str, quiet: bool) -> Cmd {
    Cmd::JumpOwner(Box::new(OwnerJump {
        ns: "default".into(),
        api_version: api.into(),
        kind: kind.into(),
        name: name.into(),
        quiet,
    }))
}

#[test]
fn shift_j_vers_le_proprietaire() {
    let mut st = app_with(pods_spec(), CustomJumps::new());
    let hints = st.stack.top().expect("vue").hints();
    assert!(
        hints.iter().any(|h| h.description == "Jump Owner"),
        "Shift-J au menu"
    );

    assert!(keys(&mut st, &[Key::Char('J')]).is_empty());
    assert_eq!(
        flash(&st),
        Some((
            FlashLevel::Warn,
            "Unable to jump owner: no owner found".into()
        ))
    );

    let cmds = keys(&mut st, &[Key::Char('j'), Key::Char('J')]);
    assert_eq!(
        cmds,
        [owner_jump("ReplicaSet", "apps/v1", "web-abc", false)]
    );

    // Plusieurs propriétaires : la liste « Jump To », Échap ne fait rien.
    let cmds = keys(&mut st, &[Key::Char('j'), Key::Char('J')]);
    assert!(cmds.is_empty());
    let d = st.dialog().expect("liste");
    assert_eq!(d.title(), "<Jump To>");
    assert!(keys(&mut st, &[Key::Esc]).is_empty());
    assert!(st.dialog().is_none());
    let cmds = keys(&mut st, &[Key::Char('J'), Key::Down, Key::Enter]);
    assert_eq!(cmds, [owner_jump("Job", "batch/v1", "once", true)]);
}

#[test]
fn pas_de_shift_j_sur_les_noeuds() {
    let st = app_with(
        Spec::new(Gvr::new(known::NODE), "Node", false, ""),
        CustomJumps::new(),
    );
    let hints = st.stack.top().expect("vue").hints();
    assert!(!hints.iter().any(|h| h.description == "Jump Owner"));
}

fn rule(target: &str, labels: &str, fields: &str, ns: &str) -> CustomJumps {
    let r = JumpRule {
        target_gvr: target.into(),
        label_selector: labels.into(),
        field_selector: fields.into(),
        target_namespace: ns.into(),
    };
    CustomJumps {
        jumps: BTreeMap::from([(known::POD.to_owned(), r)]),
    }
}

#[test]
fn saut_personnalise_avant_entree() {
    let jumps = rule(
        "v1/configmaps",
        r#"app={{ index .metadata.labels "app.kubernetes.io/name" }}"#,
        "spec.nodeName={{.spec.nodeName}}",
        "",
    );
    let mut st = app_with(pods_spec(), jumps);
    let cmds = keys(&mut st, &[Key::Enter]);
    assert_eq!(
        cmds,
        [Cmd::Jump(Box::new(Jump {
            gvr: Gvr::new("v1/configmaps"),
            ns: "default".into(),
            labels: Some(Selector::parse("app=front").expect("sel")),
            fields: Some("spec.nodeName=n1".into()),
        }))],
        "la règle passe avant les conteneurs du pod"
    );
    assert_eq!(st.stack.len(), 1);

    let mut st = app_with(
        pods_spec(),
        rule("v1/secrets", "", "metadata.name={{.metadata.name}}", "all"),
    );
    let cmds = keys(&mut st, &[Key::Enter]);
    assert_eq!(
        cmds,
        [Cmd::Jump(Box::new(Jump {
            gvr: Gvr::new("v1/secrets"),
            ns: String::new(),
            labels: None,
            fields: Some("metadata.name=pa".into()),
        }))]
    );

    let mut st = app_with(
        pods_spec(),
        rule(
            "v1/secrets",
            "app={{.metadata.labels.app}}",
            "",
            "{{.spec.nodeName}}-ns",
        ),
    );
    let cmds = keys(&mut st, &[Key::Enter]);
    let Some(Cmd::Jump(j)) = cmds.first() else {
        panic!("saut attendu : {cmds:?}");
    };
    assert_eq!(j.ns, "n1-ns", "namespace cible en gabarit");
}

#[test]
fn saut_personnalise_en_erreur() {
    let mut st = app_with(
        pods_spec(),
        rule("v1/secrets", "a={{.metadata.name", "", ""),
    );
    assert!(keys(&mut st, &[Key::Enter]).is_empty());
    let (level, msg) = flash(&st).expect("flash");
    assert_eq!(level, FlashLevel::Err);
    assert!(
        msg.starts_with("Custom jump failed: failed to process label selector template: "),
        "{msg}"
    );

    let mut st = app_with(pods_spec(), rule("v1/secrets", "a b c", "", ""));
    assert!(keys(&mut st, &[Key::Enter]).is_empty());
    let (_, msg) = flash(&st).expect("flash");
    assert!(
        msg.starts_with("Custom jump failed: invalid label selector: "),
        "{msg}"
    );
}

#[test]
fn vue_d_une_seule_instance() {
    let spec = Spec {
        instance: Some("default/pb".into()),
        ..pods_spec()
    };
    let st = app_with(spec, CustomJumps::new());
    let top = st.stack.top().expect("vue");
    assert_eq!(top.selected_items(), ["default/pb"]);
    assert!(top.title().contains("pods(default)[1]"), "{}", top.title());
}
