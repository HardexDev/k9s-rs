//! Marques et sélection multiple (`ui/select_table.go:131-215`, `view/table.go:228-230`) :
//! Espace, Ctrl-Espace, Ctrl-\, puis suppression et kill de plusieurs objets, sur `TestBackend`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k9s_kube::{Gvr, known};
use k9s_tui::theme::color;
use k9s_tui::views::{Browser, BrowserEnv, DataSource, Fetch, Fetched, Payload, Query, Spec};
use k9s_tui::{AppState, Cmd, Key, Msg, Theme, View, update};
use kube::core::DynamicObject;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::json;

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

fn pod(name: &str) -> Arc<DynamicObject> {
    let v = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": name, "namespace": "default", "creationTimestamp": "2026-12-07T00:00:00Z"},
        "spec": {"containers": [{"name": "c", "image": "busybox"}]},
        "status": {"phase": "Running"},
    });
    Arc::new(serde_json::from_value(v).expect("pod"))
}

fn env() -> Rc<BrowserEnv> {
    Rc::new(BrowserEnv {
        source: Rc::new(Pods(["pa", "pb", "pc", "pd"].map(pod).to_vec())),
        refresh: Duration::from_secs(2),
        gpu_vendors: Vec::new(),
        clock: Rc::new(|| "2026-12-08T00:00:00Z".parse().expect("date")),
        namespaces: RefCell::default(),
        read_only: Cell::new(false),
    })
}

fn app() -> AppState {
    let mut b = Browser::new(
        Spec::new(Gvr::new(known::POD), "Pod", true, "default"),
        env(),
    );
    b.start();
    b.tick(Instant::now());
    let mut st = AppState::default();
    st.push_view(Box::new(b));
    st
}

fn keys(st: &mut AppState, kk: &[Key]) -> Vec<Cmd> {
    kk.iter().flat_map(|k| update(st, Msg::Key(*k))).collect()
}

fn marks(st: &AppState) -> Vec<String> {
    let top = st.stack.top().expect("vue");
    top.selected_items()
}

#[test]
fn espace_ctrl_espace_et_effacement() {
    let mut st = app();
    assert_eq!(
        marks(&st),
        ["default/pa"],
        "sans marque : la ligne du curseur"
    );
    keys(&mut st, &[Key::Char(' '), Key::Char('j'), Key::Char('j')]);
    assert_eq!(marks(&st), ["default/pa"]);
    keys(&mut st, &[Key::Ctrl(' ')]);
    assert_eq!(
        marks(&st),
        ["default/pa", "default/pb", "default/pc"],
        "Ctrl-Espace marque jusqu'à la marque précédente"
    );
    keys(&mut st, &[Key::Char(' ')]);
    assert_eq!(marks(&st), ["default/pa", "default/pb"], "Espace démarque");
    keys(&mut st, &[Key::Ctrl('\\')]);
    assert_eq!(marks(&st), ["default/pc"], "Ctrl-\\ efface tout");

    // Sans marque avant : la marque suivante, sans la ligne du curseur (comme Go).
    let mut st = app();
    keys(
        &mut st,
        &[
            Key::Char('G'),
            Key::Char(' '),
            Key::Char('g'),
            Key::Ctrl(' '),
        ],
    );
    assert_eq!(marks(&st), ["default/pb", "default/pc", "default/pd"]);
    // Ni marque avant ni après : rien.
    let mut st = app();
    keys(&mut st, &[Key::Ctrl(' ')]);
    assert_eq!(marks(&st), ["default/pa"]);

    // Les marques ne sont pas dans le menu (actions partagées).
    let hints = st.stack.top().expect("vue").hints();
    assert!(!hints.iter().any(|h| h.description.starts_with("Mark")));
}

#[test]
fn lignes_marquees_en_couleur() {
    let mut st = app();
    keys(&mut st, &[Key::Char('j'), Key::Char(' '), Key::Char('j')]);
    let theme = Theme::stock();
    let mut buf = Buffer::empty(Rect::new(0, 0, 80, 8));
    st.stack
        .top()
        .expect("vue")
        .render(buf.area, &mut buf, &theme);
    let mark = color(&theme.styles.k9s.views.table.mark_color);
    let row_of = |name: &str| {
        (0..buf.area.height)
            .find(|&y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .contains(&format!(" {name} "))
            })
            .expect("ligne")
    };
    assert_eq!(buf[(2, row_of("pb"))].fg, mark, "ligne marquée");
    assert_ne!(buf[(2, row_of("pa"))].fg, mark);
}

