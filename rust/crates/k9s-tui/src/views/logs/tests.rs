//! Tests de la vue des logs, sur une source factice : aucun cluster.

use std::cell::{Cell, RefCell};

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::app::AppState;
use crate::stack::Stack;
use crate::views::Help;

/// Flux factices : garde les demandes et la dernière boîte, compte les flux vivants.
#[derive(Default)]
struct Fake {
    reqs: RefCell<Vec<LogRequest>>,
    inbox: RefCell<Option<Inbox>>,
    live: Rc<Cell<usize>>,
}

struct Guard(Rc<Cell<usize>>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl LogSource for Fake {
    fn tail(&self, req: &LogRequest, inbox: Inbox) -> Streams {
        self.reqs.borrow_mut().push(req.clone());
        *self.inbox.borrow_mut() = Some(inbox);
        self.live.set(self.live.get() + 1);
        Box::new(Guard(Rc::clone(&self.live)))
    }
}

impl Fake {
    fn send(&self, ev: LogEvent) {
        let ib = self.inbox.borrow();
        ib.as_ref().expect("flux démarré").push(ev);
    }

    /// Une ligne du flux de `container`, construite comme la source réelle (`ToLogItem`).
    fn line(&self, container: &str, text: &str) {
        let req = self.last();
        let LogTarget::Pod(cc) = &req.target else {
            panic!("pod")
        };
        let o = pod_streams(&req.opts, cc)
            .into_iter()
            .find(|o| o.container == container)
            .expect("flux du conteneur");
        let item = o.to_log_item(format!("2026-12-08T10:00:00Z {text}"));
        self.send(LogEvent::Line(item));
    }

    fn last(&self) -> LogRequest {
        self.reqs.borrow().last().cloned().expect("demande")
    }
}

fn request(cc: &[&str]) -> LogRequest {
    let pod: kube::core::DynamicObject = serde_json::from_value(serde_json::json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": "p", "namespace": "ns"},
        "spec": {"containers": cc.iter().map(|n| serde_json::json!({"name": n})).collect::<Vec<_>>()},
    }))
    .expect("pod");
    LogRequest::for_pod("ns/p", &pod, false)
}

fn open(cc: &[&str], settings: LogSettings) -> (Rc<Fake>, LogView) {
    let fake = Rc::new(Fake::default());
    let src: Rc<dyn LogSource> = fake.clone();
    let mut v = LogView::new(request(cc), settings, src);
    v.start();
    (fake, v)
}

fn press(v: &mut LogView, k: Key) -> Vec<Effect> {
    match v.handle_key(k) {
        KeyOutcome::Handled(fx) => fx,
        KeyOutcome::Ignored => panic!("touche ignorée : {k:?}"),
    }
}

fn tick(v: &mut LogView) -> Vec<Effect> {
    v.tick(Instant::now())
}

fn draw(v: &LogView, w: u16, h: u16) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(w, h)).expect("terminal");
    t.draw(|f| v.render(f.area(), f.buffer_mut(), &Theme::stock()))
        .expect("draw");
    let buf = t.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_owned())
                .collect::<String>()
        })
        .collect()
}

fn shown(v: &LogView) -> Vec<String> {
    v.pane().lines().map(|l| l.plain().to_owned()).collect()
}

#[test]
fn presets_de_temps_et_requetes() {
    let (fake, mut v) = open(&["app"], LogSettings::default());
    let p = fake.last().opts.to_params();
    assert_eq!(
        (p.tail_lines, p.since_seconds, p.follow),
        (Some(100), None, true)
    );
    assert!(v.title().contains("(ns/p:app)[tail]"), "{}", v.title());

    for (k, secs, label) in [('2', 60, "1m"), ('5', 30 * 60, "30m"), ('6', 3600, "1h")] {
        press(&mut v, Key::Char(k));
        let p = fake.last().opts.to_params();
        assert_eq!(p.since_seconds, Some(secs), "{k}");
        assert!(v.title().contains(&format!("[{label}]")), "{}", v.title());
    }
    press(&mut v, Key::Char('1'));
    let p = fake.last().opts.to_params();
    assert_eq!(
        (p.follow, p.limit_bytes, p.tail_lines),
        (false, Some(5000), None)
    );
    assert!(v.title().contains("[head]"));
    press(&mut v, Key::Char('0'));
    let o = fake.last().opts;
    assert_eq!((o.head, o.since_seconds), (false, -1));
    assert_eq!(fake.reqs.borrow().len(), 6);
    assert_eq!(
        fake.live.get(),
        1,
        "chaque relance arrête les flux précédents"
    );
}

