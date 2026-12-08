//! Goldens de `internal/client` (ADR-018) : domaines `kube-config`, `kube-gvr` et `kube-ns`,
//! générés par `go run ./rust/oracle -out rust/goldens kube-config kube-gvr kube-ns`.
//!
//! Les messages d'erreur sont comparés mot pour mot, sauf les exceptions listées dans
//! [`ERROR_TEXT_EXCEPTIONS`] (présence seule, avec la raison).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::{
    CustomResourceDefinition, CustomResourceDefinitionNames, CustomResourceDefinitionSpec,
    CustomResourceDefinitionVersion,
};
use k9s_kube::{
    AuthInfo, Cluster, Config, ConfigFlags, Context, Error, Gvr, KubeEnv, RawConfig, RestConfig,
    can, cleanse_namespace, fqn, is_all_namespace, is_all_namespaces, is_cluster_scoped,
    is_cluster_wide, is_namespaced, meta_fqn, namespaced, natural_compare, print_namespace,
};
use serde_json::{Value, json};

/// Cas dont le texte d'erreur vient d'une bibliothèque tierce : on ne compare que la présence.
const ERROR_TEXT_EXCEPTIONS: &[(&str, &str)] = &[
    (
        "merge-with-bad",
        "message du parseur YAML : yaml.v2 (Go) et serde-saphyr (Rust) diffèrent",
    ),
    (
        "dup-names",
        "Go vide la liste entière en syntaxe de struct Go (`[{d {c   []}} ...]`), sans équivalent utile",
    ),
];

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_root() -> PathBuf {
    manifest()
        .join("../../..")
        .canonicalize()
        .unwrap_or_else(|_| manifest().join("../../.."))
}

