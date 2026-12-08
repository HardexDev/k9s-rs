//! Lecture, fusion et réécriture des kubeconfigs, selon les règles de client-go
//! (`tools/clientcmd/loader.go`, `config.go`) utilisées par k9s via cli-runtime.
//!
//! - `--kubeconfig` seul s'il est donné (et il doit exister) ; sinon chaque fichier de `KUBECONFIG`
//!   (dédoublonné, fichiers absents ignorés), sinon `~/.kube/config`.
//! - Fusion : pour chaque cluster, utilisateur ou contexte, le premier fichier qui le définit gagne ;
//!   le premier `current-context` non vide gagne.
//! - Les chemins relatifs (CA, certificat, clé, fichier de jeton, commande exec avec un `/`) sont
//!   résolus par rapport au dossier du fichier d'origine.
//!
//! Les fichiers sont lus en `serde_json::Value` puis typés : les champs inconnus survivent à la
//! réécriture (suppression ou renommage de contexte).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::Error;
use crate::gocompat;

/// L'environnement lu par le chargement des kubeconfigs, injecté pour les tests (jamais de lecture
/// implicite du vrai `~/.kube/config` dans un test).
#[derive(Clone, Debug, Default)]
pub struct KubeEnv {
    /// `KUBECONFIG` : liste de fichiers séparés par `:`.
    pub kubeconfig: Option<OsString>,
    /// Dossier personnel, pour `~/.kube/config` et `~/.kube/cache`.
    pub home: Option<PathBuf>,
    /// `KUBERNETES_MASTER` : serveur par défaut (déprécié), sinon `http://localhost:8080`.
    pub kubernetes_master: Option<String>,
    /// `KUBECACHEDIR` : racine du cache disque.
    pub kube_cache_dir: Option<PathBuf>,
    /// Dossier courant, pour rendre absolus les chemins relatifs de `KUBECONFIG`.
    pub cwd: Option<PathBuf>,
}

impl KubeEnv {
    /// Lit l'environnement du processus.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            kubeconfig: std::env::var_os("KUBECONFIG"),
            home: std::env::var_os("HOME").map(PathBuf::from),
            kubernetes_master: std::env::var("KUBERNETES_MASTER")
                .ok()
                .filter(|s| !s.is_empty()),
            kube_cache_dir: std::env::var_os("KUBECACHEDIR")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            cwd: std::env::current_dir().ok(),
        }
    }

    /// `ClusterDefaults.Server` de client-go.
    #[must_use]
    pub fn default_server(&self) -> String {
        self.kubernetes_master
            .clone()
            .unwrap_or_else(|| "http://localhost:8080".to_owned())
    }

    /// Racine du cache kube : `KUBECACHEDIR`, sinon `~/.kube/cache`.
    #[must_use]
    pub fn kube_cache_dir(&self) -> PathBuf {
        self.kube_cache_dir.clone().unwrap_or_else(|| {
            self.home
                .clone()
                .unwrap_or_default()
                .join(".kube")
                .join("cache")
        })
    }
}

fn nullable<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Un cluster de kubeconfig (`clientcmdapi.Cluster`). Chaîne vide = absent, comme en Go.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
#[allow(missing_docs)]
pub struct Cluster {
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub server: String,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub tls_server_name: String,
    #[serde(deserialize_with = "nullable", skip_serializing_if = "is_false")]
    pub insecure_skip_tls_verify: bool,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub certificate_authority: String,
    /// Base64, tel que dans le fichier.
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub certificate_authority_data: String,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub proxy_url: String,
    #[serde(deserialize_with = "nullable", skip_serializing_if = "is_false")]
    pub disable_compression: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
    /// Fichier d'où vient l'entrée (`LocationOfOrigin`).
    #[serde(skip)]
    pub location_of_origin: String,
}

