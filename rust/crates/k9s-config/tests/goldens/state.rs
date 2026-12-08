//! Domaine `config-state` : l'état par contexte écrit pendant une session (ticket 18, ADR-031).
//!
//! Le port tourne comme le binaire : état par contexte écrit, `config.yaml` global en lecture
//! seule (`with_global_writes(false)`). Le corpus fournit toujours `config.yaml`, donc Go ne
//! l'écrit pas non plus. Exception listée (ADR-018) : les copies `<fichier>.bak` n'existent pas
//! en Go ; elles sont retirées de l'arbre comparé et vérifiées à part (contenu d'avant la
//! session, ou absentes si le fichier n'existait pas).

use std::sync::Arc;

use k9s_config::config::{Config, ConfigError, KubeFlags, Runtime};
use k9s_config::context::Backups;
use k9s_config::paths::Locations;
use serde_json::{Map, Value, json};

use crate::common::{FakeKube, Report, Sandbox, golden, repo_dir, without_bak};

fn step(cfg: &mut Config, root: &str, st: &Value) -> Result<(), ConfigError> {
    let arg = st["arg"].as_str().unwrap_or_default();
    match st["op"].as_str().unwrap() {
        "ns" => cfg.set_active_namespace(arg),
        "view" => {
            cfg.set_active_view(arg);
            Ok(())
        }
        "save" => cfg.save(true),
        "switch" => {
            cfg.save(true)?;
            cfg.reset();
            cfg.activate_context(arg)?;
            cfg.save(true)
        }
        "write" => {
            let p = std::path::Path::new(root).join(arg);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, st["content"].as_str().unwrap()).unwrap();
            Ok(())
        }
        op => panic!("étape inconnue {op}"),
    }
}

/// Les fichiers sous `dir`, chemin relatif → contenu (`readTree` de l'oracle), sans les `.bak`.
fn snapshot(dir: &str) -> Value {
    let mut out = Map::new();
    for e in walkdir::WalkDir::new(dir).min_depth(1) {
        let e = e.unwrap();
        let rel = e.path().strip_prefix(dir).unwrap().to_string_lossy();
        if e.file_type().is_dir() || rel.ends_with(Backups::SUFFIX) {
            continue;
        }
        let content = std::fs::read_to_string(e.path()).unwrap();
        out.insert(rel.into_owned(), Value::String(content));
    }
    Value::Object(out)
}

#[test]
fn state() {
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(repo_dir().join("rust/oracle/corpus/config/state.json")).unwrap(),
    )
    .unwrap();
    let mut r = Report::default();
    for (want, input) in golden("config-state", "cases.json")
        .as_array()
        .unwrap()
        .iter()
        .zip(corpus.as_array().unwrap())
    {
        let name = want["name"].as_str().unwrap();
        assert_eq!(want["name"], input["name"]);
        let sb = Sandbox::new(&json!({
            "XDG_CONFIG_HOME": "$ROOT/xdg-config",
            "XDG_DATA_HOME": "$ROOT/xdg-data",
            "XDG_STATE_HOME": "$ROOT/xdg-state",
        }));
        let s = |p: &str| sb.scrub(p);
        sb.write_corpus_files(&input["files"]);
        let loc = Locations::resolve(&sb.env);
        loc.ensure().unwrap();
        let rt = Runtime {
            locations: Arc::new(loc.clone()),
            env: Arc::new(sb.env.clone()),
            validator: Arc::new(k9s_config::schema::Validator::new().unwrap()),
            kube: Arc::new(FakeKube::from_case(input)),
            conn: None,
            write: true,
        };
        let mut cfg = Config::new(rt).with_global_writes(false);
        let err = |e: Result<(), ConfigError>| {
            json!(e.err().map(|e| s(&e.to_string())).unwrap_or_default())
        };
        let mut got = Map::new();
        got.insert("loadError".into(), err(cfg.load(&loc.config_file, false)));
        let mut kf = KubeFlags {
            context: input["current"].as_str().map(str::to_owned),
            ..KubeFlags::default()
        };
        got.insert("refineError".into(), err(cfg.refine(Some(&mut kf), None)));
        got.insert("bootSaveError".into(), err(cfg.save(false)));
        let data = format!("{}/xdg-data", sb.root);
        let mut errs = Vec::new();
        let mut snaps = Vec::new();
        for st in input["steps"].as_array().unwrap() {
            errs.push(err(step(&mut cfg, &sb.root, st)));
            snaps.push(snapshot(&data));
        }
        got.insert("stepErrors".into(), Value::Array(errs));
        got.insert("snapshots".into(), Value::Array(snaps));
        let fav = cfg.fav_namespaces();
        got.insert(
            "state".into(),
            json!({
                "activeContextName": cfg.k9s.active_context_name(),
                "activeNamespace": cfg.active_namespace(),
                "activeView": cfg.active_view(),
                "favNamespaces": if cfg.current_context().is_ok() { json!(fav) } else { Value::Null },
            }),
        );
        let tree = sb.tree();
        let files = sb.files();
        got.insert("tree".into(), without_bak(&tree));
        got.insert("files".into(), without_bak(&files));

        for (k, g) in &got {
            r.check(&format!("{name} {k}"), &want[k], g);
        }

        // Les `.bak` : chaque cas sauve ses contextes, donc un par fichier d'état du corpus,
        // avec son contenu d'origine (même après une écriture externe en cours de session).
        let corpus_files = input["files"].as_object().unwrap();
        let baks: Map<String, Value> = files
            .as_object()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.ends_with(Backups::SUFFIX))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut want_baks = Map::new();
        for (k, v) in corpus_files {
            if k.contains("/clusters/") {
                want_baks.insert(format!("{k}{}", Backups::SUFFIX), v.clone());
            }
        }
        r.check(
            &format!("{name} .bak"),
            &Value::Object(want_baks),
            &Value::Object(baks),
        );
        let tmp: Vec<&String> = tree
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| k.ends_with(".tmp"))
            .collect();
        r.check(&format!("{name} tmp"), &json!([]), &json!(tmp));
    }
    r.finish("config-state");
}
