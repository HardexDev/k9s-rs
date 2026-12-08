//! Goldens `yaml` produits par l'oracle Go (ADR-018) : `go run ./rust/oracle -out rust/goldens yaml`.
//!
//! Chaque objet du corpus est rendu avec et sans `managedFields` ; les erreurs sont comparées mot
//! pour mot.

use std::path::PathBuf;

use k9s_render::to_yaml;
use serde_json::Value;

fn golden() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../goldens/yaml/objects.json");
    let raw = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn text(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn yaml_comme_go() {
    let g = golden();
    let cases = g["cases"].as_array().expect("cases");
    assert!(cases.len() >= 10, "corpus trop court");
    for c in cases {
        let name = text(c, "name");
        let obj = &c["object"];
        let err = text(c, "error");
        let got = (to_yaml(obj, false), to_yaml(obj, true));
        if err.is_empty() {
            assert_eq!(
                got.0.as_deref(),
                Ok(text(c, "yaml").as_str()),
                "{name} (sans managed)"
            );
            assert_eq!(
                got.1.as_deref(),
                Ok(text(c, "managed").as_str()),
                "{name} (managed)"
            );
        } else {
            let e = got.0.err().or(got.1.err());
            assert_eq!(e.as_deref(), Some(err.as_str()), "{name} (erreur)");
        }
    }
}