/// Un utilisateur de kubeconfig (`clientcmdapi.AuthInfo`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
#[allow(missing_docs)]
pub struct AuthInfo {
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub client_certificate: String,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub client_certificate_data: String,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub client_key: String,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub client_key_data: String,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub token: String,
    #[serde(
        rename = "tokenFile",
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub token_file: String,
    #[serde(
        rename = "as",
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub impersonate: String,
    #[serde(
        rename = "as-uid",
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub impersonate_uid: String,
    #[serde(
        rename = "as-groups",
        deserialize_with = "nullable",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub impersonate_groups: Vec<String>,
    #[serde(
        rename = "as-user-extra",
        deserialize_with = "nullable",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub impersonate_user_extra: BTreeMap<String, Vec<String>>,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub username: String,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub password: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_provider: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exec: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
    #[serde(skip)]
    pub location_of_origin: String,
}

/// Un contexte de kubeconfig (`clientcmdapi.Context`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(missing_docs)]
pub struct Context {
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub cluster: String,
    /// `AuthInfo` en Go.
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub user: String,
    #[serde(
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub namespace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
    #[serde(skip)]
    pub location_of_origin: String,
}

/// La vue typée d'un bloc `exec`, pour la validation.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ExecView {
    #[serde(deserialize_with = "nullable")]
    pub api_version: String,
    #[serde(deserialize_with = "nullable")]
    pub command: String,
    #[serde(deserialize_with = "nullable")]
    pub env: Vec<ExecEnvVar>,
    #[serde(deserialize_with = "nullable")]
    pub interactive_mode: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExecEnvVar {
    #[serde(deserialize_with = "nullable")]
    pub name: String,
}

impl ExecView {
    pub(crate) fn of(v: &Value) -> Self {
        serde_json::from_value(v.clone()).unwrap_or_default()
    }
}

/// Le kubeconfig fusionné (`clientcmdapi.Config`), clés triées.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawConfig {
    /// `current-context`.
    pub current_context: String,
    /// Clusters par nom.
    pub clusters: BTreeMap<String, Cluster>,
    /// Utilisateurs par nom.
    pub auth_infos: BTreeMap<String, AuthInfo>,
    /// Contextes par nom.
    pub contexts: BTreeMap<String, Context>,
}

impl RawConfig {
    /// `clientcmd.LoadFromFile` : un seul fichier, chemins laissés tels quels (non résolus).
    ///
    /// # Errors
    /// Fichier absent, illisible ou invalide.
    pub fn load_file(path: &Path) -> Result<Self, Error> {
        load_from_file(path).map_err(|e| Error::Config(e.text()))
    }
}

