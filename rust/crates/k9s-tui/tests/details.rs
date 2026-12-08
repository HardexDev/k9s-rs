//! Vues YAML et describe, dialogue de suppression et lecture seule, sur `TestBackend` avec des
//! sources factices : aucun cluster, aucune config lue sur disque.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k9s_kube::{Gvr, known};
use k9s_tui::views::{
    Browser, BrowserEnv, DataSource, DeleteRequest, DetailKind, DetailRequest, DetailSettings,
    DetailSource, DetailsView, Fetch, Fetched, Payload, Pending, Query, Spec,
};
use k9s_tui::{AppState, Cmd, Effect, FlashLevel, Key, KeyOutcome, Msg, Theme, View, update};
use kube::core::DynamicObject;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use serde_json::json;

const YAML: &str = "apiVersion: v1\nkind: Pod\nmetadata:\n  name: api\n  namespace: default\nspec:\n  containers:\n  - image: busybox\n    name: api\n";

/// Source de pods factice.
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

fn env(read_only: bool) -> Rc<BrowserEnv> {
    Rc::new(BrowserEnv {
        source: Rc::new(Pods(vec![pod("api")])),
        refresh: Duration::from_secs(2),
        gpu_vendors: Vec::new(),
        clock: Rc::new(|| "2026-12-08T00:00:00Z".parse().expect("date")),
        namespaces: RefCell::default(),
        read_only: Cell::new(read_only),
    })
}

fn pods(env: &Rc<BrowserEnv>, verbs: Option<&[&str]>) -> Browser {
    let mut spec = Spec::new(Gvr::new(known::POD), "Pod", true, "default");
    spec.verbs = verbs.map(|vv| vv.iter().map(|v| (*v).to_owned()).collect());
    let mut b = Browser::new(spec, Rc::clone(env));
    b.start();
    b.tick(Instant::now());
    b
}

/// Source de texte factice : répond ce qu'on lui a donné et note les demandes.
#[derive(Default)]
struct Text {
    answer: RefCell<Option<Result<String, String>>>,
    asked: RefCell<Vec<DetailRequest>>,
}

impl DetailSource for Text {
    fn fetch(&self, req: &DetailRequest) -> Pending {
        self.asked.borrow_mut().push(req.clone());
        match self.answer.borrow().clone() {
            Some(r) => Pending::ready(r),
            None => Pending::new(),
        }
    }
}

fn request(kind: DetailKind) -> DetailRequest {
    DetailRequest {
        kind,
        gvr: Gvr::new(known::POD),
        path: "default/api".to_owned(),
        kind_name: "Pod".to_owned(),
        managed: false,
    }
}

fn details(src: &Rc<Text>, kind: DetailKind, settings: DetailSettings) -> DetailsView {
    let s: Rc<dyn DetailSource> = src.clone();
    let mut v = DetailsView::new(request(kind), settings, s);
    v.start();
    v
}

fn draw(v: &dyn View, w: u16, h: u16) -> Buffer {
    let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
    v.render(buf.area, &mut buf, &Theme::stock());
    buf
}

fn line(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
}

