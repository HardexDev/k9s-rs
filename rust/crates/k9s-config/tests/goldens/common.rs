//! Outils partagés des tests de goldens.

#![allow(dead_code)]

use std::path::PathBuf;

use serde_json::Value;

/// Racine des goldens.
pub fn goldens_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../goldens")
}

/// Racine du dépôt Go (référence k9s v0.60.0).
pub fn repo_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Lit un golden.
pub fn golden(domain: &str, file: &str) -> Value {
    let p = goldens_dir().join(domain).join(file);
    let bb = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_slice(&bb).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Normalise les nombres (entiers et flottants confondus) pour comparer deux valeurs JSON.
pub fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => n
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| v.clone(), Value::Number),
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), norm(v))).collect()),
        _ => v.clone(),
    }
}

/// Accumule les écarts pour tout afficher d'un coup.
#[derive(Default)]
pub struct Report {
    pub total: usize,
    pub failures: Vec<String>,
}

impl Report {
    pub fn check(&mut self, case: &str, want: &Value, got: &Value) {
        self.total += 1;
        if norm(want) != norm(got) {
            self.failures.push(format!(
                "{case}\n  attendu : {}\n  obtenu  : {}",
                serde_json::to_string(want).unwrap(),
                serde_json::to_string(got).unwrap()
            ));
        }
    }

    pub fn finish(self, domain: &str) {
        eprintln!(
            "{domain}: {}/{} cas conformes",
            self.total - self.failures.len(),
            self.total
        );
        assert!(
            self.failures.is_empty(),
            "{domain}: {} écart(s)\n{}",
            self.failures.len(),
            self.failures.join("\n")
        );
    }
}

/// Bac à sable d'un cas : dossier racine temporaire et environnement (`sandbox` de l'oracle).
pub struct Sandbox {
    _dir: tempfile::TempDir,
    pub root: String,
    pub env: k9s_config::paths::Env,
}

impl Sandbox {
    /// `env` du corpus, où `$ROOT` est remplacé par la racine ; `HOME` et `TMPDIR` pointent dans
    /// la racine par défaut.
    pub fn new(env: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path())
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut vars: Vec<(String, String)> = vec![
            ("HOME".into(), format!("{root}/home")),
            ("TMPDIR".into(), format!("{root}/tmp")),
        ];
        if let Some(o) = env.as_object() {
            for (k, v) in o {
                vars.retain(|(kk, _)| kk != k);
                vars.push((k.clone(), v.as_str().unwrap().replace("$ROOT", &root)));
            }
        }
        let username = k9s_config::paths::Env::from_process().username;
        Self {
            _dir: dir,
            env: k9s_config::paths::Env::new(vars, &username),
            root,
        }
    }

    /// Remplace la racine et le nom d'utilisateur par des marqueurs (`scrubber` de l'oracle).
    pub fn scrub(&self, s: &str) -> String {
        let s = s.replace(&self.root, "$ROOT");
        if self.env.username.is_empty() {
            return s;
        }
        s.replace(&format!("/{}/", self.env.username), "/$USER/")
    }

    /// `listTree` de l'oracle : chemin relatif → `d0744` ou `f0600:<taille>`.
    pub fn tree(&self) -> Value {
        use std::os::unix::fs::PermissionsExt;
        let mut out = serde_json::Map::new();
        for e in walkdir::WalkDir::new(&self.root).min_depth(1) {
            let e = e.unwrap();
            let rel = e.path().strip_prefix(&self.root).unwrap().to_string_lossy();
            let rel = rel
                .split('/')
                .map(|s| if s == self.env.username { "$USER" } else { s })
                .collect::<Vec<_>>()
                .join("/");
            let m = e.metadata().unwrap();
            let mode = m.permissions().mode() & 0o777;
            let v = if m.is_dir() {
                format!("d{mode:04o}")
            } else {
                let content = std::fs::read_to_string(e.path()).unwrap_or_default();
                format!("f{mode:04o}:{}", self.scrub(&content).len())
            };
            out.insert(rel, Value::String(v));
        }
        Value::Object(out)
    }
}