fn read_json(p: &Path) -> Value {
    let text = fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn golden(domain: &str, file: &str) -> Value {
    read_json(&manifest().join("../../goldens").join(domain).join(file))
}

fn corpus(name: &str) -> Value {
    read_json(&manifest().join("../../oracle/corpus").join(name))
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

/// Compare deux valeurs ; les champs `err`/`opErr` non vides des deux côtés passent si le cas est
/// une exception.
fn diff(path: &str, got: &Value, want: &Value, lenient: bool, out: &mut Vec<String>) {
    match (got, want) {
        (Value::Object(g), Value::Object(w)) => {
            for (k, wv) in w {
                let p = format!("{path}.{k}");
                match g.get(k) {
                    None => out.push(format!("{p}: absent, attendu {wv}")),
                    Some(gv) if (k == "err" || k == "opErr") && lenient => {
                        if s(gv).is_empty() != s(wv).is_empty() {
                            out.push(format!("{p}: {gv} != {wv}"));
                        }
                    }
                    Some(gv) => diff(&p, gv, wv, lenient, out),
                }
            }
            for k in g.keys().filter(|k| !w.contains_key(*k)) {
                out.push(format!("{path}.{k}: en trop"));
            }
        }
        (Value::Array(g), Value::Array(w)) if g.len() == w.len() => {
            for (i, (gv, wv)) in g.iter().zip(w).enumerate() {
                diff(&format!("{path}[{i}]"), gv, wv, lenient, out);
            }
        }
        _ if got == want => {}
        _ => out.push(format!("{path}: {got} != {want}")),
    }
}

// ----------------------------------------------------------------------------
// kube-config

fn res<T: Into<Value>>(r: Result<T, Error>, zero: Value) -> Value {
    match r {
        Ok(v) => json!({"v": v.into(), "err": ""}),
        Err(e) => json!({"v": zero, "err": e.to_string()}),
    }
}

fn ctx_summary(c: &Context) -> Value {
    json!({"cluster": c.cluster, "user": c.user, "namespace": c.namespace})
}

fn exec_summary(e: Option<&Value>) -> Value {
    e.map_or(Value::Null, |e| {
        let f = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        json!({"apiVersion": f("apiVersion"), "command": f("command"), "interactiveMode": f("interactiveMode")})
    })
}

fn provider_name(p: Option<&Value>) -> String {
    p.and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn cluster_summary(c: &Cluster) -> Value {
    json!({
        "server": c.server, "insecure": c.insecure_skip_tls_verify, "certificateAuthority": c.certificate_authority,
        "hasCAData": !c.certificate_authority_data.is_empty(), "tlsServerName": c.tls_server_name,
        "proxyURL": c.proxy_url, "disableCompression": c.disable_compression,
    })
}

fn user_summary(a: &AuthInfo) -> Value {
    json!({
        "clientCertificate": a.client_certificate, "clientKey": a.client_key,
        "hasClientCertificateData": !a.client_certificate_data.is_empty(),
        "hasClientKeyData": !a.client_key_data.is_empty(),
        "token": a.token, "tokenFile": a.token_file, "as": a.impersonate, "asGroups": a.impersonate_groups,
        "username": a.username, "hasPassword": !a.password.is_empty(), "exec": exec_summary(a.exec.as_ref()),
        "authProvider": provider_name(a.auth_provider.as_ref()),
    })
}

fn raw_summary(c: &RawConfig) -> Value {
    let cl: BTreeMap<_, _> = c
        .clusters
        .iter()
        .map(|(k, v)| (k.clone(), cluster_summary(v)))
        .collect();
    let us: BTreeMap<_, _> = c
        .auth_infos
        .iter()
        .map(|(k, v)| (k.clone(), user_summary(v)))
        .collect();
    let cc: BTreeMap<_, _> = c
        .contexts
        .iter()
        .map(|(k, v)| (k.clone(), ctx_summary(v)))
        .collect();
    json!({"currentContext": c.current_context, "clusters": cl, "users": us, "contexts": cc})
}

fn rest_summary(rc: &RestConfig) -> Value {
    json!({
        "host": rc.host, "userAgent": rc.user_agent, "timeout": rc.timeout_nanos, "qps": rc.qps, "burst": rc.burst,
        "insecure": rc.insecure, "serverName": rc.server_name, "caFile": rc.ca_file, "hasCAData": !rc.ca_data.is_empty(),
        "certFile": rc.cert_file, "keyFile": rc.key_file, "hasCertData": !rc.cert_data.is_empty(),
        "hasKeyData": !rc.key_data.is_empty(), "bearerToken": rc.bearer_token, "bearerTokenFile": rc.bearer_token_file,
        "username": rc.username, "hasPassword": !rc.password.is_empty(),
        "impersonate": {"user": rc.impersonate.user, "uid": rc.impersonate.uid, "groups": rc.impersonate.groups},
        "exec": exec_summary(rc.exec.as_ref()), "authProvider": provider_name(rc.auth_provider.as_ref()),
        "disableCompression": rc.disable_compression, "hasProxy": rc.proxy_url.is_some(),
    })
}

fn flags_summary(f: &ConfigFlags) -> Value {
    json!({
        "kubeconfig": f.kubeconfig, "context": f.context, "cluster": f.cluster, "user": f.user,
        "namespace": f.namespace, "as": f.impersonate, "asGroups": f.impersonate_groups, "asUID": "",
        "insecure": f.insecure, "certificateAuthority": f.certificate_authority, "clientKey": f.client_key,
        "clientCertificate": f.client_certificate, "token": f.bearer_token, "requestTimeout": f.request_timeout,
    })
}

fn snapshot(cfg: &Config, probes: &[String], files: &[String]) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    m.insert("flags".into(), flags_summary(cfg.flags()));
    m.insert("callTimeout".into(), json!(cfg.call_timeout_nanos()));
    m.insert(
        "currentContextName".into(),
        res(cfg.current_context_name(), json!("")),
    );
    m.insert(
        "currentClusterName".into(),
        res(cfg.current_cluster_name(), json!("")),
    );
    m.insert(
        "currentUserName".into(),
        res(cfg.current_user_name(), json!("")),
    );
    m.insert(
        "currentNamespaceName".into(),
        res(cfg.current_namespace_name(), json!("")),
    );
    m.insert(
        "currentContextNamespace".into(),
        res(cfg.current_context_namespace(), json!("")),
    );
    m.insert(
        "currentGroupNames".into(),
        res(cfg.current_group_names(), json!([])),
    );
    m.insert(
        "impersonateGroups".into(),
        res(cfg.impersonate_groups(), json!("")),
    );
    m.insert(
        "impersonateUser".into(),
        res(cfg.impersonate_user(), json!("")),
    );
    m.insert(
        "currentContext".into(),
        res(cfg.current_context().map(|c| ctx_summary(&c)), Value::Null),
    );
    let contexts = cfg.contexts().map(|cc| {
        Value::Object(
            cc.iter()
                .map(|(k, v)| (k.clone(), ctx_summary(v)))
                .collect(),
        )
    });
    m.insert("contexts".into(), res(contexts, Value::Null));
    m.insert(
        "contextNames".into(),
        res(cfg.context_names().map(|n| json!(n)), Value::Null),
    );
    let gc: serde_json::Map<String, Value> = probes
        .iter()
        .map(|p| {
            (
                p.clone(),
                res(cfg.get_context(p).map(|c| ctx_summary(&c)), Value::Null),
            )
        })
        .collect();
    m.insert("getContext".into(), Value::Object(gc));
    m.insert(
        "rawConfig".into(),
        res(cfg.raw_config().map(|r| raw_summary(&r)), Value::Null),
    );
    m.insert(
        "rest".into(),
        res(cfg.rest_config().map(|r| rest_summary(&r)), Value::Null),
    );
    m.insert("defaultFilename".into(), json!(cfg.default_filename()));
    let ff: serde_json::Map<String, Value> = files
        .iter()
        .map(|f| {
            (
                f.clone(),
                res(
                    RawConfig::load_file(Path::new(f)).map(|r| raw_summary(&r)),
                    Value::Null,
                ),
            )
        })
        .collect();
    m.insert("files".into(), Value::Object(ff));
    m
}

struct Sandbox {
    root: String,
    tmp: tempfile::TempDir,
    home: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            root: repo_root().to_string_lossy().into_owned(),
            tmp: tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}")),
            home: tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}")),
        }
    }

    fn tmp(&self) -> String {
        self.tmp.path().to_string_lossy().into_owned()
    }

    fn expand(&self, v: &str) -> String {
        v.replace("$ROOT", &self.root).replace("$TMP", &self.tmp())
    }

    fn unexpand(&self, v: &Value) -> Value {
        let text = serde_json::to_string(v).unwrap_or_default();
        let text = text
            .replace(&self.tmp(), "$TMP")
            .replace(&self.root, "$ROOT");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// Jamais le vrai `$HOME` : un dossier vide, et `KUBECONFIG` seulement s'il est donné.
    fn env(&self, kubeconfig: Option<OsString>) -> KubeEnv {
        KubeEnv {
            kubeconfig,
            home: Some(self.home.path().to_path_buf()),
            kubernetes_master: None,
            kube_cache_dir: None,
            cwd: Some(PathBuf::from(&self.root)),
        }
    }
}