fn find(buf: &Buffer, needle: &str) -> Option<(u16, u16)> {
    (0..buf.area.height).find_map(|y| {
        let l = line(buf, y);
        let i = l.find(needle)?;
        Some((u16::try_from(l[..i].chars().count()).ok()?, y))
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

fn handled(o: KeyOutcome) -> Vec<Effect> {
    match o {
        KeyOutcome::Handled(fx) => fx,
        KeyOutcome::Ignored => panic!("touche ignorée"),
    }
}

#[test]
fn vue_yaml_rendu_couleurs_et_titre() {
    let src = Rc::new(Text::default());
    *src.answer.borrow_mut() = Some(Ok(YAML.to_owned()));
    let mut v = details(&src, DetailKind::Yaml, DetailSettings::default());
    assert_eq!(src.asked.borrow().len(), 1, "lecture au démarrage");
    assert!(v.tick(Instant::now()).is_empty());
    assert_eq!(v.name(), "YAML");
    assert_eq!(v.title(), " YAML(default/api) ");

    let buf = draw(&v, 60, 14);
    assert!(
        line(&buf, 0).contains(" YAML(default/api) "),
        "{}",
        line(&buf, 0)
    );
    let (x, y) = find(&buf, "apiVersion: v1").expect("texte");
    assert_eq!(x, 2, "bordure et marge de 1");
    let theme = Theme::stock();
    let y_st = &theme.styles.k9s.views.yaml;
    let key = &buf[(x, y)];
    assert_eq!(key.fg, k9s_tui::theme::color(&y_st.key_color));
    assert!(key.modifier.contains(Modifier::BOLD));
    assert_eq!(
        buf[(x + 10, y)].fg,
        k9s_tui::theme::color(&y_st.colon_color)
    );
    assert_eq!(
        buf[(x + 12, y)].fg,
        k9s_tui::theme::color(&y_st.value_color)
    );
    let (_, y2) = find(&buf, "- image: busybox").expect("liste");
    assert_eq!(line(&buf, y2).trim_matches(['│', ' ']), "- image: busybox");

    // Plein écran : ni bordure ni marge.
    handled(v.handle_key(Key::Char('f')));
    assert!(v.full_screen());
    let buf = draw(&v, 60, 14);
    assert_eq!(find(&buf, "apiVersion: v1"), Some((0, 0)));
}

#[test]
fn recherche_surligne_et_parcourt() {
    let src = Rc::new(Text::default());
    *src.answer.borrow_mut() = Some(Ok(YAML.to_owned()));
    let mut v = details(&src, DetailKind::Yaml, DetailSettings::default());
    v.tick(Instant::now());
    assert!(
        matches!(v.handle_key(Key::Char('n')), KeyOutcome::Ignored),
        "n sans recherche passe"
    );
    v.set_filter("api");
    assert_eq!(v.matches(), (3, 0), "apiVersion, name: api, name: api");
    assert_eq!(v.title(), " YAML(default/api) </api[1:3]> ");
    let buf = draw(&v, 60, 14);
    let (x, y) = find(&buf, "apiVersion").expect("texte");
    assert!(
        buf[(x, y)].bg != buf[(x + 3, y)].bg,
        "seule la correspondance courante est surlignée"
    );
    handled(v.handle_key(Key::Char('n')));
    handled(v.handle_key(Key::Char('n')));
    assert_eq!(v.matches(), (3, 2));
    handled(v.handle_key(Key::Char('n')));
    assert_eq!(v.matches(), (3, 0), "on reboucle");
    handled(v.handle_key(Key::Char('N')));
    assert_eq!(v.matches(), (3, 2));

    // La correspondance courante est amenée à l'écran.
    let long: String = (0..100).map(|i| format!("k{i}: v\n")).collect();
    *src.answer.borrow_mut() = Some(Ok(format!("{long}target: here\n")));
    let mut v = details(&src, DetailKind::Describe, DetailSettings::default());
    v.tick(Instant::now());
    v.set_filter("target");
    let buf = draw(&v, 40, 10);
    assert!(find(&buf, "target: here").is_some());
    assert!(v.top() > 90);
}

#[test]
fn managed_fields_auto_refresh_et_retour() {
    let src = Rc::new(Text::default());
    *src.answer.borrow_mut() = Some(Ok(YAML.to_owned()));
    let settings = DetailSettings {
        auto_refresh: true,
        ..DetailSettings::default()
    };
    let mut v = details(&src, DetailKind::Yaml, settings);
    let t0 = Instant::now();
    v.tick(t0);
    let fx = handled(v.handle_key(Key::Char('m')));
    assert_eq!(
        flashes(&fx),
        [(FlashLevel::Info, "toggled managed fields".to_owned())]
    );
    assert!(src.asked.borrow().last().expect("demande").managed);
    v.tick(t0);
    v.tick(t0 + Duration::from_secs(6));
    assert_eq!(src.asked.borrow().len(), 3, "relu après 5 s");
    let fx = handled(v.handle_key(Key::Char('r')));
    assert_eq!(
        flashes(&fx),
        [(FlashLevel::Info, "Auto-refresh is disabled".to_owned())]
    );
    assert!(matches!(
        &handled(v.handle_key(Key::Esc))[..],
        [Effect::Pop]
    ));

    let d = details(&src, DetailKind::Describe, DetailSettings::default());
    assert!(
        !d.hints()
            .iter()
            .any(|h| h.description == "Toggle ManagedFields")
    );
}

#[test]
fn erreur_de_describe_en_flash() {
    let src = Rc::new(Text::default());
    *src.answer.borrow_mut() = Some(Err("error: the server doesn't have a resource type".into()));
    let mut v = details(&src, DetailKind::Describe, DetailSettings::default());
    let fx = v.tick(Instant::now());
    assert_eq!(
        flashes(&fx),
        [(
            FlashLevel::Err,
            "error: the server doesn't have a resource type".to_owned()
        )]
    );
    let buf = draw(&v, 70, 6);
    let (x, y) = find(&buf, "error: the server").expect("message affiché");
    assert_eq!(buf[(x, y)].fg, Color::Red);
}

#[test]
fn sauvegarde_dans_les_screen_dumps() {
    let dir = tempfile::tempdir().expect("tmp");
    let dumps = dir.path().join("dumps").display().to_string();
    let src = Rc::new(Text::default());
    *src.answer.borrow_mut() = Some(Ok("Name: api\n".to_owned()));
    let settings = DetailSettings {
        dumps_dir: dumps.clone(),
        ..DetailSettings::default()
    };
    let mut v = details(&src, DetailKind::Describe, settings);
    v.tick(Instant::now());
    let fx = handled(v.handle_key(Key::Ctrl('s')));
    assert_eq!(
        flashes(&fx),
        [(
            FlashLevel::Info,
            "File \"default-api--describe\" saved successfully!".to_owned()
        )]
    );
    let files: Vec<_> = std::fs::read_dir(&dumps)
        .expect("dossier")
        .flatten()
        .collect();
    let [f] = &files[..] else { panic!("{files:?}") };
    let name = f.file_name().to_string_lossy().into_owned();
    assert!(name.starts_with("default-api--describe--") && name.ends_with(".yaml"));
    assert_eq!(
        std::fs::read_to_string(f.path()).expect("lu"),
        "Name: api\n"
    );
}

#[test]
fn touches_y_d_et_entree_du_navigateur() {
    let e = env(false);
    let mut b = pods(&e, None);
    let fx = handled(b.handle_key(Key::Char('y')));
    let [Effect::Cmd(Cmd::Details(r))] = &fx[..] else {
        panic!("{fx:?}")
    };
    assert_eq!(**r, request(DetailKind::Yaml));
    let fx = handled(b.handle_key(Key::Char('d')));
    let [Effect::Cmd(Cmd::Details(r))] = &fx[..] else {
        panic!("{fx:?}")
    };
    assert_eq!(r.kind, DetailKind::Describe);
    // Entrée sur un pod : ses conteneurs (`showContainers`), pas le describe.
    let fx = handled(b.handle_key(Key::Enter));
    assert!(matches!(&fx[..], [Effect::Push(v)] if v.name() == "Containers"));

    let a = Browser::aliases(k9s_render::Header::default(), Vec::new(), "", Rc::clone(&e));
    assert!(
        !a.hints()
            .iter()
            .any(|h| h.description == "YAML" || h.description == "Delete")
    );
}

/// Ouvre le dialogue sur `api` dans une app et rend ses touches.
fn app_with_dialog(e: &Rc<BrowserEnv>) -> AppState {
    let mut st = AppState::default();
    st.push_view(Box::new(pods(e, None)));
    assert!(update(&mut st, Msg::Key(Key::Ctrl('d'))).is_empty());
    assert!(st.dialog().is_some(), "Ctrl-D ouvre le dialogue");
    st
}

fn keys(st: &mut AppState, kk: &[Key]) -> Vec<Cmd> {
    kk.iter().flat_map(|k| update(st, Msg::Key(*k))).collect()
}

fn deleted(cmds: &[Cmd]) -> DeleteRequest {
    let [Cmd::Delete(r)] = cmds else {
        panic!("{cmds:?}")
    };
    (**r).clone()
}

#[test]
fn dialogue_de_suppression() {
    let e = env(false);

    // Annuler (focus initial), puis Échap.
    let mut st = app_with_dialog(&e);
    assert!(keys(&mut st, &[Key::Enter]).is_empty());
    assert!(st.dialog().is_none());
    let mut st = app_with_dialog(&e);
    assert!(
        keys(&mut st, &[Key::Char('j'), Key::Esc]).is_empty(),
        "le dialogue prend j"
    );
    assert!(st.dialog().is_none());

    // OK sans rien changer : Background, délai par défaut.
    let mut st = app_with_dialog(&e);
    let r = deleted(&keys(&mut st, &[Key::Tab, Key::Enter]));
    assert_eq!(
        r,
        DeleteRequest {
            gvr: Gvr::new(known::POD),
            paths: vec!["default/api".into()],
            propagation: Some("Background".into()),
            grace: None,
            kill: false,
        }
    );
    assert_eq!(
        st.flash().message().map(|(_, m)| m.to_owned()),
        Some("Delete resource v1/pods default/api".to_owned())
    );

    // Chaque propagation, puis Force.
    for (downs, want) in [(1, Some("Foreground")), (2, Some("Orphan")), (3, None)] {
        let mut st = app_with_dialog(&e);
        let mut kk = vec![Key::BackTab, Key::BackTab, Key::Enter];
        kk.extend(std::iter::repeat_n(Key::Down, downs));
        kk.extend([Key::Enter, Key::Tab, Key::Tab, Key::Tab, Key::Enter]);
        let r = deleted(&keys(&mut st, &kk));
        assert_eq!(r.propagation.as_deref(), want);
        assert_eq!(r.grace, None);
    }
    let mut st = app_with_dialog(&e);
    let r = deleted(&keys(
        &mut st,
        &[Key::BackTab, Key::Char(' '), Key::Tab, Key::Tab, Key::Enter],
    ));
    assert_eq!(
        (r.propagation.as_deref(), r.grace),
        (Some("Background"), Some(0))
    );

    // Le dialogue se dessine par-dessus la vue.
    let st = app_with_dialog(&e);
    let mut buf = Buffer::empty(Rect::new(0, 0, 120, 30));
    k9s_tui::frame::render(&st, buf.area, &mut buf);
    assert!(find(&buf, "<Delete>").is_some());
    assert!(find(&buf, "Delete pods default/api?").is_some());
    assert!(find(&buf, "Propagation:").is_some() && find(&buf, "Background").is_some());
}

#[test]
fn kill_sans_confirmation() {
    let e = env(false);
    let mut b = pods(&e, None);
    let fx = handled(b.handle_key(Key::Ctrl('k')));
    assert_eq!(
        flashes(&fx),
        [(
            FlashLevel::Info,
            "Delete resource v1/pods default/api".to_owned()
        )]
    );
    let Some(Effect::Cmd(Cmd::Delete(r))) = fx.last() else {
        panic!("{fx:?}")
    };
    assert_eq!(
        (r.grace, r.propagation.as_ref(), r.kill),
        (Some(1), None, true)
    );
}

#[test]
fn lecture_seule_et_verbes() {
    let hints =
        |b: &Browser| -> Vec<String> { b.hints().into_iter().map(|h| h.description).collect() };
    let e = env(false);
    let b = pods(&e, None);
    let h = hints(&b);
    assert!(h.contains(&"Delete".to_owned()) && h.contains(&"Kill".to_owned()));

    let b = pods(&e, Some(&["get", "list"]));
    assert!(
        !hints(&b).contains(&"Delete".to_owned()),
        "verbe delete absent"
    );

    let ro = env(true);
    let mut b = pods(&ro, None);
    let h = hints(&b);
    assert!(!h.contains(&"Delete".to_owned()) && !h.contains(&"Kill".to_owned()));
    assert!(h.contains(&"YAML".to_owned()) && h.contains(&"Describe".to_owned()));
    assert!(matches!(b.handle_key(Key::Ctrl('d')), KeyOutcome::Ignored));
    assert!(matches!(b.handle_key(Key::Ctrl('k')), KeyOutcome::Ignored));

    // La lecture seule suit la config au tick suivant.
    let mut b = pods(&e, None);
    e.read_only.set(true);
    b.tick(Instant::now());
    assert!(!hints(&b).contains(&"Delete".to_owned()));
}

#[test]
fn edit_par_kubectl() {
    let hints =
        |b: &Browser| -> Vec<String> { b.hints().into_iter().map(|h| h.description).collect() };
    let e = env(false);
    let mut b = pods(&e, None);
    assert!(hints(&b).contains(&"Edit".to_owned()));
    let fx = handled(b.handle_key(Key::Char('e')));
    let [Effect::Cmd(Cmd::Edit(gvr, path))] = fx.as_slice() else {
        panic!("{fx:?}")
    };
    assert_eq!(
        (gvr.to_string(), path.as_str()),
        ("v1/pods".to_owned(), "default/api")
    );

    let b = pods(&e, Some(&["get", "list", "delete"]));
    assert!(
        !hints(&b).contains(&"Edit".to_owned()),
        "ni patch ni update"
    );
    let b = pods(&e, Some(&["get", "update"]));
    assert!(hints(&b).contains(&"Edit".to_owned()));
    let ro = env(true);
    let mut b = pods(&ro, None);
    assert!(!hints(&b).contains(&"Edit".to_owned()), "lecture seule");
    assert!(matches!(b.handle_key(Key::Char('e')), KeyOutcome::Ignored));
}

#[test]
fn edit_depuis_le_yaml() {
    let src = Rc::new(Text::default());
    *src.answer.borrow_mut() = Some(Ok(YAML.to_owned()));
    let mut v = details(&src, DetailKind::Yaml, DetailSettings::default());
    assert!(
        v.hints()
            .iter()
            .any(|h| h.description == "Edit" && h.visible)
    );
    let fx = handled(v.handle_key(Key::Char('e')));
    let [Effect::Cmd(Cmd::Edit(gvr, path))] = fx.as_slice() else {
        panic!("{fx:?}")
    };
    assert_eq!(
        (gvr.to_string(), path.as_str()),
        ("v1/pods".to_owned(), "default/api")
    );

    let ro = DetailSettings {
        read_only: true,
        ..DetailSettings::default()
    };
    let mut v = details(&src, DetailKind::Describe, ro);
    assert!(matches!(v.handle_key(Key::Char('e')), KeyOutcome::Ignored));
}

#[test]
fn copie_du_texte() {
    let src = Rc::new(Text::default());
    *src.answer.borrow_mut() = Some(Ok("Name: api\nNamespace: default\n".to_owned()));
    let mut v = details(&src, DetailKind::Describe, DetailSettings::default());
    v.tick(Instant::now());
    assert!(
        v.hints()
            .iter()
            .any(|h| h.description == "Copy" && h.visible)
    );
    let fx = handled(v.handle_key(Key::Char('c')));
    let [Effect::Cmd(Cmd::Copy(text, msg))] = fx.as_slice() else {
        panic!("{fx:?}")
    };
    assert_eq!(text, &v.text());
    assert!(text.starts_with("Name:"), "{text:?}");
    assert_eq!(msg, "Content copied to clipboard...");
}