#[derive(Deserialize)]
struct Named {
    #[serde(default, deserialize_with = "nullable")]
    name: String,
    #[serde(flatten)]
    rest: BTreeMap<String, Value>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FileV1 {
    #[serde(rename = "current-context", deserialize_with = "nullable")]
    current_context: String,
    #[serde(deserialize_with = "nullable")]
    clusters: Vec<Named>,
    #[serde(deserialize_with = "nullable")]
    users: Vec<Named>,
    #[serde(deserialize_with = "nullable")]
    contexts: Vec<Named>,
}

/// Erreur de lecture d'un fichier : absent (ignoré dans `KUBECONFIG`) ou autre.
pub(crate) enum LoadError {
    NotFound(String),
    Other(String),
}

impl LoadError {
    fn text(self) -> String {
        match self {
            Self::NotFound(s) | Self::Other(s) => s,
        }
    }
}

/// Lit un fichier en `Value` : vide ou `null` donnent un objet vide.
fn read_value(path: &Path) -> Result<Value, LoadError> {
    let text = fs::read_to_string(path).map_err(|e| {
        let msg = gocompat::path_error("open", path, &e);
        if e.kind() == io::ErrorKind::NotFound {
            LoadError::NotFound(msg)
        } else {
            LoadError::Other(msg)
        }
    })?;
    if text.is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    let v: Value =
        serde_saphyr::from_str(&text).map_err(|e| LoadError::Other(format!("yaml: {e}")))?;
    Ok(if v.is_null() {
        Value::Object(serde_json::Map::new())
    } else {
        v
    })
}

fn to_map<T>(
    list: Vec<Named>,
    key: &str,
    origin: &str,
    go_types: &str,
) -> Result<BTreeMap<String, T>, String>
where
    T: for<'de> Deserialize<'de> + Default + WithOrigin,
{
    let mut out = BTreeMap::new();
    for named in list {
        let body = named.rest.get(key).cloned().unwrap_or(Value::Null);
        let mut v: T = if body.is_null() {
            T::default()
        } else {
            serde_json::from_value(body)
                .map_err(|e| format!("{key} {}: {e}", gocompat::quote(&named.name)))?
        };
        v.set_origin(origin);
        if out.contains_key(&named.name) {
            // Go ajoute la liste entière en syntaxe de struct Go ; elle n'est pas reproduite.
            return Err(format!(
                "error converting {go_types}: duplicate name {} in list",
                gocompat::quote(&named.name)
            ));
        }
        out.insert(named.name, v);
    }
    Ok(out)
}

pub(crate) trait WithOrigin {
    fn set_origin(&mut self, origin: &str);
}

impl WithOrigin for Cluster {
    fn set_origin(&mut self, origin: &str) {
        origin.clone_into(&mut self.location_of_origin);
    }
}

impl WithOrigin for AuthInfo {
    fn set_origin(&mut self, origin: &str) {
        origin.clone_into(&mut self.location_of_origin);
        // `SetDefaults_ExecConfig` : les vieilles versions de l'API exec sont interactives si possible.
        if let Some(Value::Object(exec)) = &mut self.exec {
            let mode_empty = exec
                .get("interactiveMode")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty);
            let old_api = matches!(
                exec.get("apiVersion").and_then(Value::as_str),
                Some(
                    "client.authentication.k8s.io/v1beta1"
                        | "client.authentication.k8s.io/v1alpha1"
                )
            );
            if mode_empty && old_api {
                exec.insert(
                    "interactiveMode".to_owned(),
                    Value::String("IfAvailable".to_owned()),
                );
            }
        }
    }
}

impl WithOrigin for Context {
    fn set_origin(&mut self, origin: &str) {
        origin.clone_into(&mut self.location_of_origin);
    }
}

/// `clientcmd.LoadFromFile` : un fichier, sans résolution des chemins.
pub(crate) fn load_from_file(path: &Path) -> Result<RawConfig, LoadError> {
    let v = read_value(path)?;
    let file: FileV1 = serde_json::from_value(v).map_err(|e| LoadError::Other(e.to_string()))?;
    let origin = path.to_string_lossy().into_owned();
    Ok(RawConfig {
        current_context: file.current_context,
        clusters: to_map(
            file.clusters,
            "cluster",
            &origin,
            "*[]NamedCluster into *map[string]*api.Cluster",
        )
        .map_err(LoadError::Other)?,
        auth_infos: to_map(
            file.users,
            "user",
            &origin,
            "*[]NamedAuthInfo into *map[string]*api.AuthInfo",
        )
        .map_err(LoadError::Other)?,
        contexts: to_map(
            file.contexts,
            "context",
            &origin,
            "*[]NamedContext into *map[string]*api.Context",
        )
        .map_err(LoadError::Other)?,
    })
}

/// `ClientConfigLoadingRules` : `--kubeconfig` explicite, sinon la liste de `KUBECONFIG`.
#[derive(Clone, Debug)]
pub(crate) struct LoadingRules {
    explicit: String,
    precedence: Vec<PathBuf>,
    cwd: PathBuf,
}

impl LoadingRules {
    pub(crate) fn new(env: &KubeEnv, explicit: &str) -> Self {
        let mut precedence = Vec::new();
        match env.kubeconfig.as_ref().filter(|v| !v.is_empty()) {
            Some(list) => {
                for p in std::env::split_paths(list) {
                    if !precedence.contains(&p) {
                        precedence.push(p);
                    }
                }
            }
            None => precedence.push(
                env.home
                    .clone()
                    .unwrap_or_default()
                    .join(".kube")
                    .join("config"),
            ),
        }
        Self {
            explicit: explicit.to_owned(),
            precedence,
            cwd: env.cwd.clone().unwrap_or_default(),
        }
    }

