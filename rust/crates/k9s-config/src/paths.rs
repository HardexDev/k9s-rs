//! Emplacements des fichiers de k9s (`internal/config/files.go`, `helpers.go`,
//! `data/helpers.go`) et calcul XDG d'`adrg/xdg` sous Linux.
//!
//! ADR-012 : pas de variables globales. [`Env`] porte les variables d'environnement et
//! l'identité, [`Locations::resolve`] calcule les chemins sans toucher au disque, et
//! [`Locations::ensure`] crée les dossiers comme le font `InitLocs` et `InitLogLoc`.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use crate::gopath::{dir, is_abs, join};

/// Variable qui remplace le dossier de config.
pub const K9S_ENV_CONFIG_DIR: &str = "K9S_CONFIG_DIR";
/// Variable qui remplace le dossier des logs.
pub const K9S_ENV_LOGS_DIR: &str = "K9S_LOGS_DIR";
/// Nom de l'application.
pub const APP_NAME: &str = "k9s";
/// Nom du fichier de logs.
pub const K9S_LOGS_FILE: &str = "k9s.log";
/// Fichier de config principal (global et par contexte).
pub const MAIN_CONFIG_FILE: &str = "config.yaml";
/// Droits des dossiers créés par k9s.
pub const DEFAULT_DIR_MOD: u32 = 0o744;
/// Droits des fichiers écrits par k9s.
pub const DEFAULT_FILE_MOD: u32 = 0o600;
/// Droits des dossiers créés par `adrg/xdg` (`os.ModeDir|0o700`).
const XDG_DIR_MOD: u32 = 0o700;

/// Modèle `aliases.yaml` écrit au premier lancement.
pub const ALIASES_TPL: &[u8] = include_bytes!("../templates/aliases.yaml");
/// Modèle `hotkeys.yaml` écrit au premier lancement.
pub const HOTKEYS_TPL: &[u8] = include_bytes!("../templates/hotkeys.yaml");
/// Modèle `benchmarks.yaml` d'un contexte.
pub const BENCHMARKS_TPL: &[u8] = include_bytes!("../templates/benchmarks.yaml");
/// Skin par défaut.
pub const STOCK_SKIN_TPL: &[u8] = include_bytes!("../templates/stock-skin.yaml");

/// Environnement du processus, injecté au lieu de lire `std::env` partout (ADR-012).
#[derive(Debug, Clone, Default)]
pub struct Env {
    vars: HashMap<String, String>,
    /// Nom de l'utilisateur courant (`user.Current().Username`).
    pub username: String,
}

impl Env {
    /// Environnement explicite (tests, oracle).
    #[must_use]
    pub fn new<K: Into<String>, V: Into<String>>(
        vars: impl IntoIterator<Item = (K, V)>,
        username: &str,
    ) -> Self {
        Self {
            vars: vars
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            username: username.to_owned(),
        }
    }

    /// Environnement du processus. Le nom d'utilisateur vient de `/etc/passwd` pour l'uid
    /// courant, comme `user.Current()` sans cgo ; à défaut `$USER` puis `$LOGNAME`
    /// (`MustK9sUser`).
    #[must_use]
    pub fn from_process() -> Self {
        let vars: HashMap<String, String> = std::env::vars().collect();
        let username = current_username()
            .or_else(|| vars.get("USER").filter(|u| !u.is_empty()).cloned())
            .or_else(|| vars.get("LOGNAME").filter(|u| !u.is_empty()).cloned())
            .unwrap_or_default();
        Self { vars, username }
    }

    /// `os.Getenv` : chaîne vide si absente.
    #[must_use]
    pub fn get(&self, k: &str) -> &str {
        self.vars.get(k).map_or("", String::as_str)
    }

    /// `isEnvSet` : présente et non vide.
    #[must_use]
    pub fn is_set(&self, k: &str) -> bool {
        !self.get(k).is_empty()
    }

    /// `pathutil.UserHomeDir` d'adrg/xdg : `$HOME` ou `/`.
    #[must_use]
    pub fn home(&self) -> String {
        match self.get("HOME") {
            "" => "/".into(),
            h => h.to_owned(),
        }
    }

    /// `os.TempDir()` : `$TMPDIR` ou `/tmp`.
    #[must_use]
    pub fn temp_dir(&self) -> String {
        match self.get("TMPDIR") {
            "" => "/tmp".into(),
            t => t.to_owned(),
        }
    }