#[test]
fn arret_quand_la_vue_quitte_la_pile() {
    let fake = Rc::new(Fake::default());
    let src: Rc<dyn LogSource> = fake.clone();
    let mut s = Stack::new();
    s.push(Box::new(Help::new(Vec::new())));
    s.push(Box::new(LogView::new(
        request(&["app"]),
        LogSettings::default(),
        src,
    )));
    assert_eq!(fake.live.get(), 1, "démarré à l'empilement");
    s.push(Box::new(Help::new(Vec::new())));
    s.pop();
    assert_eq!(
        fake.live.get(),
        1,
        "une vue par-dessus n'arrête pas les flux"
    );
    s.pop();
    assert_eq!(fake.live.get(), 0, "dépilée : flux arrêtés");
}

#[test]
fn prefixes_multi_conteneurs_et_rendu() {
    let (fake, mut v) = open(&["a", "b"], LogSettings::default());
    assert!(v.request().opts.all_containers);
    assert!(draw(&v, 60, 6)[2].contains("Waiting for logs..."));
    fake.line("a", "hello");
    fake.line("b", "\x1b[32mworld\x1b[0m");
    assert!(tick(&mut v).is_empty());
    let rows = draw(&v, 60, 6);
    assert!(rows[0].contains(" Logs(ns/p)[tail] "), "{}", rows[0]);
    assert!(rows[1].contains("Autoscroll:On"), "{}", rows[1]);
    assert!(
        !rows[1].contains("AllContainers"),
        "pas de conteneur par défaut"
    );
    assert!(rows[2].contains("a hello"), "{}", rows[2]);
    assert!(rows[3].contains("b world"), "{}", rows[3]);

    press(&mut v, Key::Char('t'));
    assert!(
        shown(&v)[0].starts_with("2026-12-08T10:00:00Z "),
        "{:?}",
        shown(&v)
    );
    assert!(draw(&v, 120, 6)[1].contains("Timestamps:On"));
}

#[test]
fn wrap_et_plein_ecran() {
    let settings = LogSettings {
        full_screen: true,
        ..LogSettings::default()
    };
    let (fake, mut v) = open(&["app"], settings);
    fake.line("app", "0123456789abcdef");
    tick(&mut v);
    // Plein écran : pas de bordure, l'indicateur en haut, les lignes dessous.
    let rows = draw(&v, 10, 3);
    assert_eq!(rows[1], "0123456789", "{rows:?}");
    press(&mut v, Key::Char('w'));
    let rows = draw(&v, 10, 3);
    assert_eq!(
        (rows[1].as_str(), rows[2].as_str()),
        ("0123456789", "abcdef    ")
    );

    let mut st = AppState::default();
    st.push_view(Box::new(v));
    let l = crate::frame::layout(&st, Rect::new(0, 0, 80, 24));
    assert!(l.header.is_none() && l.crumbs.is_none());
    assert_eq!(l.content, Rect::new(0, 0, 80, 24));
}

#[test]
fn filtre_surlignage_et_retour() {
    let (fake, mut v) = open(&["app"], LogSettings::default());
    for m in ["boot ok", "ERROR disk", "serving", "error net"] {
        fake.line("app", m);
    }
    tick(&mut v);
    v.set_filter("error");
    assert_eq!(shown(&v), ["ERROR disk", "error net"]);
    assert!(v.title().contains("</error>"), "{}", v.title());
    let rows = draw(&v, 40, 5);
    let y = 2;
    let x = rows[y].find("ERROR").expect("ligne filtrée");
    let mut t = Terminal::new(TestBackend::new(40, 5)).expect("terminal");
    t.draw(|f| v.render(f.area(), f.buffer_mut(), &Theme::stock()))
        .expect("draw");
    let cell = &t.backend().buffer()[(u16::try_from(x).expect("x"), 2)];
    assert_eq!(cell.fg, HIGHLIGHT, "correspondance surlignée");

    // Les nouvelles lignes passent par le filtre.
    fake.line("app", "ok again");
    fake.line("app", "Error again");
    tick(&mut v);
    assert_eq!(shown(&v).len(), 3);

    v.set_filter("!error");
    assert_eq!(shown(&v), ["boot ok", "serving", "ok again"]);

    // Échap efface le filtre, puis revient à la vue précédente.
    assert!(press(&mut v, Key::Esc).is_empty());
    assert_eq!(shown(&v).len(), 6);
    assert!(matches!(press(&mut v, Key::Esc)[..], [Effect::Pop]));
}