    /// `ClientConfigLoadingRules.Load`.
    pub(crate) fn load(&self) -> Result<RawConfig, Error> {
        let files: Vec<PathBuf> = if self.explicit.is_empty() {
            self.precedence.clone()
        } else {
            let p = PathBuf::from(&self.explicit);
            if let Err(e) = fs::metadata(&p)
                && e.kind() == io::ErrorKind::NotFound
            {
                return Err(Error::Config(gocompat::path_error("stat", &p, &e)));
            }
            vec![p]
        };

        let mut errs = Vec::new();
        let mut merged = RawConfig::default();
        for f in files.iter().filter(|f| !f.as_os_str().is_empty()) {
            match load_from_file(f) {
                Ok(c) => merge_first_wins(&mut merged, c),
                Err(LoadError::NotFound(_)) => {}
                Err(LoadError::Other(e)) => {
                    errs.push(format!(
                        "error loading config file \"{}\": {e}",
                        f.display()
                    ));
                }
            }
        }
        if !errs.is_empty() {
            return Err(Error::Config(aggregate(&errs)));
        }
        self.resolve_local_paths(&mut merged);
        Ok(merged)
    }

    /// `ResolveLocalPaths` : chemins relatifs résolus depuis le dossier du fichier d'origine.
    fn resolve_local_paths(&self, c: &mut RawConfig) {
        let base = |origin: &str| -> PathBuf {
            let dir = Path::new(origin)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            gocompat::abs(&self.cwd, &dir)
        };
        let resolve = |base: &Path, s: &mut String| {
            if !s.is_empty() && !Path::new(s.as_str()).is_absolute() {
                *s = gocompat::clean(&base.join(s.as_str()).to_string_lossy());
            }
        };
        for cl in c
            .clusters
            .values_mut()
            .filter(|c| !c.location_of_origin.is_empty())
        {
            let b = base(&cl.location_of_origin);
            resolve(&b, &mut cl.certificate_authority);
        }
        for au in c
            .auth_infos
            .values_mut()
            .filter(|a| !a.location_of_origin.is_empty())
        {
            let b = base(&au.location_of_origin);
            resolve(&b, &mut au.client_certificate);
            resolve(&b, &mut au.client_key);
            resolve(&b, &mut au.token_file);
            if let Some(Value::Object(exec)) = &mut au.exec
                && let Some(Value::String(cmd)) = exec.get_mut("command")
                && cmd.contains(std::path::MAIN_SEPARATOR)
            {
                resolve(&b, cmd);
            }
        }
    }

