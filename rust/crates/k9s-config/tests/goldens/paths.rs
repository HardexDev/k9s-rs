//! Domaine `config-paths` : emplacements selon l'environnement, dossiers créés et leurs droits.

use k9s_config::paths::{Locations, user_tmp_dir};
use serde_json::{Value, json};

use crate::common::{Report, Sandbox, golden};

const CLUSTER: &str = "arn:aws:eks:us-east-1:123:cluster/fred";
const CONTEXT: &str = "ctx/one::two";

fn err_text<T>(r: &std::io::Result<T>) -> &'static str {
    // Le texte des erreurs d'E/S diffère (Go : « mkdir … »). On compare seulement leur présence.
    if r.is_err() { "error" } else { "" }
}

fn presence(v: &Value) -> Value {
    match v.as_str() {
        Some("") | None => json!(""),
        Some(_) => json!("error"),
    }
}

#[test]
fn paths() {
    let mut r = Report::default();
    for c in golden("config-paths", "cases.json").as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let sb = Sandbox::new(&c["env"]);
        let s = |p: &str| sb.scrub(p);
        let loc = Locations::resolve(&sb.env);
        let init = loc.ensure();
        let got = json!({
            "configDir": s(&loc.config_dir),
            "configFile": s(&loc.config_file),
            "hotkeysFile": s(&loc.hotkeys_file),
            "aliasesFile": s(&loc.aliases_file),
            "pluginsFile": s(&loc.plugins_file),
            "viewsFile": s(&loc.views_file),
            "jumpsFile": s(&loc.jumps_file),
            "skinsDir": s(&loc.skins_dir),
            "dumpsDir": s(&loc.dumps_dir),
            "benchmarksDir": s(&loc.benchmarks_dir),
            "contextsDir": s(&loc.contexts_dir),
            "logFile": s(&loc.log_file),
            "xdgDataHome": s(&loc.xdg.data_home),
            "xdgConfigHome": s(&loc.xdg.config_home),
            "xdgStateHome": s(&loc.xdg.state_home),
            "xdgDataDirs": loc.xdg.data_dirs.iter().map(|d| s(d)).collect::<Vec<_>>(),
            "contextDir": s(&loc.context_dir(CLUSTER, CONTEXT)),
            "contextAliases": s(&loc.context_aliases_file(CLUSTER, CONTEXT)),
            "contextPlugins": s(&loc.context_plugins_file(CLUSTER, CONTEXT)),
            "contextHotkeys": s(&loc.context_hotkeys_file(CLUSTER, CONTEXT)),
            "contextConfig": s(&loc.context_config(CLUSTER, CONTEXT)),
            "skinStock": s(&loc.skin_file("")),
            "skinFred": s(&loc.skin_file("fred")),
            "userTmpDir": s(&user_tmp_dir(&sb.env)),
        });
        r.check(&format!("{name} locations"), &c["locations"], &got);
        r.check(&format!("{name} treeInit"), &c["treeInit"], &sb.tree());

        let a = loc.ensure_aliases_cfg_file();
        let h = loc.ensure_hotkeys_cfg_file();
        let bc = loc.ensure_benchmarks_cfg_file(CLUSTER, CONTEXT);
        let bd = loc.ensure_benchmarks_dir(CLUSTER, CONTEXT);
        let dd = loc.dumps_dir_for(CLUSTER, CONTEXT);
        let path = |r: &std::io::Result<String>| r.as_ref().map(|p| s(p)).unwrap_or_default();
        let got = json!({
            "aliases": path(&a),
            "hotkeys": path(&h),
            "benchmarksCfg": path(&bc),
            "benchmarksDir": path(&bd),
            "dumpsDir": path(&dd),
        });
        r.check(&format!("{name} ensured"), &c["ensured"], &got);
        let errs = c["errors"].as_object().unwrap();
        let want_errs = json!({
            "init": presence(&json!(format!(
                "{}{}",
                errs["initLogLoc"].as_str().unwrap(),
                errs["initLocs"].as_str().unwrap()
            ))),
            "aliases": presence(&errs["aliases"]),
            "hotkeys": presence(&errs["hotkeys"]),
            "benchmarksCfg": presence(&errs["benchmarksCfg"]),
            "benchmarksDir": presence(&errs["benchmarksDir"]),
            "dumpsDir": presence(&errs["dumpsDir"]),
        });
        let got_errs = json!({
            "init": err_text(&init),
            "aliases": err_text(&a),
            "hotkeys": err_text(&h),
            "benchmarksCfg": err_text(&bc),
            "benchmarksDir": err_text(&bd),
            "dumpsDir": err_text(&dd),
        });
        r.check(&format!("{name} errors"), &want_errs, &got_errs);
        r.check(
            &format!("{name} treeEnsured"),
            &c["treeEnsured"],
            &sb.tree(),
        );
    }
    r.finish("config-paths");
}