fn case_flags(sb: &Sandbox, f: &Value) -> ConfigFlags {
    let g = |k: &str| {
        f.get(k)
            .and_then(Value::as_str)
            .map(|v| sb.expand(v))
            .unwrap_or_default()
    };
    ConfigFlags {
        kubeconfig: g("kubeconfig"),
        context: g("context"),
        cluster: g("cluster"),
        user: g("user"),
        namespace: g("namespace"),
        impersonate: g("as"),
        impersonate_groups: f
            .get("asGroups")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(s).collect())
            .unwrap_or_default(),
        insecure: f.get("insecure").and_then(Value::as_bool).unwrap_or(false),
        certificate_authority: g("certificateAuthority"),
        client_key: g("clientKey"),
        client_certificate: g("clientCertificate"),
        bearer_token: g("token"),
        request_timeout: g("requestTimeout"),
    }
}

fn run_case(c: &Value, probes: &[String]) -> Value {
    let sb = Sandbox::new();
    let mut files = Vec::new();
    for cp in c
        .get("copy")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (from, to) = (sb.expand(&s(&cp[0])), sb.expand(&s(&cp[1])));
        fs::copy(&from, &to).unwrap_or_else(|e| panic!("copy {from}: {e}"));
        files.push(to);
    }
    let env_list: Vec<String> = c
        .get("env")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|e| sb.expand(&s(e)))
        .collect();
    let flags = case_flags(&sb, c.get("flags").unwrap_or(&Value::Null));
    assert!(
        !env_list.is_empty() || !flags.kubeconfig.is_empty(),
        "un cas sans KUBECONFIG ni --kubeconfig lirait le vrai ~/.kube/config"
    );
    let kubeconfig = (!env_list.is_empty()).then(|| OsString::from(env_list.join(":")));
    let mut cfg = Config::with_env(flags, sb.env(kubeconfig), "dev");

    let mut steps = vec![Value::Object(snapshot(&cfg, probes, &files))];
    for op in c.get("ops").and_then(Value::as_array).into_iter().flatten() {
        let (name, to) = (s(&op["name"]), s(&op["to"]));
        let r = match s(&op["op"]).as_str() {
            "switch" => cfg.switch_context(&name),
            "del" => cfg.del_context(&name),
            "rename" => cfg.rename_context(&name, &to),
            other => panic!("op inconnue {other}"),
        };
        let mut snap = snapshot(&cfg, probes, &files);
        snap.insert("op".into(), op.clone());
        snap.insert(
            "opErr".into(),
            json!(r.err().map(|e| e.to_string()).unwrap_or_default()),
        );
        steps.push(Value::Object(snap));
    }
    sb.unexpand(&json!({"name": c["name"], "steps": steps}))
}