/// Retire les copies `<fichier>.bak` d'un arbre ou d'un contenu de fichiers : Go n'en fait pas,
/// le port en fait une à la première écriture d'un fichier d'état (ADR-031, exception ADR-018).
pub fn without_bak(v: &Value) -> Value {
    let Some(o) = v.as_object() else {
        return v.clone();
    };
    Value::Object(
        o.iter()
            .filter(|(k, _)| !k.ends_with(k9s_config::context::Backups::SUFFIX))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

/// `writeFiles` de l'oracle : fichiers en `0644`, dossiers en `0755`.
pub fn write_files(root: &str, files: &Value) {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let Some(o) = files.as_object() else { return };
    for (rel, content) in o {
        let p = std::path::Path::new(root).join(rel);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(p.parent().unwrap())
            .unwrap();
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o644)
            .open(&p)
            .unwrap();
        f.write_all(content.as_str().unwrap().as_bytes()).unwrap();
    }
}

/// Début d'un message d'erreur Go, avant le premier `:` (le reste vient souvent de yaml.v3).
pub fn err_head(s: &str) -> String {
    s.split(':').next().unwrap_or_default().to_owned()
}

/// Validateur partagé.
pub fn validator() -> &'static k9s_config::schema::Validator {
    static V: std::sync::OnceLock<k9s_config::schema::Validator> = std::sync::OnceLock::new();
    V.get_or_init(|| k9s_config::schema::Validator::new().unwrap())
}

/// `fakeKube` de l'oracle : contexte courant et contextes du corpus, proxies enregistrés.
#[derive(Default)]
pub struct FakeKube {
    pub current: String,
    pub contexts: std::collections::BTreeMap<String, k9s_config::kube::KubeContext>,
    pub proxies: std::sync::Mutex<Vec<String>>,
}

impl FakeKube {
    pub fn from_case(c: &Value) -> Self {
        let mut contexts = std::collections::BTreeMap::new();
        if let Some(o) = c["contexts"].as_object() {
            for (k, v) in o {
                contexts.insert(
                    k.clone(),
                    k9s_config::kube::KubeContext {
                        cluster: v["cluster"].as_str().unwrap_or_default().into(),
                        namespace: v["namespace"].as_str().unwrap_or_default().into(),
                    },
                );
            }
        }
        Self {
            current: c["current"].as_str().unwrap_or_default().into(),
            contexts,
            proxies: std::sync::Mutex::default(),
        }
    }
}

impl k9s_config::kube::KubeSettings for FakeKube {
    fn current_context_name(&self) -> Result<String, String> {
        Ok(self.current.clone())
    }

    fn get_context(&self, name: &str) -> Result<k9s_config::kube::KubeContext, String> {
        self.contexts
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no context found for: {name:?}"))
    }

    fn set_proxy(&self, address: &str) {
        self.proxies.lock().unwrap().push(address.to_owned());
    }
}

impl Sandbox {
    /// Contenu des fichiers sous la racine (`readTree` de l'oracle), nettoyé.
    pub fn files(&self) -> Value {
        let mut out = serde_json::Map::new();
        for e in walkdir::WalkDir::new(&self.root).min_depth(1) {
            let e = e.unwrap();
            if e.file_type().is_dir() {
                continue;
            }
            let rel = e.path().strip_prefix(&self.root).unwrap().to_string_lossy();
            let rel = rel
                .split('/')
                .map(|s| if s == self.env.username { "$USER" } else { s })
                .collect::<Vec<_>>()
                .join("/");
            let content = std::fs::read_to_string(e.path()).unwrap();
            out.insert(rel, Value::String(self.scrub(&content)));
        }
        Value::Object(out)
    }

    /// Fichiers du corpus : `@repo:<chemin>` lit un fichier du dépôt, `$ROOT` est remplacé.
    pub fn write_corpus_files(&self, files: &Value) {
        let Some(o) = files.as_object() else { return };
        let mut resolved = serde_json::Map::new();
        for (k, v) in o {
            let v = v.as_str().unwrap();
            let content = match v.strip_prefix("@repo:") {
                Some(p) => std::fs::read_to_string(repo_dir().join(p)).unwrap(),
                None => v.to_owned(),
            };
            resolved.insert(
                k.clone(),
                Value::String(content.replace("$ROOT", &self.root)),
            );
        }
        write_files(&self.root, &Value::Object(resolved));
    }
}