    /// `GetDefaultFilename` : le fichier explicite, sinon le premier existant, sinon le premier listé.
    pub(crate) fn default_filename(&self) -> String {
        if !self.explicit.is_empty() {
            return self.explicit.clone();
        }
        if let Some(p) = self.precedence.iter().find(|p| fs::metadata(p).is_ok()) {
            return p.to_string_lossy().into_owned();
        }
        self.precedence
            .first()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// `ModifyConfig`, réduit à ce que k9s change : les contextes (suppression, renommage).
    /// Chaque contexte ajouté, changé ou retiré est réécrit dans son fichier d'origine.
    pub(crate) fn modify_contexts(&self, new: &RawConfig) -> Result<(), Error> {
        let starting = self.load()?;
        if starting == *new {
            return Ok(());
        }
        let mut seen: BTreeMap<String, Value> = BTreeMap::new();
        for (key, ctx) in &new.contexts {
            if starting.contexts.get(key) == Some(ctx) {
                continue;
            }
            let dest = self.destination(&ctx.location_of_origin);
            let file = match seen.remove(&dest) {
                Some(v) => v,
                None => config_from_file(Path::new(&dest))?,
            };
            let body = serde_json::to_value(ctx).map_err(|e| Error::Config(e.to_string()))?;
            seen.insert(
                dest,
                set_named(file, "contexts", "context", key, Some(body)),
            );
        }
        for (dest, file) in &seen {
            write_value(Path::new(dest), file)?;
        }
        for (key, ctx) in &starting.contexts {
            if new.contexts.contains_key(key) {
                continue;
            }
            let dest = self.destination(&ctx.location_of_origin);
            let file = config_from_file(Path::new(&dest))?;
            write_value(
                Path::new(&dest),
                &set_named(file, "contexts", "context", key, None),
            )?;
        }
        Ok(())
    }

    fn destination(&self, origin: &str) -> String {
        if origin.is_empty() {
            self.default_filename()
        } else {
            origin.to_owned()
        }
    }
}

fn merge_first_wins(dst: &mut RawConfig, src: RawConfig) {
    if dst.current_context.is_empty() {
        dst.current_context = src.current_context;
    }
    for (k, v) in src.clusters {
        dst.clusters.entry(k).or_insert(v);
    }
    for (k, v) in src.auth_infos {
        dst.auth_infos.entry(k).or_insert(v);
    }
    for (k, v) in src.contexts {
        dst.contexts.entry(k).or_insert(v);
    }
}

/// `utilerrors.NewAggregate(...).Error()` : un seul message tel quel, sinon `[a, b]` sans doublons.
pub(crate) fn aggregate(errs: &[String]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for e in errs {
        if !seen.contains(&e.as_str()) {
            seen.push(e);
        }
    }
    match seen.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        many => format!("[{}]", many.join(", ")),
    }
}

/// `getConfigFromFile` : un fichier absent donne une config vide.
fn config_from_file(path: &Path) -> Result<Value, Error> {
    // Valide le fichier comme Go (doublons, types) avant d'y toucher.
    match load_from_file(path) {
        Ok(_) | Err(LoadError::NotFound(_)) => {}
        Err(e @ LoadError::Other(_)) => return Err(Error::Config(e.text())),
    }
    match read_value(path) {
        Ok(v) => Ok(v),
        Err(LoadError::NotFound(_)) => Ok(Value::Object(serde_json::Map::new())),
        Err(e @ LoadError::Other(_)) => Err(Error::Config(e.text())),
    }
}

/// Remplace (`Some`) ou retire (`None`) l'entrée `name` de la liste `list` d'un fichier.
fn set_named(mut file: Value, list: &str, field: &str, name: &str, body: Option<Value>) -> Value {
    if !file.is_object() {
        file = Value::Object(serde_json::Map::new());
    }
    let Value::Object(obj) = &mut file else {
        return file;
    };
    let entries = obj
        .entry(list.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !entries.is_array() {
        *entries = Value::Array(Vec::new());
    }
    if let Value::Array(items) = entries {
        let is_named = |v: &Value| v.get("name").and_then(Value::as_str) == Some(name);
        match body {
            Some(body) => match items.iter_mut().find(|v| is_named(v)) {
                Some(Value::Object(item)) => {
                    item.insert(field.to_owned(), body);
                }
                _ => {
                    let mut item = serde_json::Map::new();
                    item.insert("name".to_owned(), Value::String(name.to_owned()));
                    item.insert(field.to_owned(), body);
                    items.push(Value::Object(item));
                }
            },
            None => items.retain(|v| !is_named(v)),
        }
    }
    file
}

/// `WriteToFile` : crée le dossier au besoin, fichier en 0600 s'il est nouveau.
fn write_value(path: &Path, v: &Value) -> Result<(), Error> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let text = serde_saphyr::to_string(v).map_err(|e| Error::Config(e.to_string()))?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)
            .map_err(|e| Error::Config(gocompat::path_error("mkdir", dir, &e)))?;
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| Error::Config(gocompat::path_error("open", path, &e)))?;
    f.write_all(text.as_bytes())
        .map_err(|e| Error::Config(gocompat::path_error("write", path, &e)))
}
