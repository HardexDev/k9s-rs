//! Domaine `config-context` : config par contexte (chargement, création, sauvegarde).

use k9s_config::context::{ContextConfig, Dir};
use k9s_config::kube::KubeContext;
use k9s_config::paths::{MAIN_CONFIG_FILE, sanitize_context_subpath};
use k9s_config::yaml;
use serde_json::{Value, json};

use crate::common::{Report, Sandbox, err_head, golden, validator, without_bak, write_files};

#[test]
fn context_configs() {
    let mut r = Report::default();
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(crate::common::repo_dir().join("rust/oracle/corpus/config/context.json"))
            .unwrap(),
    )
    .unwrap();
    let cases = golden("config-context", "cases.json");
    for (c, input) in cases
        .as_array()
        .unwrap()
        .iter()
        .zip(corpus.as_array().unwrap())
    {
        let name = c["name"].as_str().unwrap();
        assert_eq!(input["name"], c["name"]);
        let sb = Sandbox::new(&Value::Null);
        let root = format!("{}/clusters", sb.root);
        write_files(&root, &input["files"]);
        let dir = Dir::new(&root);
        let cluster = input["cluster"].as_str().unwrap();
        let context = input["context"].as_str().unwrap();
        let ct = KubeContext {
            cluster: cluster.into(),
            namespace: input["namespace"].as_str().unwrap().into(),
        };
        let path = format!(
            "{root}/{}/{MAIN_CONFIG_FILE}",
            sanitize_context_subpath(cluster, context)
        );
        let (err, cfg) = if let Some(save) = input["save"].as_str() {
            let mut cfg = ContextConfig::default();
            yaml::unmarshal(save.as_bytes(), &mut cfg).unwrap();
            let e = dir.save(&path, &mut cfg, validator());
            (e.err().map(|e| e.to_string()), Some(cfg))
        } else {
            match dir.load(context, &ct, validator()) {
                Ok(cfg) => (None, Some(cfg)),
                Err(e) => (Some(e.to_string()), None),
            }
        };
        let got = json!({
            "error": err.as_deref().map(err_head).unwrap_or_default(),
            "config": cfg.map(|c| yaml::canonical(&c).unwrap()),
            // Exception ADR-018 : le `.bak` de la première écriture (ADR-031) n'existe pas en Go.
            "tree": without_bak(&sb.tree()),
            "file": std::fs::read_to_string(&path).ok(),
        });
        let want = json!({
            "error": err_head(c["error"].as_str().unwrap()),
            "config": c["config"],
            "tree": c["tree"],
            "file": c["file"],
        });
        r.check(name, &want, &got);
    }
    r.finish("config-context");
}