#[test]
fn defilement_auto_et_navigation() {
    let (fake, mut v) = open(&["app"], LogSettings::default());
    for i in 0..20 {
        fake.line("app", &format!("l{i:02}"));
    }
    tick(&mut v);
    let rows = draw(&v, 20, 6);
    assert!(rows[4].contains("l19"), "{rows:?}");

    press(&mut v, Key::Char('s'));
    assert!(draw(&v, 120, 6)[1].contains("Autoscroll:Off"));
    press(&mut v, Key::Char('k'));
    fake.line("app", "l20");
    tick(&mut v);
    let rows = draw(&v, 20, 6);
    assert!(rows[4].contains("l18"), "vue figée : {rows:?}");

    press(&mut v, Key::Char('G'));
    assert!(draw(&v, 20, 6)[4].contains("l20"));
    press(&mut v, Key::Char('g'));
    assert!(draw(&v, 20, 6)[2].contains("l00"));

    press(&mut v, Key::Char('s'));
    fake.line("app", "l21");
    tick(&mut v);
    assert!(draw(&v, 20, 6)[4].contains("l21"), "défilement repris");
    assert!(matches!(v.handle_key(Key::Char('/')), KeyOutcome::Ignored));
}

#[test]
fn borne_effacement_et_echec() {
    let mut settings = LogSettings::default();
    settings.logger.buffer_size = 3;
    let (fake, mut v) = open(&["app"], settings);
    for i in 0..5 {
        fake.line("app", &format!("l{i}"));
    }
    tick(&mut v);
    assert_eq!(shown(&v), ["l2", "l3", "l4"]);
    press(&mut v, Key::Char('C'));
    assert!(shown(&v).is_empty());

    fake.send(LogEvent::Failed("boom".into()));
    let fx = tick(&mut v);
    assert!(matches!(&fx[..], [Effect::Flash(FlashLevel::Err, m)] if m == "boom"));
    assert_eq!(shown(&v), ["boom"]);
}

#[test]
fn tous_les_conteneurs_avec_annotation() {
    let pod: kube::core::DynamicObject = serde_json::from_value(serde_json::json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": "p", "namespace": "ns",
            "annotations": {"kubectl.kubernetes.io/default-container": "b"}},
        "spec": {"containers": [{"name": "a"}, {"name": "b"}]},
    }))
    .expect("pod");
    let fake = Rc::new(Fake::default());
    let src: Rc<dyn LogSource> = fake.clone();
    let mut v = LogView::new(
        LogRequest::for_pod("ns/p", &pod, false),
        LogSettings::default(),
        src,
    );
    v.start();
    assert_eq!(fake.last().opts.container, "b");
    assert!(draw(&v, 120, 4)[1].contains("AllContainers:Off"));
    press(&mut v, Key::Char('a'));
    let o = fake.last().opts;
    assert!(o.all_containers && o.container.is_empty());
    assert!(draw(&v, 120, 4)[1].contains("AllContainers:On"));
}

#[test]
fn sauvegarde_dans_le_dossier_des_dumps() {
    let dir = tempfile::tempdir().expect("tmp");
    let dumps = dir.path().join("ctx").to_string_lossy().into_owned();
    let settings = LogSettings {
        dumps_dir: dumps.clone(),
        ..LogSettings::default()
    };
    let (fake, mut v) = open(&["app"], settings);
    fake.line("app", "one");
    fake.line("app", "two");
    tick(&mut v);
    let fx = press(&mut v, Key::Ctrl('s'));
    let [Effect::Flash(FlashLevel::Info, msg)] = &fx[..] else {
        panic!("{fx:?}")
    };
    assert!(msg.starts_with(&format!("Log {dumps}/ns-p-")), "{msg}");
    let files: Vec<_> = std::fs::read_dir(&dumps)
        .expect("dossier créé")
        .map(|e| e.expect("entrée").path())
        .collect();
    assert_eq!(files.len(), 1);
    assert!(files[0].to_string_lossy().ends_with(".log"));
    assert_eq!(
        std::fs::read_to_string(&files[0]).expect("fichier"),
        "one\ntwo\n"
    );
}
