//! Goldens `jsonpath` produits par l'oracle Go (ADR-018, ADR-032).
//!
//! Chaque cas compare l'arbre du parser (les `String()` des nœuds de client-go), puis l'évaluation en
//! mode strict, en mode `allowMissingKeys` et parfois en sortie JSON : sortie d'`Execute`, erreur mot
//! pour mot, et chaque valeur de `FindResults` sous trois formes (type Go, `json.Marshal`, `%v`).
//!
//! Exceptions :
//! - une panique de Go (`reflect: call of … on zero Value`) devient une erreur du port, marquée
//!   `is_panic`, avec le même texte ;
//! - un cas `unordered` (parcours d'une map, dans un ordre aléatoire en Go) compare ses résultats
//!   triés et pas sa sortie ;
//! - les cas de [`INVALID_UTF8`] comparent la forme JSON des résultats après décodage.

use std::path::PathBuf;

use k9s_jsonpath::{Item, JsonPath, Node, parse, relaxed_expression};
use serde_json::Value;

fn golden(name: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../goldens/jsonpath")
        .join(name);
    let raw = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Un `\xff` entre guillemets donne en Go un octet seul, que `json.Marshal` écrit `"�"` ; le
/// port, en UTF-8, a déjà U+FFFD et l'écrit tel quel. Les deux JSON décodent la même chaîne.
const INVALID_UTF8: &[&str] = &[r#"{"\xff"}"#];

/// Remplace la forme JSON de chaque résultat par sa forme décodée puis réécrite par serde_json.
fn decoded(rr: Groups) -> Groups {
    let norm = |j: &str| {
        serde_json::from_str::<Value>(j).map_or_else(|_| j.to_string(), |v| v.to_string())
    };
    rr.into_iter()
        .map(|g| {
            g.into_iter()
                .map(|mut t| {
                    t[1] = norm(&t[1]);
                    t
                })
                .collect()
        })
        .collect()
}

fn s(v: &Value) -> &str {
    v.as_str().expect("chaîne attendue")
}

/// Le miroir de `jpTree` dans `rust/oracle/jsonpath.go` (et de `collectNode` de client-go).
fn tree(acc: &mut Vec<String>, n: &Node) {
    acc.push(n.to_string());
    match n {
        Node::List(nodes) => nodes.iter().for_each(|c| tree(acc, c)),
        Node::Filter { left, right, .. } => {
            tree(acc, left);
            tree(acc, right);
        }
        Node::Union(lists) => lists.iter().for_each(|c| tree(acc, c)),
        _ => {}
    }
}

/// Le miroir de `jpValue` : [type Go, json.Marshal, fmt %v].
fn triple(it: &Item<'_>) -> Vec<String> {
    if matches!(it, Item::Invalid) {
        return vec!["invalid".into(), String::new(), String::new()];
    }
    let json = it.to_json().expect("valeur valide");
    vec![it.go_type().to_string(), json, it.to_string()]
}

type Groups = Vec<Vec<Vec<String>>>;

/// Le miroir de `jpSorted`.
fn sorted(mut rr: Groups) -> Groups {
    let key = |v: &Vec<String>| v.join("\x00");
    for g in &mut rr {
        g.sort_by_key(key);
    }
    rr.sort_by_key(|g| g.iter().map(key).collect::<Vec<_>>().join("\x01"));
    rr
}

fn groups(v: &Value) -> Groups {
    serde_json::from_value(v.clone()).expect("résultats")
}

/// Évalue comme `jpRun` et renvoie l'écart avec le golden, s'il y en a un.
fn check(
    tpl: &str,
    data: &Value,
    allow_missing: bool,
    json_out: bool,
    want: &Value,
) -> Option<String> {
    let mut jp = JsonPath::new("column0").allow_missing_keys(allow_missing);
    jp.enable_json_output(json_out);
    let _ = jp.parse(tpl);
    let unordered = want["unordered"].as_bool().unwrap_or(false);
    let (want_err, want_panic) = (s(&want["error"]), s(&want["panic"]));

    // Comme jpRun : une panique efface tout, une erreur d'impression garde les résultats.
    let (mut out, mut err, mut panic, mut got) =
        (String::new(), String::new(), String::new(), Groups::new());
    match jp.find_results(data) {
        Err(e) if e.is_panic() => panic = e.to_string(),
        Err(e) => err = e.to_string(),
        Ok(rr) => {
            got = rr.iter().map(|g| g.iter().map(triple).collect()).collect();
            let mut buf = String::new();
            match rr.iter().try_for_each(|g| jp.print_results(&mut buf, g)) {
                Ok(()) => out = buf,
                Err(e) if e.is_panic() => {
                    got.clear();
                    panic = e.to_string();
                }
                Err(e) => err = e.to_string(),
            }
        }
    }
    let mut want_rr = groups(&want["results"]);
    if unordered {
        got = sorted(got);
        want_rr = sorted(want_rr);
        out.clear();
    }
    if INVALID_UTF8.contains(&tpl) {
        got = decoded(got);
        want_rr = decoded(want_rr);
    }
    let mut diffs = Vec::new();
    if panic != want_panic {
        diffs.push(format!("panique {panic:?} au lieu de {want_panic:?}"));
    }
    if err != want_err {
        diffs.push(format!("erreur {err:?} au lieu de {want_err:?}"));
    }
    if out != s(&want["output"]) {
        diffs.push(format!(
            "sortie {out:?} au lieu de {:?}",
            s(&want["output"])
        ));
    }
    if got != want_rr {
        diffs.push(format!("résultats {got:?} au lieu de {want_rr:?}"));
    }
    (!diffs.is_empty()).then(|| diffs.join(" ; "))
}

#[test]
fn eval_golden() {
    let g = golden("eval.json");
    let objects = &g["objects"];
    let cases = g["cases"].as_array().expect("cases");
    assert!(cases.len() > 500, "corpus trop petit : {}", cases.len());
    let mut failures = Vec::new();
    for c in cases {
        let tpl = s(&c["template"]);
        let data = &objects[s(&c["object"])];
        let label = format!("{} {tpl:?}", s(&c["object"]));

        match parse(tpl) {
            Ok(root) => {
                let mut got = Vec::new();
                root.iter().for_each(|n| tree(&mut got, n));
                let want: Vec<String> = serde_json::from_value(c["tree"].clone()).expect("tree");
                if !s(&c["parseError"]).is_empty() {
                    failures.push(format!(
                        "{label}: parse ok au lieu de {:?}",
                        s(&c["parseError"])
                    ));
                } else if got != want {
                    failures.push(format!("{label}: arbre {got:?} au lieu de {want:?}"));
                }
            }
            Err(e) => {
                if e.to_string() != s(&c["parseError"]) {
                    failures.push(format!(
                        "{label}: parse {:?} au lieu de {:?}",
                        e.to_string(),
                        s(&c["parseError"])
                    ));
                }
            }
        }
        for (mode, missing, json_out) in [
            ("strict", false, false),
            ("missing", true, false),
            ("json", true, true),
        ] {
            if c[mode].is_null() {
                continue;
            }
            if let Some(d) = check(tpl, data, missing, json_out, &c[mode]) {
                failures.push(format!("{label} [{mode}]: {d}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} écarts sur {} cas :\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

#[test]
fn relaxed_golden() {
    let g = golden("relaxed.json");
    let mut failures = Vec::new();
    for c in g["cases"].as_array().expect("cases") {
        let (out, err) = match relaxed_expression(s(&c["in"])) {
            Ok(o) => (o, String::new()),
            Err(e) => (String::new(), e.to_string()),
        };
        if out != s(&c["out"]) || err != s(&c["error"]) {
            failures.push(format!(
                "{:?}: ({out:?}, {err:?}) au lieu de ({:?}, {:?})",
                c["in"], c["out"], c["error"]
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// L'usage de `render/cust_cols.go` : un parser par colonne, une erreur de parse ignorée puis
/// signalée par `FindResults`.
#[test]
fn cust_cols_usage() {
    let pod: Value = serde_json::json!({"metadata": {"name": "nginx", "labels": {"app.kubernetes.io/name": "web"}}});
    let spec = relaxed_expression(r".metadata.labels.app\.kubernetes\.io/name").expect("relaxed");
    let mut jp = JsonPath::new("column0").allow_missing_keys(true);
    jp.parse(&spec).expect("parse");
    let rr = jp.find_results(&pod).expect("résultats");
    assert_eq!(rr.len(), 1);
    assert_eq!(rr[0][0].as_str(), Some("web"));
    assert_eq!(rr[0][0].to_string(), "web");

    let mut bad = JsonPath::new("column1").allow_missing_keys(true);
    assert!(bad.parse("{.a[}").is_err());
    let err = bad.find_results(&pod).expect_err("template incomplet");
    assert_eq!(
        err.to_string(),
        "column1 is an incomplete jsonpath template"
    );
}