    /// `os.Environ` : toutes les variables, triées par nom (l'environnement d'un enfant).
    #[must_use]
    pub fn vars(&self) -> Vec<(String, String)> {
        let mut vv: Vec<(String, String)> = self
            .vars
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        vv.sort();
        vv
    }
}

fn current_username() -> Option<String> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let uid = status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .to_owned();
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|l| {
        let mut f = l.split(':');
        let name = f.next()?;
        let _pw = f.next()?;
        (f.next()? == uid).then(|| name.to_owned())
    })
}

/// Dossiers de base XDG tels qu'`adrg/xdg` les calcule sous Linux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XdgDirs {
    /// `XDG_DATA_HOME`.
    pub data_home: String,
    /// `XDG_DATA_DIRS`.
    pub data_dirs: Vec<String>,
    /// `XDG_CONFIG_HOME`.
    pub config_home: String,
    /// `XDG_CONFIG_DIRS`.
    pub config_dirs: Vec<String>,
    /// `XDG_STATE_HOME`.
    pub state_home: String,
}

fn expand_home(p: &str, home: &str) -> String {
    if p.is_empty() || home.is_empty() {
        return p.to_owned();
    }
    if let Some(rest) = p.strip_prefix('~') {
        return join(&[home, rest]);
    }
    if let Some(rest) = p.strip_prefix("$HOME") {
        return join(&[home, rest]);
    }
    p.to_owned()
}

fn first(paths: &[String], home: &str) -> String {
    paths
        .iter()
        .map(|p| expand_home(p, home))
        .find(|p| !p.is_empty() && is_abs(p))
        .unwrap_or_default()
}