#[test]
fn kube_config_cases() {
    let input = corpus("kube-config.json");
    let probes: Vec<String> = input["probes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(s)
        .collect();
    let want = golden("kube-config", "cases.json");
    let want = want.as_array().cloned().unwrap_or_default();
    let cases = input["cases"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        cases.len(),
        want.len(),
        "corpus et golden désalignés : régénérer les goldens"
    );

    let mut failed = Vec::new();
    for (c, w) in cases.iter().zip(&want) {
        let name = s(&c["name"]);
        assert_eq!(name, s(&w["name"]));
        let lenient = ERROR_TEXT_EXCEPTIONS.iter().any(|(n, _)| *n == name);
        let mut out = Vec::new();
        diff(&name, &run_case(c, &probes), w, lenient, &mut out);
        if !out.is_empty() {
            failed.push(out.join("\n"));
        }
    }
    eprintln!(
        "kube-config : {}/{} cas conformes",
        cases.len() - failed.len(),
        cases.len()
    );
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

#[test]
fn kube_config_timeouts() {
    let sb = Sandbox::new();
    let want = golden("kube-config", "timeouts.json");
    let want = want.as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for w in &want {
        let t = s(&w["in"]);
        let flags = ConfigFlags {
            kubeconfig: format!("{}/internal/client/testdata/config", sb.root),
            request_timeout: t.clone(),
            ..ConfigFlags::default()
        };
        let cfg = Config::with_env(flags, sb.env(None), "dev");
        let got = json!({
            "in": t,
            "callTimeout": cfg.call_timeout_nanos(),
            "rest": res(cfg.rest_config().map(|r| json!(r.timeout_nanos)), Value::Null),
        });
        diff(&format!("timeout {t:?}"), &got, w, false, &mut out);
    }
    eprintln!("kube-config/timeouts : {} entrées", want.len());
    assert!(out.is_empty(), "{}", out.join("\n"));
}

// ----------------------------------------------------------------------------
// kube-gvr

fn gvr_fields(g: &Gvr) -> serde_json::Map<String, Value> {
    let (gv, gvr, gvk) = (g.gv(), g.gvr(), g.gvk());
    let (gr_g, gr_r) = g.gr();
    let v = json!({
        "string": g.as_str(), "g": g.g(), "v": g.v(), "r": g.r(), "sr": g.sub_resource(),
        "gvSub": g.gv_sub(), "asResourceName": g.as_resource_name(),
        "gv": {"group": gv.group, "version": gv.version},
        "gvr": {"group": gvr.group, "version": gvr.version, "resource": gvr.resource},
        "gvk": {"group": gvk.group, "version": gvk.version, "kind": gvk.kind},
        "gr": {"group": gr_g, "resource": gr_r},
        "isK8sRes": g.is_k8s_res(), "isAlias": g.is_alias(), "isDecodable": g.is_decodable(),
    });
    v.as_object().cloned().unwrap_or_default()
}

#[test]
fn kube_gvr_goldens() {
    let input = corpus("kube-gvr.json");
    let mut out = Vec::new();

    let names: Vec<String> = input["fqnNames"]
        .as_array()
        .into_iter()
        .flatten()
        .map(s)
        .collect();
    let subs: Vec<String> = input["subresources"]
        .as_array()
        .into_iter()
        .flatten()
        .map(s)
        .collect();
    let got: Vec<Value> = input["gvrs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|raw| {
            let g = Gvr::new(&s(raw));
            let mut m = gvr_fields(&g);
            m.insert("in".into(), raw.clone());
            m.insert(
                "fqn".into(),
                json!(
                    names
                        .iter()
                        .map(|n| (n.clone(), g.fqn(n)))
                        .collect::<BTreeMap<_, _>>()
                ),
            );
            let ws: serde_json::Map<String, Value> = subs
                .iter()
                .map(|sub| {
                    (
                        sub.clone(),
                        Value::Object(gvr_fields(&g.with_sub_resource(sub))),
                    )
                })
                .collect();
            m.insert("withSub".into(), Value::Object(ws));
            Value::Object(m)
        })
        .collect();
    let want_gvrs = golden("kube-gvr", "gvrs.json");
    diff("gvrs", &json!(got), &want_gvrs, false, &mut out);

    let mut built = Vec::new();
    for p in input["gvAndR"].as_array().into_iter().flatten() {
        let g = Gvr::from_gv_and_r(&s(&p[0]), &s(&p[1]));
        built.push(json!({"in": ["gvAndR", p[0], p[1]], "out": gvr_fields(&g)}));
    }
    for t in input["fromMeta"].as_array().into_iter().flatten() {
        let g = Gvr::from_meta(&s(&t[0]), &s(&t[1]), &s(&t[2]));
        built.push(json!({"in": ["fromMeta", t[0], t[1], t[2]], "out": gvr_fields(&g)}));
    }
    diff(
        "builders",
        &json!(built),
        &golden("kube-gvr", "builders.json"),
        false,
        &mut out,
    );

    let crds: Vec<Value> = input["crds"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let crd = CustomResourceDefinition {
                spec: CustomResourceDefinitionSpec {
                    group: s(&c["group"]),
                    names: CustomResourceDefinitionNames {
                        kind: s(&c["kind"]),
                        plural: s(&c["plural"]),
                        ..Default::default()
                    },
                    versions: c["versions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|v| CustomResourceDefinitionVersion {
                            name: s(&v["name"]),
                            served: v["served"].as_bool().unwrap_or(false),
                            deprecated: v["deprecated"].as_bool(),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                },
                ..Default::default()
            };
            let vv: BTreeMap<String, String> = Gvr::from_crd(&crd)
                .into_iter()
                .map(|(g, v)| (g.as_str().to_owned(), v))
                .collect();
            json!({"name": format!("{}.{}", s(&c["plural"]), s(&c["group"])), "versions": vv})
        })
        .collect();
    diff(
        "crds",
        &json!(crds),
        &golden("kube-gvr", "crds.json"),
        false,
        &mut out,
    );

    let nat: Vec<String> = input["natural"]
        .as_array()
        .into_iter()
        .flatten()
        .map(s)
        .collect();
    let mut sorted = nat.clone();
    sorted.sort_by(|a, b| natural_compare(a, b));
    let less: Vec<Vec<i32>> = nat
        .iter()
        .map(|a| {
            nat.iter()
                .map(|b| match natural_compare(a, b) {
                    std::cmp::Ordering::Less => -1,
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Greater => 1,
                })
                .collect()
        })
        .collect();
    diff(
        "natural",
        &json!({"in": nat, "sorted": sorted, "less": less}),
        &golden("kube-gvr", "natural.json"),
        false,
        &mut out,
    );

    eprintln!(
        "kube-gvr : {} gvr, {} builders, {} crds, {}×{} comparaisons naturelles",
        want_gvrs.as_array().map_or(0, Vec::len),
        built.len(),
        crds.len(),
        nat.len(),
        nat.len()
    );
    assert!(out.is_empty(), "{}", out.join("\n"));
}

// ----------------------------------------------------------------------------
// kube-ns

#[test]
fn kube_ns_goldens() {
    let input = corpus("kube-ns.json");
    let nn: Vec<Value> = input["namespaces"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            let ns = s(v);
            json!({
                "ns": ns, "isClusterWide": is_cluster_wide(&ns), "print": print_namespace(&ns),
                "cleanse": cleanse_namespace(&ns), "isAllNamespace": is_all_namespace(&ns),
                "isAllNamespaces": is_all_namespaces(&ns), "isNamespaced": is_namespaced(&ns),
                "isClusterScoped": is_cluster_scoped(&ns),
            })
        })
        .collect();
    let pp: Vec<Value> = input["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let p = s(p);
            let (ns, n) = namespaced(&p);
            json!([p, ns, n])
        })
        .collect();
    let ff: Vec<Value> = input["fqn"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let (ns, n) = (s(&p[0]), s(&p[1]));
            json!({"ns": ns, "n": n, "fqn": fqn(&ns, &n), "metaFqn": meta_fqn(&ns, &n)})
        })
        .collect();
    let co: Vec<Value> = input["can"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let verbs: Option<Vec<String>> =
                c["verbs"].as_array().map(|a| a.iter().map(s).collect());
            json!({"verbs": c["verbs"], "v": c["v"], "can": can(verbs.as_deref(), &s(&c["v"]))})
        })
        .collect();
    let got = json!({"namespaces": nn, "namespaced": pp, "fqn": ff, "can": co});
    let mut out = Vec::new();
    diff(
        "helpers",
        &got,
        &golden("kube-ns", "helpers.json"),
        false,
        &mut out,
    );
    eprintln!(
        "kube-ns : {} namespaces, {} chemins, {} fqn, {} can",
        nn.len(),
        pp.len(),
        ff.len(),
        co.len()
    );
    assert!(out.is_empty(), "{}", out.join("\n"));
}
