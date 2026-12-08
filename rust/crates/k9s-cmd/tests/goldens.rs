//! Goldens `cmd`, `env` et `labels` produits par l'oracle Go (ADR-018).
//!
//! Les messages d'erreur du parseur de sélecteurs sont comparés mot pour mot : le port reproduit
//! les textes d'apimachinery, y compris ceux de la validation des clés et valeurs.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use k9s_cmd::{Env, Interpreter, labels::Selector, suggest_sub_command, to_labels};
use serde_json::{Value, json};

fn golden(path: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../goldens")
        .join(path);
    let raw = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn opt(v: Option<&str>) -> Value {
    json!({ "v": v.unwrap_or(""), "ok": v.is_some() })
}

/// Le miroir de `stateOf` dans `rust/oracle/cmd.go`.
fn state(p: &Interpreter) -> Value {
    let (sub, verb) = p.rbac_args().unwrap_or_default();
    let (xcmd, xns) = p.xray_args().unwrap_or_default();
    let labels = match p.labels_selector() {
        Ok(s) => json!({ "selector": s.to_string(), "error": "" }),
        Err(e) => json!({ "selector": "", "error": e.to_string() }),
    };
    json!({
        "cmd": p.cmd(),
        "args": p.args(),
        "line": p.line(),
        "isBlank": p.is_blank(),
        "hasNS": p.has_ns(),
        "ns": opt(p.ns_arg()),
        "filter": opt(p.filter_arg()),
        "fuzzy": opt(p.fuzzy_arg()),
        "hasContext": opt(p.has_context()),
        "context": opt(p.context_arg()),
        "dir": opt(p.dir_arg()),
        "cow": opt(p.cow_arg()),
        "rbac": [sub, verb, p.rbac_args().is_some()],
        "xray": [xcmd, xns, p.xray_args().is_some()],
        "labels": labels,
        "is": {
            "cow": p.is_cow_cmd(), "help": p.is_help_cmd(), "bail": p.is_bail_cmd(),
            "alias": p.is_alias_cmd(), "xray": p.is_xray_cmd(), "context": p.is_context_cmd(),
            "namespace": p.is_namespace_cmd(), "dir": p.is_dir_cmd(), "rbac": p.is_rbac_cmd(),
        },
        "aliases": p.aliases(),
    })
}

fn s(v: &Value) -> &str {
    v.as_str().expect("chaîne attendue")
}

/// Compte les écarts au lieu de s'arrêter au premier, pour voir l'ampleur d'un problème.
#[derive(Default)]
struct Report(Vec<String>);

impl Report {
    fn check(&mut self, what: impl std::fmt::Display, got: &Value, want: &Value) {
        if got != want {
            self.0
                .push(format!("{what}\n  obtenu : {got}\n  attendu: {want}"));
        }
    }

    fn finish(self, total: usize) {
        assert!(
            self.0.is_empty(),
            "{}/{total} écarts :\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

#[test]
fn cmd_lines() {
    let cases = golden("cmd/lines.json");
    let mut r = Report::default();
    let cases = cases.as_array().expect("tableau");
    for c in cases {
        let line = s(&c["line"]);
        r.check(
            format!("{line:?}"),
            &state(&Interpreter::new(line)),
            &c["state"],
        );
        for (ns, want) in c["switchNS"].as_object().expect("objet") {
            let mut p = Interpreter::new(line);
            p.switch_ns(ns);
            r.check(format!("{line:?} switch_ns({ns:?})"), &state(&p), want);
        }
        let mut p = Interpreter::new(line);
        p.clear_ns();
        r.check(format!("{line:?} clear_ns"), &state(&p), &c["clearNS"]);
    }
    r.finish(cases.len());
}

#[test]
fn cmd_merges_and_amends() {
    let mut r = Report::default();
    let mut total = 0;
    for (file, amend) in [("cmd/merges.json", false), ("cmd/amends.json", true)] {
        let cases = golden(file);
        for c in cases.as_array().expect("tableau") {
            total += 1;
            let (a, b) = (s(&c["a"]), s(&c["b"]));
            let mut p = Interpreter::new(a);
            let q = Interpreter::new(b);
            if amend {
                p.amend(&q)
            } else {
                p.merge(&q)
            }
            r.check(format!("{file} {a:?} + {b:?}"), &state(&p), &c["state"]);
        }
    }
    r.finish(total);
}

#[test]
fn cmd_resets() {
    let cases = golden("cmd/resets.json");
    let mut r = Report::default();
    let cases = cases.as_array().expect("tableau");
    for c in cases {
        let (line, new_line, alias) = (s(&c["line"]), s(&c["newLine"]), s(&c["alias"]));
        let mut p = Interpreter::with_aliases(line, vec!["init-alias".to_owned()]);
        p.reset(new_line, alias);
        r.check(
            format!("{line:?} reset({new_line:?}, {alias:?})"),
            &state(&p),
            &c["state"],
        );
    }
    r.finish(cases.len());
}

#[test]
fn cmd_suggests() {
    let g = golden("cmd/suggests.json");
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .expect("tableau")
            .iter()
            .map(|x| s(x).to_owned())
            .collect()
    };
    let namespaces: BTreeSet<String> = strings(&g["namespaces"]).into_iter().collect();
    let contexts = strings(&g["contexts"]);
    let mut r = Report::default();
    let cases = g["cases"].as_array().expect("tableau");
    for c in cases {
        let command = s(&c["command"]);
        r.check(
            format!("{command:?}"),
            &json!(suggest_sub_command(command, &namespaces, &contexts)),
            &c["suggestions"],
        );
    }
    r.finish(cases.len());
}

#[test]
fn cmd_to_labels() {
    let cases = golden("cmd/tolabels.json");
    let mut r = Report::default();
    let cases = cases.as_array().expect("tableau");
    for c in cases {
        let input = s(&c["in"]);
        r.check(format!("{input:?}"), &json!(to_labels(input)), &c["out"]);
    }
    r.finish(cases.len());
}

#[test]
fn env_substitute() {
    let g = golden("env/substitute.json");
    let env: BTreeMap<String, String> = serde_json::from_value(g["env"].clone()).expect("env");
    let env = Env(env);
    let mut r = Report::default();
    let cases = g["cases"].as_array().expect("tableau");
    for c in cases {
        let arg = s(&c["arg"]);
        // `Substitute` de Go n'échoue jamais : le golden doit le confirmer.
        r.check(format!("{arg:?} (erreur)"), &c["error"], &json!(""));
        r.check(format!("{arg:?}"), &json!(env.substitute(arg)), &c["out"]);
    }
    r.finish(cases.len());
}

#[test]
fn labels_parse_and_match() {
    let g = golden("labels/parse.json");
    let sets: Vec<BTreeMap<String, String>> =
        serde_json::from_value(g["sets"].clone()).expect("sets");
    let mut r = Report::default();
    let cases = g["cases"].as_array().expect("tableau");
    for c in cases {
        let input = s(&c["in"]);
        let got = match Selector::parse(input) {
            Ok(sel) => json!({
                "string": sel.to_string(),
                "error": "",
                "matches": sets.iter().map(|ls| sel.matches(ls)).collect::<Vec<_>>(),
            }),
            Err(e) => json!({ "string": "", "error": e.to_string(), "matches": [] }),
        };
        let want = json!({ "string": c["string"], "error": c["error"], "matches": c["matches"] });
        r.check(format!("{input:?}"), &got, &want);
    }
    r.finish(cases.len());
}