fn unique(paths: &[String], home: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let p = expand_home(p, home);
        if !p.is_empty() && is_abs(&p) && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

impl XdgDirs {
    /// `xdg.Reload()` sous Linux.
    #[must_use]
    pub fn resolve(env: &Env) -> Self {
        let home = env.home();
        let env_path = |name: &str, fallback: String| {
            let d = expand_home(env.get(name), &home);
            if !d.is_empty() && is_abs(&d) {
                d
            } else {
                first(&[fallback], &home)
            }
        };
        let env_list = |name: &str, fallback: &[&str]| {
            let v = env.get(name);
            let list: Vec<String> = if v.is_empty() {
                Vec::new()
            } else {
                v.split(':').map(str::to_owned).collect()
            };
            let dirs = unique(&list, &home);
            if dirs.is_empty() {
                unique(
                    &fallback.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
                    &home,
                )
            } else {
                dirs
            }
        };
        Self {
            data_home: env_path("XDG_DATA_HOME", join(&[&home, ".local", "share"])),
            data_dirs: env_list("XDG_DATA_DIRS", &["/usr/local/share", "/usr/share"]),
            config_home: env_path("XDG_CONFIG_HOME", join(&[&home, ".config"])),
            config_dirs: env_list("XDG_CONFIG_DIRS", &["/etc/xdg"]),
            state_home: env_path("XDG_STATE_HOME", join(&[&home, ".local", "state"])),
        }
    }
}

/// `data.SanitizeFileName` : `[:/]+` devient `-`.
#[must_use]
pub fn sanitize_file_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut in_run = false;
    for c in name.chars() {
        if c == ':' || c == '/' {
            if !in_run {
                out.push('-');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

/// `data.SanitizeContextSubpath` : `<cluster>/<context>` nettoyés.
#[must_use]
pub fn sanitize_context_subpath(cluster: &str, context: &str) -> String {
    join(&[&sanitize_file_name(cluster), &sanitize_file_name(context)])
}

/// Tous les emplacements de k9s (`App*` de `files.go`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locations {
    /// `AppConfigDir`.
    pub config_dir: String,
    /// `AppConfigFile`.
    pub config_file: String,
    /// `AppHotKeysFile`.
    pub hotkeys_file: String,
    /// `AppAliasesFile`.
    pub aliases_file: String,
    /// `AppPluginsFile`.
    pub plugins_file: String,
    /// `AppViewsFile`.
    pub views_file: String,
    /// `AppJumpsFile`.
    pub jumps_file: String,
    /// `AppSkinsDir`.
    pub skins_dir: String,
    /// `AppDumpsDir`.
    pub dumps_dir: String,
    /// `AppBenchmarksDir`.
    pub benchmarks_dir: String,
    /// `AppContextsDir`.
    pub contexts_dir: String,
    /// Dossier des logs (`InitLogLoc`).
    pub log_dir: String,
    /// `AppLogFile`.
    pub log_file: String,
    /// Dossiers de plugins parcourus en plus (`xdg.DataDirs`, `DataHome`, `ConfigHome`).
    pub plugin_dirs: Vec<String>,
    /// Dossiers XDG utilisés.
    pub xdg: XdgDirs,
    /// Vrai si `K9S_CONFIG_DIR` fixe la config.
    pub from_config_env: bool,
    /// Vrai si le dossier des logs vient de `xdg.StateFile`.
    pub log_from_xdg: bool,
}

impl Locations {
    /// Calcule les emplacements sans toucher au disque (`InitLocs` + `InitLogLoc`).
    ///
    /// Écart connu : `adrg/xdg` passe à `XDG_CONFIG_DIRS` / `XDG_DATA_DIRS` si le dossier
    /// `*_HOME` ne peut pas être créé ; ici on prend toujours le dossier `*_HOME`.
    #[must_use]
    pub fn resolve(env: &Env) -> Self {
        let xdg = XdgDirs::resolve(env);
        let from_config_env = env.is_set(K9S_ENV_CONFIG_DIR);
        let (config_dir, config_file, skins, dumps, bench, contexts) = if from_config_env {
            let c = env.get(K9S_ENV_CONFIG_DIR).to_owned();
            (
                c.clone(),
                join(&[&c, MAIN_CONFIG_FILE]),
                join(&[&c, "skins"]),
                join(&[&c, "screen-dumps"]),
                join(&[&c, "benchmarks"]),
                join(&[&c, "clusters"]),
            )
        } else {
            let c = join(&[&xdg.config_home, APP_NAME]);
            (
                c.clone(),
                join(&[&xdg.config_home, APP_NAME, MAIN_CONFIG_FILE]),
                join(&[&c, "skins"]),
                join(&[&xdg.state_home, APP_NAME, "screen-dumps"]),
                join(&[&xdg.state_home, APP_NAME, "benchmarks"]),
                join(&[&xdg.data_home, APP_NAME, "clusters"]),
            )
        };
        let log_dir = if env.is_set(K9S_ENV_LOGS_DIR) {
            env.get(K9S_ENV_LOGS_DIR).to_owned()
        } else if from_config_env {
            user_tmp_dir(env)
        } else {
            join(&[&xdg.state_home, APP_NAME])
        };
        let mut plugin_dirs: Vec<String> = xdg.data_dirs.clone();
        plugin_dirs.push(xdg.data_home.clone());
        plugin_dirs.push(xdg.config_home.clone());
        let plugin_dirs = plugin_dirs
            .iter()
            .map(|d| join(&[d, "k9s/plugins"]))
            .collect();
        Self {
            hotkeys_file: join(&[&config_dir, "hotkeys.yaml"]),
            aliases_file: join(&[&config_dir, "aliases.yaml"]),
            plugins_file: join(&[&config_dir, "plugins.yaml"]),
            views_file: join(&[&config_dir, "views.yaml"]),
            jumps_file: join(&[&config_dir, "jumps.yaml"]),
            log_file: join(&[&log_dir, K9S_LOGS_FILE]),
            config_dir,
            config_file,
            skins_dir: skins,
            dumps_dir: dumps,
            benchmarks_dir: bench,
            contexts_dir: contexts,
            log_from_xdg: !env.is_set(K9S_ENV_LOGS_DIR) && !from_config_env,
            log_dir,
            plugin_dirs,
            xdg,
            from_config_env,
        }
    }

    /// Crée les dossiers comme `InitLogLoc` puis `InitLocs`.
    ///
    /// # Errors
    /// Les erreurs fatales en Go : dossier des logs, `K9S_CONFIG_DIR`, dossiers XDG de base.
    /// Les autres dossiers (dumps, skins…) ne donnent qu'un avertissement en Go et sont ignorés.
    pub fn ensure(&self) -> io::Result<()> {
        if self.log_from_xdg {
            ensure_full_path(&self.xdg.state_home, XDG_DIR_MOD)?;
        }
        ensure_full_path(&self.log_dir, DEFAULT_DIR_MOD)?;
        if self.from_config_env {
            ensure_full_path(&self.config_dir, DEFAULT_DIR_MOD)?;
            for d in [
                &self.dumps_dir,
                &self.benchmarks_dir,
                &self.skins_dir,
                &self.contexts_dir,
            ] {
                let _ = ensure_full_path(d, DEFAULT_DIR_MOD);
            }
            return Ok(());
        }
        ensure_full_path(&self.xdg.config_home, XDG_DIR_MOD)?;
        ensure_full_path(&self.config_dir, XDG_DIR_MOD)?;
        let _ = ensure_full_path(&self.skins_dir, DEFAULT_DIR_MOD);
        ensure_full_path(&join(&[&self.xdg.state_home, APP_NAME]), XDG_DIR_MOD)?;
        ensure_full_path(&self.xdg.data_home, XDG_DIR_MOD)?;
        let _ = ensure_full_path(&self.contexts_dir, DEFAULT_DIR_MOD);
        Ok(())
    }

    /// `k9s-rs.yaml` : la config propre à k9s-rs, à côté de `config.yaml`, que le Go ignore
    /// (ADR-039).
    #[must_use]
    pub fn k9s_rs_file(&self) -> String {
        join(&[&self.config_dir, crate::k9s_rs::FILE_NAME])
    }

    /// `AppContextDir`.
    #[must_use]
    pub fn context_dir(&self, cluster: &str, context: &str) -> String {
        join(&[
            &self.contexts_dir,
            &sanitize_context_subpath(cluster, context),
        ])
    }

    /// `AppContextAliasesFile`.
    #[must_use]
    pub fn context_aliases_file(&self, cluster: &str, context: &str) -> String {
        join(&[&self.context_dir(cluster, context), "aliases.yaml"])
    }

    /// `AppContextPluginsFile`.
    #[must_use]
    pub fn context_plugins_file(&self, cluster: &str, context: &str) -> String {
        join(&[&self.context_dir(cluster, context), "plugins.yaml"])
    }

    /// `AppContextHotkeysFile`.
    #[must_use]
    pub fn context_hotkeys_file(&self, cluster: &str, context: &str) -> String {
        join(&[&self.context_dir(cluster, context), "hotkeys.yaml"])
    }

    /// `AppContextConfig`.
    #[must_use]
    pub fn context_config(&self, cluster: &str, context: &str) -> String {
        join(&[&self.context_dir(cluster, context), MAIN_CONFIG_FILE])
    }

    /// `DumpsDir` : dossier de dumps du contexte, créé.
    ///
    /// # Errors
    /// Erreur de création du dossier.
    pub fn dumps_dir_for(&self, cluster: &str, context: &str) -> io::Result<String> {
        let d = join(&[&self.dumps_dir, &sanitize_context_subpath(cluster, context)]);
        ensure_dir_path(&d, DEFAULT_DIR_MOD)?;
        Ok(d)
    }

    /// `EnsureBenchmarksDir`.
    ///
    /// # Errors
    /// Erreur de création du dossier.
    pub fn ensure_benchmarks_dir(&self, cluster: &str, context: &str) -> io::Result<String> {
        let d = join(&[
            &self.benchmarks_dir,
            &sanitize_context_subpath(cluster, context),
        ]);
        ensure_dir_path(&d, DEFAULT_DIR_MOD)?;
        Ok(d)
    }

    /// `EnsureBenchmarksCfgFile`.
    ///
    /// # Errors
    /// Erreur de création du dossier ou d'écriture du modèle.
    pub fn ensure_benchmarks_cfg_file(&self, cluster: &str, context: &str) -> io::Result<String> {
        let f = join(&[&self.context_dir(cluster, context), "benchmarks.yaml"]);
        ensure_template(&f, BENCHMARKS_TPL)
    }

    /// `EnsureAliasesCfgFile`.
    ///
    /// # Errors
    /// Erreur de création du dossier ou d'écriture du modèle.
    pub fn ensure_aliases_cfg_file(&self) -> io::Result<String> {
        ensure_template(&join(&[&self.config_dir, "aliases.yaml"]), ALIASES_TPL)
    }

    /// `EnsureHotkeysCfgFile`.
    ///
    /// # Errors
    /// Erreur de création du dossier ou d'écriture du modèle.
    pub fn ensure_hotkeys_cfg_file(&self) -> io::Result<String> {
        ensure_template(&join(&[&self.config_dir, "hotkeys.yaml"]), HOTKEYS_TPL)
    }

    /// `SkinFileFromName` : `stock` si le nom est vide.
    #[must_use]
    pub fn skin_file(&self, name: &str) -> String {
        let n = if name.is_empty() { "stock" } else { name };
        join(&[&self.skins_dir, &format!("{n}.yaml")])
    }
}

/// `UserTmpDir` : `<TMPDIR>/<utilisateur>/k9s`.
#[must_use]
pub fn user_tmp_dir(env: &Env) -> String {
    join(&[&env.temp_dir(), &env.username, APP_NAME])
}

fn ensure_template(f: &str, tpl: &[u8]) -> io::Result<String> {
    ensure_dir_path(f, DEFAULT_DIR_MOD)?;
    if !Path::new(f).exists() {
        write_file(f, tpl)?;
    }
    Ok(f.to_owned())
}

/// `data.EnsureFullPath` : crée le dossier et ses parents s'il n'existe pas.
///
/// # Errors
/// Erreur de création.
pub fn ensure_full_path(path: &str, mode: u32) -> io::Result<()> {
    if fs::metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(mode)
            .create(path)?;
    }
    Ok(())
}

/// `data.EnsureDirPath` : crée le dossier parent de `path`.
///
/// # Errors
/// Erreur de création.
pub fn ensure_dir_path(path: &str, mode: u32) -> io::Result<()> {
    ensure_full_path(&dir(path), mode)
}

/// Écrit un fichier avec les droits de k9s (`0600` à la création), en le tronquant.
///
/// # Errors
/// Erreur d'écriture.
pub fn write_file(path: &str, content: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut f = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(DEFAULT_FILE_MOD)
        .open(path)?;
    f.write_all(content)
}

/// Écrit un fichier d'un bloc (ADR-031) : fichier temporaire dans le même dossier, puis `rename`.
/// Un lecteur voit l'ancien contenu ou le nouveau, jamais un fichier tronqué. Les droits d'un
/// fichier existant sont gardés (Go tronque le fichier en place), sinon `0600`. Un lien
/// symbolique est suivi : c'est sa cible qui est remplacée, comme Go écrit à travers le lien.
///
/// # Errors
/// Erreur d'écriture ou de `rename` ; le fichier temporaire est alors supprimé.
pub fn write_file_atomic(path: &str, content: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let p = fs::canonicalize(path).unwrap_or_else(|_| Path::new(path).to_path_buf());
    let p = p.as_path();
    let name = p.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{path:?}: no file name"),
        )
    })?;
    let tmp = p.with_file_name(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    let mode = fs::metadata(p).map_or(DEFAULT_FILE_MOD, |m| m.permissions().mode() & 0o7777);
    let res = (|| {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(DEFAULT_FILE_MOD)
            .open(&tmp)?;
        f.write_all(content)?;
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        fs::rename(&tmp, p)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_file_name(""), "");
        assert_eq!(sanitize_file_name("bumble::bee:tuna"), "bumble-bee-tuna");
        assert_eq!(
            sanitize_file_name(
                "arn:aws:eks:us-east-1:123456789:cluster/us-east-1-app-dev-common-eks"
            ),
            "arn-aws-eks-us-east-1-123456789-cluster-us-east-1-app-dev-common-eks"
        );
    }

    #[test]
    fn xdg_defaults() {
        let env = Env::new([("HOME", "/h")], "u");
        let l = Locations::resolve(&env);
        assert_eq!(l.config_dir, "/h/.config/k9s");
        assert_eq!(l.contexts_dir, "/h/.local/share/k9s/clusters");
        assert_eq!(l.dumps_dir, "/h/.local/state/k9s/screen-dumps");
        assert_eq!(l.log_file, "/h/.local/state/k9s/k9s.log");
        assert_eq!(
            l.context_config("cl:1", "ct/2"),
            "/h/.local/share/k9s/clusters/cl-1/ct-2/config.yaml"
        );
    }

    #[test]
    fn config_env() {
        let env = Env::new([("HOME", "/h"), (K9S_ENV_CONFIG_DIR, "/c/")], "u");
        let l = Locations::resolve(&env);
        assert_eq!(l.config_dir, "/c/");
        assert_eq!(l.skins_dir, "/c/skins");
        assert_eq!(l.log_file, "/tmp/u/k9s/k9s.log");
        assert_eq!(l.skin_file(""), "/c/skins/stock.yaml");
    }
}
