//! Domaine `config-schemas` : validité et chemins des erreurs de schéma (ADR-018 : les messages
//! de gojsonschema ne sont pas comparés).

use k9s_config::schema::{SchemaKind, ValidationError, Validator};
use k9s_config::yaml::YamlError;
use serde_json::{Value, json};

use crate::common::{Report, golden, repo_dir};

fn kind(name: &str) -> Option<SchemaKind> {
    SchemaKind::ALL.into_iter().find(|k| k.file_name() == name)
}

fn sorted(mut pp: Vec<Vec<String>>) -> Vec<Vec<String>> {
    pp.sort();
    pp.dedup();
    pp
}

/// Écarts connus de chemins entre gojsonschema et la crate `jsonschema` (validité identique).
const PATH_EXCEPTIONS: &[(&str, &str)] = &[(
    "ctx-proxy-bad",
    "oneOf : gojsonschema ajoute les erreurs de la branche la plus proche \
     (k9s.proxy.address), la crate jsonschema seulement l'échec du oneOf (k9s.proxy)",
)];

#[test]
fn schema_validation() {
    let v = Validator::new().unwrap();
    let mut r = Report::default();
    let mut paths = Report::default();
    for c in golden("config-schemas", "cases.json").as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let bb = match c["file"].as_str() {
            Some(f) => std::fs::read(repo_dir().join(f)).unwrap(),
            None => c["yaml"].as_str().unwrap().as_bytes().to_vec(),
        };
        let k = c["kind"].as_str().unwrap();
        let (res, chosen) = if k == "plugins" {
            match v.validate_plugins(&bb) {
                Ok(k) => (Ok(()), Some(k.file_name())),
                Err(e) => (Err(e), None),
            }
        } else {
            (v.validate(kind(k).unwrap(), &bb), None)
        };
        let got = json!({
            "valid": res.is_ok(),
            "chosen": chosen,
            "yamlError": matches!(&res, Err(ValidationError::Yaml(YamlError::Syntax(m))) if !m.starts_with("json:")),
        });
        let want = json!({
            "valid": c["valid"],
            "chosen": c.get("chosen").cloned().unwrap_or(Value::Null),
            "yamlError": c["yamlError"],
        });
        r.check(name, &want, &got);

        let want_paths: Vec<Vec<String>> = serde_json::from_value(c["paths"].clone()).unwrap();
        let got_paths = res.err().map(|e| e.paths()).unwrap_or_default();
        if PATH_EXCEPTIONS.iter().any(|(n, _)| *n == name) {
            continue;
        }
        paths.check(
            &format!("{name} (chemins)"),
            &json!(sorted(want_paths)),
            &json!(sorted(got_paths)),
        );
    }
    r.finish("config-schemas");
    paths.finish("config-schemas (chemins)");
}

/// Les schémas embarqués sont identiques à ceux du Go.
#[test]
fn schemas_match_go() {
    for k in SchemaKind::ALL {
        let go = std::fs::read_to_string(
            repo_dir()
                .join("internal/config/json/schemas")
                .join(k.file_name()),
        )
        .unwrap();
        assert_eq!(go, k.source(), "{}", k.file_name());
    }
}

/// Les modèles embarqués sont identiques à ceux du Go.
#[test]
fn templates_match_go() {
    use k9s_config::paths::{ALIASES_TPL, BENCHMARKS_TPL, HOTKEYS_TPL, STOCK_SKIN_TPL};
    for (f, tpl) in [
        ("aliases.yaml", ALIASES_TPL),
        ("hotkeys.yaml", HOTKEYS_TPL),
        ("benchmarks.yaml", BENCHMARKS_TPL),
        ("stock-skin.yaml", STOCK_SKIN_TPL),
    ] {
        let go = std::fs::read(repo_dir().join("internal/config/templates").join(f)).unwrap();
        assert_eq!(go, tpl, "{f}");
    }
}
