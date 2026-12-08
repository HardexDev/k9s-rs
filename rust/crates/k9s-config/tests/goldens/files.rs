//! Domaines `config-hotkeys`, `config-views` et `config-jumps`.

use k9s_config::hotkey::HotKeys;
use k9s_config::jumps::{CustomJumps, JumpRule};
use k9s_config::paths::Locations;
use k9s_config::views::{CustomView, ViewSetting};
use k9s_config::yaml;
use serde_json::{Map, Value, json};

use crate::common::{Report, Sandbox, golden, repo_dir, validator};

fn corpus(name: &str) -> Vec<Value> {
    let v: Value = serde_json::from_slice(
        &std::fs::read(repo_dir().join(format!("rust/oracle/corpus/config/{name}.json"))).unwrap(),
    )
    .unwrap();
    v.as_array().unwrap().clone()
}

#[test]
fn hotkeys() {
    let mut r = Report::default();
    let want = golden("config-hotkeys", "cases.json");
    for (w, input) in want.as_array().unwrap().iter().zip(corpus("hotkeys")) {
        let name = w["name"].as_str().unwrap();
        assert_eq!(w["name"], input["name"]);
        let sb = Sandbox::new(&json!({"K9S_CONFIG_DIR": "$ROOT/cfg"}));
        sb.write_corpus_files(&input["files"]);
        let loc = Locations::resolve(&sb.env);
        let mut h = HotKeys::new();
        let err = h
            .load(
                &loc.hotkeys_file,
                &format!("{}/ctx/hotkeys.yaml", sb.root),
                validator(),
            )
            .is_err();
        r.check(
            name,
            &json!({"error": w["error"], "hotkeys": w["hotkeys"]}),
            &json!({"error": err, "hotkeys": yaml::canonical(&h).unwrap()}),
        );
    }
    r.finish("config-hotkeys");
}

fn vs_info(vs: &ViewSetting) -> Value {
    let (name, asc, err) = match vs.sort_col() {
        Ok((n, a)) => (n.to_owned(), a, String::new()),
        Err(e) => (String::new(), false, e),
    };
    json!({
        "hasCols": vs.has_cols(), "isBlank": vs.is_blank(),
        "sortName": name, "sortAsc": asc, "sortError": err,
    })
}

fn call(cmd: &str, vs: Option<&ViewSetting>) -> Value {
    json!({
        "listener": cmd,
        "settings": vs.map(|v| yaml::canonical(v).unwrap()),
    })
}

#[test]
fn views() {
    let mut r = Report::default();
    let want = golden("config-views", "cases.json");
    let dir = tempfile::tempdir().unwrap();
    for (w, input) in want.as_array().unwrap().iter().zip(corpus("views")) {
        let name = w["name"].as_str().unwrap();
        assert_eq!(w["name"], input["name"]);
        let path = dir.path().join(format!("{name}.yaml"));
        if let Some(f) = input["file"].as_str() {
            let content = match f.strip_prefix("@repo:") {
                Some(p) => std::fs::read_to_string(repo_dir().join(p)).unwrap(),
                None => f.to_owned(),
            };
            std::fs::write(&path, content).unwrap();
        }
        let mut v = CustomView::new();
        let err = v.load(path.to_str().unwrap(), validator()).is_err();
        r.check(&format!("{name} error"), &w["error"], &json!(err));
        r.check(
            &format!("{name} views"),
            &w["views"],
            &yaml::canonical(&v).unwrap(),
        );
        let info: Map<String, Value> = v
            .views
            .iter()
            .map(|(k, vs)| (k.clone(), vs_info(vs)))
            .collect();
        r.check(&format!("{name} info"), &w["info"], &Value::Object(info));

        let mut queries = Vec::new();
        for q in input["queries"].as_array().into_iter().flatten() {
            let (gvr, ns) = (q[0].as_str().unwrap(), q[1].as_str().unwrap());
            let listeners = [(gvr.to_owned(), ns.to_owned())];
            let calls: Vec<Value> = v
                .fire_target(&listeners)
                .map(|(c, vs)| call(c, vs.as_ref()))
                .into_iter()
                .collect();
            queries.push(json!({"gvr": gvr, "ns": ns, "calls": calls}));
        }
        r.check(&format!("{name} queries"), &w["queries"], &json!(queries));

        let mut listeners: Vec<(String, String)> = Vec::new();
        let mut calls = Vec::new();
        for l in input["listeners"].as_array().into_iter().flatten() {
            let (cmd, ns) = (l[0].as_str().unwrap(), l[1].as_str().unwrap());
            listeners.retain(|(c, _)| c != cmd);
            listeners.push((cmd.to_owned(), ns.to_owned()));
            if let Some((c, vs)) = v.fire_target(&listeners) {
                calls.push(call(c, vs.as_ref()));
            }
        }
        r.check(
            &format!("{name} listenerCalls"),
            &w["listenerCalls"],
            &json!(calls),
        );
    }
    r.finish("config-views");
}

#[test]
fn jumps() {
    let mut r = Report::default();
    let want = golden("config-jumps", "cases.json");
    let dir = tempfile::tempdir().unwrap();
    for (w, input) in want.as_array().unwrap().iter().zip(corpus("jumps")) {
        let name = w["name"].as_str().unwrap();
        assert_eq!(w["name"], input["name"]);
        let path = dir.path().join(format!("{name}.yaml"));
        if let Some(f) = input["file"].as_str() {
            std::fs::write(&path, f).unwrap();
        }
        let mut j = CustomJumps::new();
        j.jumps.insert(
            "pre/v1/existing".into(),
            JumpRule {
                target_gvr: "v1/pods".into(),
                label_selector: "a=b".into(),
                ..JumpRule::default()
            },
        );
        let err = j.load(path.to_str().unwrap(), validator()).is_err();
        let mut rules = Vec::new();
        for g in input["rules"].as_array().into_iter().flatten() {
            let g = g.as_str().unwrap();
            let mut e = json!({"gvr": g, "found": false});
            if let Some(rule) = j.get_rule(g) {
                e["found"] = json!(true);
                e["rule"] = yaml::canonical(rule).unwrap();
                e["validate"] = json!(
                    rule.validate_rule()
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default()
                );
            }
            rules.push(e);
        }
        r.check(
            name,
            &json!({"error": w["error"], "jumps": w["jumps"], "rules": w["rules"]}),
            &json!({"error": err, "jumps": yaml::canonical(&j.jumps).unwrap(), "rules": rules}),
        );
    }
    r.finish("config-jumps");
}
