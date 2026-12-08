//! Domaine `config-aliases` : chargement des alias et résolution des commandes.

use k9s_config::alias::Aliases;
use k9s_config::paths::Locations;
use k9s_config::yaml;
use serde_json::{Map, Value, json};

use crate::common::{Report, Sandbox, golden, repo_dir, validator};

/// Pseudo-ressources réservées de `client.reservedGVRs` (copie pour le test : `GVR.IsK8sRes` vit
/// dans `k9s-kube`).
const RESERVED: &[&str] = &[
    "cpu",
    "memory",
    "workloads",
    "containers",
    "contexts",
    "references",
    "pulses",
    "scans",
    "dirs",
    "portforwards",
    "screendumps",
    "benchmarks",
    "aliases",
    "xrays",
    "help",
    "quit",
    "helm",
    "helm-history",
    "rbac",
    "policy",
    "users",
    "groups",
];

fn is_k8s_res(raw: &str) -> bool {
    (!raw.contains(' ') && raw.contains('/') && !raw.contains(" /")) || RESERVED.contains(&raw)
}

#[test]
fn aliases() {
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(repo_dir().join("rust/oracle/corpus/config/aliases.json")).unwrap(),
    )
    .unwrap();
    let mut r = Report::default();
    for (want, input) in golden("config-aliases", "cases.json")
        .as_array()
        .unwrap()
        .iter()
        .zip(corpus.as_array().unwrap())
    {
        let name = want["name"].as_str().unwrap();
        assert_eq!(want["name"], input["name"]);
        let sb = Sandbox::new(&json!({"K9S_CONFIG_DIR": "$ROOT/cfg"}));
        sb.write_corpus_files(&input["files"]);
        let loc = Locations::resolve(&sb.env);
        loc.ensure().unwrap();
        let mut a = Aliases::new();
        let err = a
            .load(&format!("{}/ctx/aliases.yaml", sb.root), &loc, validator())
            .is_err();
        r.check(&format!("{name} error"), &want["error"], &json!(err));
        r.check(
            &format!("{name} aliases"),
            &want["aliases"],
            &yaml::canonical(&a).unwrap(),
        );
        let mut res = Vec::new();
        for line in input["resolve"].as_array().into_iter().flatten() {
            let line = line.as_str().unwrap();
            let mut p = k9s_cmd::Interpreter::new(line);
            let gvr = a.resolve(&mut p, is_k8s_res);
            res.push(json!({
                "in": line,
                "ok": gvr.is_some(),
                "gvr": gvr,
                "line": p.line(),
                "cmd": p.cmd(),
            }));
        }
        r.check(&format!("{name} resolve"), &want["resolve"], &json!(res));
        let mut af = Map::new();
        for g in input["aliasesFor"].as_array().into_iter().flatten() {
            let g = g.as_str().unwrap();
            af.insert(g.into(), json!(a.aliases_for(g)));
        }
        r.check(
            &format!("{name} aliasesFor"),
            &want["aliasesFor"],
            &Value::Object(af),
        );
        let mut sn = a.short_names();
        sn.values_mut().for_each(|v| v.sort());
        r.check(
            &format!("{name} shortNames"),
            &want["shortNames"],
            &json!(sn),
        );
        r.check(&format!("{name} tree"), &want["tree"], &sb.tree());
    }
    r.finish("config-aliases");
}
