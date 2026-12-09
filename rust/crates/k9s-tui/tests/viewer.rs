//! Visionneuse de logs externe sur `l` (ADR-039) : touches et menu du navigateur avec et sans
//! config, substitution des variables (pod, conteneur, colonnes), repli sur la vue native. Source
//! factice : aucun cluster, aucune config lue sur disque.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k9s_kube::{Gvr, known};
use k9s_tui::views::{
    Browser, BrowserEnv, DataSource, ExternalViewer, Fetch, Fetched, Got, LogViewers, Payload,
    Query, Spec, TermCommand, log_scope,
};
use k9s_tui::{Cmd, Effect, FlashLevel, Key, KeyOutcome, View};
use kube::core::DynamicObject;
use serde_json::{Value, json};

/// Source factice : une liste par ressource, un objet par `gvr|chemin`.
#[derive(Default)]
struct Fake {
    lists: RefCell<HashMap<String, Fetch>>,
    objects: RefCell<HashMap<String, Got>>,
}

impl DataSource for Fake {
    fn fetch(&self, q: &Query) -> Fetch {
        self.lists
            .borrow()
            .get(&q.gvr.to_string())
            .cloned()
            .unwrap_or(Fetch::Pending)
    }

    fn get(&self, gvr: &Gvr, path: &str) -> Got {
        self.objects
            .borrow()
            .get(&format!("{gvr}|{path}"))
            .cloned()
            .unwrap_or_else(|| Got::Failed(format!("{path:?} not found")))
    }
}

fn obj(v: Value) -> Arc<DynamicObject> {
    Arc::new(serde_json::from_value(v).expect("objet"))
}

fn pod() -> Arc<DynamicObject> {
    obj(json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": "api", "namespace": "team", "creationTimestamp": "2026-12-07T00:00:00Z"},
        "spec": {"containers": [{"name": "app", "image": "api:1"}, {"name": "worker", "image": "w:1"}]},
        "status": {
            "phase": "Running",
            "containerStatuses": [
                {"name": "app", "image": "api:1", "imageID": "", "ready": true, "restartCount": 0,
                 "state": {"running": {}}},
                {"name": "worker", "image": "w:1", "imageID": "", "ready": true, "restartCount": 2,
                 "state": {"running": {}}},
            ],
        },
    }))
}

fn deployment() -> Arc<DynamicObject> {
    obj(json!({
        "apiVersion": "apps/v1", "kind": "Deployment",
        "metadata": {"name": "web", "namespace": "team", "creationTimestamp": "2026-12-07T00:00:00Z"},
        "spec": {"replicas": 1, "selector": {"matchLabels": {"app": "web"}},
                 "template": {"spec": {"containers": [{"name": "web", "image": "web:1"}]}}},
        "status": {"replicas": 1, "readyReplicas": 1, "availableReplicas": 1, "updatedReplicas": 1},
    }))
}

