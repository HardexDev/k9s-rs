//! Domaine `config-load` : `config.yaml` chargé, fusionné, surchargé par les drapeaux, raffiné
//! (contexte et namespace actifs) puis sauvegardé.

use std::sync::Arc;

use k9s_config::config::{Config, ConfigError, KubeFlags, Runtime};
use k9s_config::k9s::Flags;
use k9s_config::paths::Locations;
use k9s_config::yaml;
use serde_json::{Map, Value, json};

use crate::common::{FakeKube, Report, Sandbox, golden, repo_dir, without_bak};

/// Nature d'une erreur de `Load` : les textes viennent d'os.Open, gojsonschema et yaml.v3.
fn load_kind_go(s: &str) -> &'static str {
    let schema = s.contains("k9s config file");
    let yaml = s.contains("main config.yaml load failed");
    match (s.is_empty(), s.starts_with("open "), schema, yaml) {
        (true, ..) => "",
        (_, true, ..) => "io",
        (_, _, true, true) => "schema+yaml",
        (_, _, true, false) => "schema",
        (_, _, false, true) => "yaml",
        _ => "other",
    }
}

fn load_kind_rs(e: Option<&ConfigError>) -> &'static str {
    match e {
        None => "",
        Some(ConfigError::Io(_)) => "io",
        Some(ConfigError::Load { schema, yaml, .. }) => match (schema.is_some(), yaml.is_some()) {
            (true, true) => "schema+yaml",
            (true, false) => "schema",
            (false, true) => "yaml",
            (false, false) => "other",
        },
        Some(_) => "other",
    }
}

fn flags(v: &Value, root: &str) -> Option<Flags> {
    let o = v.as_object()?;
    let b = |k: &str| o.get(k).and_then(Value::as_bool);
    let s = |k: &str| {
        o.get(k)
            .and_then(Value::as_str)
            .map(|s| s.replace("$ROOT", root))
    };
    #[allow(clippy::cast_possible_truncation)]
    Some(Flags {
        refresh_rate: o
            .get("refreshRate")
            .and_then(Value::as_f64)
            .map(|f| f as f32),
        log_level: s("logLevel"),
        log_file: s("logFile"),
        headless: b("headless"),
        logoless: b("logoless"),
        command: s("command"),
        all_namespaces: b("allNamespaces"),
        read_only: b("readOnly"),
        write: b("write"),
        crumbsless: b("crumbsless"),
        splashless: b("splashless"),
        invert: b("invert"),
        screen_dump_dir: s("screenDumpDir"),
    })
}

fn scrub_value(v: &Value, s: &dyn Fn(&str) -> String) -> Value {
    match v {
        Value::String(t) => Value::String(s(t)),
        Value::Array(a) => Value::Array(a.iter().map(|e| scrub_value(e, s)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, e)| (k.clone(), scrub_value(e, s)))
                .collect(),
        ),
        _ => v.clone(),
    }
}