#[test]
fn suppression_et_kill_de_plusieurs_objets() {
    let mut st = app();
    keys(&mut st, &[Key::Char(' '), Key::Char('j'), Key::Char(' ')]);
    keys(&mut st, &[Key::Ctrl('d')]);
    let d = st.dialog().expect("dialogue");
    assert_eq!(d.message(), "Delete 2 marked v1/pods?");
    let cmds = keys(&mut st, &[Key::Tab, Key::Enter]);
    let [Cmd::Delete(r)] = cmds.as_slice() else {
        panic!("{cmds:?}")
    };
    assert_eq!(r.paths, ["default/pa", "default/pb"]);
    assert_eq!(
        st.flash().message().map(|(_, m)| m.to_owned()),
        Some("Delete 2 marked v1/pods".to_owned())
    );
    assert_eq!(marks(&st), ["default/pb"], "marques retirées après OK");

    // Annuler garde les marques.
    let mut st = app();
    keys(&mut st, &[Key::Char(' '), Key::Char('j'), Key::Char(' ')]);
    keys(&mut st, &[Key::Ctrl('d'), Key::Esc]);
    assert_eq!(marks(&st).len(), 2);

    // Une marque cachée par le filtre est comptée.
    let mut st = app();
    keys(&mut st, &[Key::Char(' '), Key::Char('j'), Key::Char(' ')]);
    keys(
        &mut st,
        &[Key::Char('/'), Key::Char('p'), Key::Char('b'), Key::Enter],
    );
    keys(&mut st, &[Key::Ctrl('d')]);
    assert_eq!(
        st.dialog().expect("dialogue").message(),
        "Delete 2 marked v1/pods? (1 currently hidden by filter)"
    );

    // Ctrl-K : tout de suite, sur toutes les marques.
    let mut st = app();
    keys(&mut st, &[Key::Char(' '), Key::Char('j'), Key::Char(' ')]);
    let cmds = keys(&mut st, &[Key::Ctrl('k')]);
    let [Cmd::Delete(r)] = cmds.as_slice() else {
        panic!("{cmds:?}")
    };
    assert_eq!((r.paths.len(), r.grace, r.kill), (2, Some(1), true));
    assert_eq!(
        st.flash().message().map(|(_, m)| m.to_owned()),
        Some("Delete 2 marked v1/pods".to_owned())
    );
    assert_eq!(marks(&st), ["default/pb"]);
}

#[test]
fn copie_des_noms_et_des_namespaces() {
    let copied = |cmds: &[Cmd]| match cmds {
        [Cmd::Copy(text, msg)] => (text.clone(), msg.clone()),
        _ => panic!("{cmds:?}"),
    };
    let mut st = app();
    assert_eq!(
        copied(&keys(&mut st, &[Key::Char('c')])),
        (
            "pa".to_owned(),
            "Resource name copied to clipboard...".to_owned()
        )
    );
    assert_eq!(
        copied(&keys(&mut st, &[Key::Char('n')])),
        (
            "default".to_owned(),
            "Resource namespace copied to clipboard...".to_owned()
        )
    );
    keys(&mut st, &[Key::Char(' '), Key::Char('j'), Key::Char(' ')]);
    assert_eq!(
        copied(&keys(&mut st, &[Key::Char('c')])),
        (
            "pa\npb".to_owned(),
            "2 resource names copied to clipboard...".to_owned()
        )
    );
    assert_eq!(
        copied(&keys(&mut st, &[Key::Char('n')])),
        (
            "default\ndefault".to_owned(),
            "2 resource namespaces copied to clipboard...".to_owned()
        )
    );
    // Cachées du menu, comme en Go.
    let hints = st.stack.top().expect("vue").hints();
    assert!(hints.iter().any(|h| h.description == "Copy" && !h.visible));
    assert!(
        hints
            .iter()
            .any(|h| h.description == "Copy Namespace" && !h.visible)
    );
}