fn source() -> Rc<Fake> {
    let src = Rc::new(Fake::default());
    let ready = |oo| {
        Fetch::Ready(Fetched {
            payload: Payload::Objects(oo),
            synced: true,
            error: None,
        })
    };
    src.lists
        .borrow_mut()
        .insert(known::POD.to_owned(), ready(vec![pod()]));
    src.lists
        .borrow_mut()
        .insert(known::DP.to_owned(), ready(vec![deployment()]));
    src.objects
        .borrow_mut()
        .insert(format!("{}|team/web", known::DP), Got::Ready(deployment()));
    src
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

fn viewer(cmd: &str, args: &[&str], found: bool) -> ExternalViewer {
    ExternalViewer {
        command: cmd.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        program: if found {
            Ok(format!("/opt/bin/{cmd}"))
        } else {
            Err(format!("log viewer {cmd:?} not found in PATH"))
        },
    }
}

/// Les visionneuses : `scopes` portée → visionneuse ; le contexte vaut `prod`.
fn viewers(scopes: &[(&str, ExternalViewer)]) -> Rc<LogViewers> {
    let env = [
        ("CONTEXT", "prod"),
        ("CLUSTER", "prod-cluster"),
        ("USER", "jane"),
        ("GROUPS", "n/a"),
        ("KUBECONFIG", "/kc"),
    ];
    Rc::new(LogViewers {
        scopes: scopes
            .iter()
            .map(|(s, v)| ((*s).to_owned(), v.clone()))
            .collect(),
        env: k9s_cmd::Env(
            env.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<BTreeMap<_, _>>(),
        ),
    })
}

fn browser(src: &Rc<Fake>, spec: Spec, vv: Option<Rc<LogViewers>>) -> Browser {
    let mut b = Browser::new(spec, env(src));
    if let Some(vv) = vv {
        b = b.with_log_viewers(vv);
    }
    b.start();
    b.tick(Instant::now());
    b
}

fn pods(src: &Rc<Fake>, vv: Option<Rc<LogViewers>>) -> Browser {
    browser(
        src,
        Spec::new(Gvr::new(known::POD), "Pod", true, "team"),
        vv,
    )
}

fn handled(o: KeyOutcome) -> Vec<Effect> {
    match o {
        KeyOutcome::Handled(fx) => fx,
        KeyOutcome::Ignored => panic!("touche ignorée"),
    }
}

fn external(fx: &[Effect]) -> TermCommand {
    match fx {
        [Effect::Cmd(Cmd::ExternalLogs(c))] => (**c).clone(),
        _ => panic!("visionneuse externe attendue : {fx:?}"),
    }
}

fn hint(b: &Browser, key: &str) -> Option<String> {
    b.hints()
        .into_iter()
        .find(|h| h.mnemonic == key)
        .map(|h| h.description)
}

#[test]
fn portees() {
    let cases = [
        (known::POD, Some("pods")),
        (known::CO, Some("containers")),
        (known::DP, Some("deployments")),
        (known::STS, Some("statefulsets")),
        (known::DS, Some("daemonsets")),
        (known::JOB, Some("jobs")),
        (known::SVC, Some("services")),
        (known::NODE, None),
    ];
    for (gvr, want) in cases {
        assert_eq!(log_scope(&Gvr::new(gvr)), want, "{gvr}");
    }
}

#[test]
fn sans_config_rien_ne_change() {
    let src = source();
    for vv in [None, Some(viewers(&[]))] {
        let mut b = pods(&src, vv);
        assert_eq!(hint(&b, "l").as_deref(), Some("Logs"));
        assert_eq!(hint(&b, "p").as_deref(), Some("Logs Previous"));
        assert_eq!(hint(&b, "Shift-L"), None, "pas de Shift-L");
        assert!(matches!(b.handle_key(Key::Char('L')), KeyOutcome::Ignored));
        let fx = handled(b.handle_key(Key::Char('l')));
        assert!(
            matches!(fx.as_slice(), [Effect::Cmd(Cmd::Logs(r))] if !r.opts.previous),
            "{fx:?}"
        );
    }
}

#[test]
fn pod_avec_visionneuse() {
    let src = source();
    let vv = viewers(&[(
        "pods",
        viewer(
            "stern",
            &[
                "--context",
                "$CONTEXT",
                "-n",
                "$NAMESPACE",
                "^$NAME$",
                "$COL-STATUS",
                "${COL-READY}",
                "$USER@$CLUSTER:$KUBECONFIG",
                "$POD",
            ],
            true,
        ),
    )]);
    let mut b = pods(&src, Some(vv));
    assert_eq!(hint(&b, "l").as_deref(), Some("Logs <stern>"));
    assert_eq!(hint(&b, "Shift-L").as_deref(), Some("Logs"));
    assert_eq!(hint(&b, "p").as_deref(), Some("Logs Previous"));

    let c = external(&handled(b.handle_key(Key::Char('l'))));
    assert_eq!(c.program, "/opt/bin/stern");
    assert_eq!(
        c.args,
        [
            "--context",
            "prod",
            "-n",
            "team",
            "^api$",
            "Running",
            "2/2",
            "jane@prod-cluster:/kc",
            "$POD",
        ],
        "variable inconnue laissée telle quelle"
    );
    assert_eq!(
        (c.viewer.as_str(), c.target.as_str()),
        ("stern", "team/api")
    );
    assert!(c.env.is_empty(), "l'environnement vient du contrôleur");

    let fx = handled(b.handle_key(Key::Char('L')));
    assert!(
        matches!(fx.as_slice(), [Effect::Cmd(Cmd::Logs(r))] if !r.opts.previous),
        "Shift-L : vue native {fx:?}"
    );
    let fx = handled(b.handle_key(Key::Char('p')));
    assert!(
        matches!(fx.as_slice(), [Effect::Cmd(Cmd::Logs(r))] if r.opts.previous),
        "p reste natif {fx:?}"
    );
}

#[test]
fn conteneur_avec_pod() {
    let src = source();
    let vv = viewers(&[(
        "containers",
        viewer("stern", &["-n", "$NAMESPACE", "$POD", "-c", "$NAME"], true),
    )]);
    let spec = Spec {
        path: Some("team/api".to_owned()),
        ..Spec::new(Gvr::new(known::CO), "Container", true, "team")
    };
    let mut b = browser(&src, spec, Some(vv));
    let co = b.table().selected_item().expect("un conteneur").to_owned();
    let c = external(&handled(b.handle_key(Key::Char('l'))));
    assert_eq!(c.args, ["-n", "team", "api", "-c", co.as_str()]);
    assert_eq!(c.target, format!("team/api ({co})"));
}

#[test]
fn deployment_et_vues_filles() {
    let src = source();
    let vv = viewers(&[
        ("pods", viewer("stern", &["$NAME"], true)),
        (
            "deployments",
            viewer("sh", &["-c", "kubectl logs deploy/$NAME | lnav"], true),
        ),
    ]);
    let mut b = browser(
        &src,
        Spec::new(Gvr::new(known::DP), "Deployment", true, "team"),
        Some(vv),
    );
    assert_eq!(hint(&b, "l").as_deref(), Some("Logs <sh>"));
    let c = external(&handled(b.handle_key(Key::Char('l'))));
    assert_eq!(c.args, ["-c", "kubectl logs deploy/web | lnav"]);

    // Entrée : les pods du deployment héritent des visionneuses.
    let fx = handled(b.handle_key(Key::Enter));
    let Some(Effect::Push(mut pods)) = fx.into_iter().find(|e| matches!(e, Effect::Push(_))) else {
        panic!("vue des pods empilée")
    };
    pods.start();
    pods.tick(Instant::now());
    let hints = pods.hints();
    assert!(
        hints.iter().any(|h| h.description == "Logs <stern>"),
        "{hints:?}"
    );
}

#[test]
fn commande_introuvable_flash_et_vue_native() {
    let src = source();
    let vv = viewers(&[("pods", viewer("stern", &["$NAME"], false))]);
    let mut b = pods(&src, Some(vv));
    let fx = handled(b.handle_key(Key::Char('l')));
    let [
        Effect::Flash(FlashLevel::Err, msg),
        Effect::Cmd(Cmd::Logs(r)),
    ] = fx.as_slice()
    else {
        panic!("{fx:?}")
    };
    assert_eq!(msg, "log viewer \"stern\" not found in PATH");
    assert_eq!(r.opts.path, "team/api");
}