#[test]
fn load() {
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(repo_dir().join("rust/oracle/corpus/config/load.json")).unwrap(),
    )
    .unwrap();
    let mut r = Report::default();
    for (want, input) in golden("config-load", "cases.json")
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
        if env["K9S_CONFIG_DIR"] == "" {
            env.as_object_mut().unwrap().remove("K9S_CONFIG_DIR");
        }
        let sb = Sandbox::new(&env);
        let s = |p: &str| sb.scrub(p);
        sb.write_corpus_files(&input["files"]);
        let loc = Locations::resolve(&sb.env);
        loc.ensure().unwrap();
        let cfg_root = format!("{}/cfg", sb.root);
        if loc.contexts_dir.starts_with(&cfg_root) {
            let src = format!("{}/data/clusters", sb.root);
            if std::path::Path::new(&src).exists() {
                let _ = std::fs::remove_dir_all(&loc.contexts_dir);
                std::fs::rename(&src, &loc.contexts_dir).unwrap();
                let _ = std::fs::remove_dir(format!("{}/data", sb.root));
            }
        }
        let kube = Arc::new(FakeKube::from_case(input));
        let rt = Runtime {
            locations: Arc::new(loc.clone()),
            env: Arc::new(sb.env.clone()),
            validator: Arc::new(k9s_config::schema::Validator::new().unwrap()),
            kube: kube.clone(),
            conn: None,
            write: true,
        };
        let mut cfg = Config::new(rt);
        let force = input["force"].as_bool().unwrap_or(false);
        let le = cfg.load(&loc.config_file, force).err();
        let mut got = Map::new();
        let mut exp = Map::new();
        exp.insert(
            "loadError".into(),
            json!(load_kind_go(want["loadError"].as_str().unwrap())),
        );
        got.insert("loadError".into(), json!(load_kind_rs(le.as_ref())));
        got.insert(
            "afterLoad".into(),
            scrub_value(&yaml::canonical(&cfg).unwrap(), &s),
        );
        got.insert("gpuVendors".into(), json!(cfg.k9s.known_gpu_vendors));

        let fl = flags(&input["flags"], &sb.root);
        if let Some(f) = &fl {
            cfg.k9s.override_with(f);
        }
        got.insert(
            "derived".into(),
            json!({
                "headless": cfg.k9s.is_headless(),
                "logoless": cfg.k9s.is_logoless(),
                "crumbsless": cfg.k9s.is_crumbsless(),
                "splashless": cfg.k9s.is_splashless(),
                "invert": cfg.k9s.is_invert(),
                "refreshRate": cfg.k9s.refresh_rate(),
                "readOnly": cfg.is_read_only(),
            }),
        );
        if let Some(kf) = input["kubeFlags"].as_object() {
            let g = |k: &str| kf.get(k).and_then(Value::as_str).map(str::to_owned);
            let mut kflags = KubeFlags {
                context: g("context"),
                namespace: g("namespace"),
                timeout: g("timeout"),
            };
            let e = cfg.refine(Some(&mut kflags), fl.as_ref()).err();
            got.insert(
                "refineError".into(),
                json!(e.map(|e| s(&e.to_string())).unwrap_or_default()),
            );
            got.insert("timeout".into(), json!(kflags.timeout));
        }
        let mut st = Map::new();
        st.insert(
            "activeContextName".into(),
            json!(cfg.k9s.active_context_name()),
        );
        st.insert("activeNamespace".into(), json!(cfg.active_namespace()));
        st.insert("activeView".into(), json!(cfg.active_view()));
        let fav = cfg.fav_namespaces();
        st.insert(
            "favNamespaces".into(),
            if cfg.current_context().is_ok() {
                json!(fav)
            } else {
                Value::Null
            },
        );
        st.insert("readOnly".into(), json!(cfg.is_read_only()));
        st.insert("logo".into(), json!(cfg.k9s.logo()));
        let dumps = cfg.rt.locations.dumps_dir.clone();
        st.insert(
            "contextScreenDumpDir".into(),
            json!(s(&cfg.k9s.context_screen_dump_dir(&dumps))),
        );
        match cfg.current_context() {
            Ok(ct) => {
                st.insert(
                    "currentContext".into(),
                    scrub_value(&yaml::canonical(&*ct).unwrap(), &s),
                );
            }
            Err(e) => {
                st.insert("currentContext".into(), Value::Null);
                st.insert("currentContextError".into(), json!(s(&e.to_string())));
            }
        }
        got.insert("state".into(), Value::Object(st));
        got.insert(
            "afterRefine".into(),
            scrub_value(&yaml::canonical(&cfg).unwrap(), &s),
        );
        if input["save"].as_bool() == Some(true) {
            let e = cfg.save(true).err();
            got.insert(
                "saveError".into(),
                json!(e.map(|e| s(&e.to_string())).unwrap_or_default()),
            );
        }
        got.insert(
            "proxies".into(),
            json!(kube.proxies.lock().unwrap().clone()),
        );
        // Exception ADR-018 : le `.bak` de la première écriture (ADR-031) n'existe pas en Go.
        got.insert("tree".into(), without_bak(&sb.tree()));
        got.insert("files".into(), without_bak(&sb.files()));

        for (k, v) in want.as_object().unwrap() {
            if k != "name" && k != "loadError" {
                exp.insert(k.clone(), v.clone());
            }
        }
        for (k, g) in &got {
            r.check(
                &format!("{name} {k}"),
                exp.get(k).unwrap_or(&Value::Null),
                g,
            );
        }
        for k in exp.keys() {
            if !got.contains_key(k) {
                r.check(&format!("{name} {k}"), &exp[k], &Value::Null);
            }
        }
    }
    r.finish("config-load");
}
