//! Domaine `config-plugins` : chargement des plugins (fichiers global, contexte, dossiers XDG).

use k9s_config::paths::Locations;
use k9s_config::plugin::{PluginError, Plugins};
use k9s_config::yaml;
use serde_json::{Map, Value, json};

use crate::common::{Report, Sandbox, golden, repo_dir, validator};

fn leaves(e: &PluginError, s: &dyn Fn(&str) -> String, out: &mut Vec<Value>) {
    match e {
        PluginError::Joined(ee) => ee.iter().for_each(|e| leaves(e, s, out)),
        PluginError::Io(_) => out.push(json!({"kind": "io"})),
        PluginError::Schema { path, .. } => out.push(json!({
            "kind": "schema",
            "head": s(&format!("plugin validation failed for {path}")),
        })),
        PluginError::Yaml { path, .. } => out.push(json!({
            "kind": "yaml",
            "head": s(&format!("plugin unmarshal failed for {path}")),
        })),
        PluginError::Invalid { name, path, reason } => out.push(json!({
            "kind": "invalid",
            "head": s(&match name {
                Some(n) => format!("plugin {n:?} validation failed for {path}"),
                None => format!("plugin validation failed for {path}"),
            }),
            "reason": reason,
            "message": s(&e.to_string()),
        })),
    }
}

/// Champs comparés d'une erreur Go : le message n'est comparé que pour nos propres erreurs.
fn want_leaf(v: &Value) -> Value {
    let mut o = v.as_object().unwrap().clone();
    if o["kind"] != "invalid" {
        o.remove("message");
    }
    Value::Object(o)
}

#[test]
fn plugins() {
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(repo_dir().join("rust/oracle/corpus/config/plugins.json")).unwrap(),
    )
    .unwrap();
    let mut r = Report::default();
    for (want, input) in golden("config-plugins", "cases.json")
        .as_array()
        .unwrap()
        .iter()
        .zip(corpus.as_array().unwrap())
    {
        let name = want["name"].as_str().unwrap();
        assert_eq!(want["name"], input["name"]);
        let mut env = json!({"K9S_CONFIG_DIR": "$ROOT/cfg", "XDG_DATA_HOME": "$ROOT/xdg-data"});
        if let Some(o) = input["env"].as_object() {
            for (k, v) in o {
                env[k] = v.clone();
            }
        }
        let sb = Sandbox::new(&env);
        let s = |p: &str| sb.scrub(p);
        sb.write_corpus_files(&input["files"]);
        if let Some(o) = input["symlinks"].as_object() {
            for (link, target) in o {
                let p = format!("{}/{link}", sb.root);
                std::fs::create_dir_all(std::path::Path::new(&p).parent().unwrap()).unwrap();
                let t = target.as_str().unwrap().replace("$ROOT", &sb.root);
                std::os::unix::fs::symlink(t, &p).unwrap();
            }
        }
        let loc = Locations::resolve(&sb.env);
        loc.ensure().unwrap();
        let mut pp = Plugins::new();
        let ctx = format!("{}/{}", sb.root, input["context"].as_str().unwrap());
        let load_extra = input["loadExtra"].as_bool().unwrap_or(false);
        let mut errs = Vec::new();
        if let Err(e) = pp.load(&ctx, load_extra, &loc, validator()) {
            leaves(&e, &s, &mut errs);
        }
        let want_errs: Vec<Value> = want["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(want_leaf)
            .collect();
        r.check(&format!("{name} errors"), &json!(want_errs), &json!(errs));
        r.check(
            &format!("{name} plugins"),
            &want["plugins"],
            &yaml::canonical(&pp).unwrap(),
        );
        let mut info = Map::new();
        for (k, p) in &pp.plugins {
            info.insert(
                k.clone(),
                json!({"string": p.to_string(), "shouldConfirm": p.should_confirm()}),
            );
        }
        r.check(&format!("{name} info"), &want["info"], &Value::Object(info));
    }
    r.finish("config-plugins");
}
