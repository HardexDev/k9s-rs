//! Config par contexte (`internal/config/data`) : `clusters/<cluster>/<contexte>/config.yaml`.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use thiserror::Error;

use crate::go_yaml_struct;
use crate::gopath::join;
use crate::kube::{self, Connection, KubeContext};
use crate::paths::{
    DEFAULT_DIR_MOD, MAIN_CONFIG_FILE, ensure_dir_path, sanitize_context_subpath, write_file_atomic,
};
use crate::schema::{SchemaKind, Validator};
use crate::yaml::{self, YamlError};

/// Nombre maximal de namespaces favoris.
pub const MAX_FAVORITES_NS: usize = 9;
/// Vue par défaut.
pub const DEFAULT_VIEW: &str = "po";
/// Variable qui force la feature gate `nodeShell`.
pub const ENV_FG_NODE_SHELL: &str = "K9S_FEATURE_GATE_NODE_SHELL";

/// Namespace actif et favoris (`data.Namespace`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Namespace {
    /// Namespace actif.
    pub active: String,
    /// Favoris figés.
    pub lock_favorites: bool,
    /// Favoris (touches 0-9).
    pub favorites: Vec<String>,
}
go_yaml_struct!(Namespace {
    active => "active",
    lock_favorites => "lockFavorites",
    favorites => "favorites",
});

impl Namespace {
    /// `NewNamespace`.
    #[must_use]
    pub fn new() -> Self {
        Self::new_active(kube::DEFAULT_NAMESPACE)
    }

    /// `NewActiveNamespace` : namespace vide → `default`.
    #[must_use]
    pub fn new_active(n: &str) -> Self {
        let n = if n == kube::BLANK_NAMESPACE {
            kube::DEFAULT_NAMESPACE
        } else {
            n
        };
        Self {
            active: n.to_owned(),
            lock_favorites: false,
            favorites: vec![kube::DEFAULT_NAMESPACE.to_owned()],
        }
    }

    /// `merge` : ajoute les favoris de l'ancienne config, sauf si les favoris sont figés.
    pub fn merge(&mut self, old: &Self) {
        if self.lock_favorites {
            return;
        }
        for fav in &old.favorites {
            if !self.favorites.contains(fav) {
                self.favorites.push(fav.clone());
            }
        }
        self.trim_fav_ns();
    }

    /// `Validate` : retire les favoris invalides si le namespace actif est valide.
    ///
    /// Reproduit la boucle Go qui retire des éléments pendant le parcours du slice.
    pub fn validate(&mut self, conn: Option<&dyn Connection>) {
        let Some(conn) = conn else { return };
        if !conn.is_valid_namespace(&self.active) {
            return;
        }
        let mut backing = self.favorites.clone();
        let mut len = backing.len();
        for i in 0..backing.len() {
            let ns = backing[i].clone();
            if conn.is_valid_namespace(&ns) || self.lock_favorites {
                continue;
            }
            if let Some(victim) = backing[..len].iter().position(|f| *f == ns) {
                // `append(f[:victim], f[victim+1:]...)` : décalage en place, la dernière case
                // garde son ancienne valeur.
                for j in victim..len - 1 {
                    backing[j] = backing[j + 1].clone();
                }
                len -= 1;
            }
        }
        backing.truncate(len);
        self.favorites = backing;
        self.trim_fav_ns();
    }

    /// `SetActive` : vide → `all` ; ajoute le namespace aux favoris.
    pub fn set_active(&mut self, ns: &str) {
        let ns = if ns == kube::BLANK_NAMESPACE {
            kube::NAMESPACE_ALL
        } else {
            ns
        };
        self.active = ns.to_owned();
        if !ns.is_empty() && !self.lock_favorites {
            self.add_fav_ns(ns);
        }
    }

    fn add_fav_ns(&mut self, ns: &str) {
        if self.favorites.iter().any(|f| f == ns) {
            return;
        }
        let mut nfv = Vec::with_capacity(MAX_FAVORITES_NS);
        nfv.push(ns.to_owned());
        nfv.extend(self.favorites.iter().take(MAX_FAVORITES_NS - 1).cloned());
        self.favorites = nfv;
    }

    fn trim_fav_ns(&mut self) {
        self.favorites.truncate(MAX_FAVORITES_NS);
    }
}

/// Dernière vue (`data.View`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// Commande de la vue active.
    pub active: String,
}
go_yaml_struct!(View { active => "active" });

impl View {
    /// `NewView`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            active: DEFAULT_VIEW.to_owned(),
        }
    }

    /// `Validate` : vide → `po`.
    pub fn validate(&mut self) {
        if self.active.is_empty() {
            DEFAULT_VIEW.clone_into(&mut self.active);
        }
    }
}

/// Fonctions optionnelles (`data.FeatureGates`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeatureGates {
    /// Shell sur les nœuds.
    pub node_shell: bool,
}
go_yaml_struct!(FeatureGates { node_shell => "nodeShell" });

/// Proxy du contexte (`data.Proxy`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proxy {
    /// Adresse du proxy.
    pub address: String,
}
go_yaml_struct!(Proxy { address => "address" });

/// Config d'un contexte (`data.Context`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Context {
    /// Cluster du contexte.
    pub cluster_name: String,
    /// Lecture seule propre au contexte.
    pub read_only: Option<bool>,
    /// Skin propre au contexte.
    pub skin: String,
    /// Logo propre au contexte.
    pub logo: String,
    /// Namespaces.
    pub namespace: Option<Namespace>,
    /// Dernière vue.
    pub view: Option<View>,
    /// Feature gates.
    pub feature_gates: FeatureGates,
    /// Proxy.
    pub proxy: Option<Proxy>,
}
go_yaml_struct!(Context {
    cluster_name => "cluster" [omitempty],
    read_only => "readOnly" [omitempty],
    skin => "skin" [omitempty],
    logo => "logo" [omitempty],
    namespace => "namespace",
    view => "view",
    feature_gates => "featureGates",
    proxy => "proxy",
});

impl Context {
    /// `NewContext`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            namespace: Some(Namespace::new()),
            view: Some(View::new()),
            ..Self::default()
        }
    }

    /// `NewContextFromConfig`.
    #[must_use]
    pub fn from_kube(ct: &KubeContext) -> Self {
        Self {
            namespace: Some(Namespace::new_active(&ct.namespace)),
            cluster_name: ct.cluster.clone(),
            ..Self::new()
        }
    }

    fn merge(&mut self, old: &Self) {
        let Some(old_ns) = &old.namespace else { return };
        self.namespace
            .get_or_insert_with(Namespace::new)
            .merge(old_ns);
    }

    /// `Validate`. `node_shell_env` est la valeur de `K9S_FEATURE_GATE_NODE_SHELL`.
    pub fn validate(&mut self, conn: Option<&dyn Connection>, cluster: &str, node_shell_env: &str) {
        cluster.clone_into(&mut self.cluster_name);
        if !node_shell_env.is_empty() {
            self.feature_gates.node_shell = node_shell_env == "true";
        }
        self.namespace
            .get_or_insert_with(Namespace::new)
            .validate(conn);
        self.view.get_or_insert_with(View::new).validate();
    }

    /// Namespace (créé s'il manque).
    pub fn namespace_mut(&mut self) -> &mut Namespace {
        self.namespace.get_or_insert_with(Namespace::new)
    }

    /// Vue (créée si elle manque).
    pub fn view_mut(&mut self) -> &mut View {
        self.view.get_or_insert_with(View::new)
    }
}

/// Fichier de config d'un contexte (`data.Config`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextConfig {
    /// Clé `k9s`.
    pub context: Option<Context>,
}
go_yaml_struct!(ContextConfig { context => "k9s" });

impl ContextConfig {
    /// `NewConfig`.
    #[must_use]
    pub fn from_kube(ct: &KubeContext) -> Self {
        Self {
            context: Some(Context::from_kube(ct)),
        }
    }

    /// `Logo`.
    #[must_use]
    pub fn logo(&self) -> &str {
        self.context.as_ref().map_or("", |c| c.logo.as_str())
    }

    /// `Merge` : reprend les favoris de `old`.
    pub fn merge(&mut self, old: &Self) {
        if let (Some(c), Some(o)) = (&mut self.context, &old.context) {
            c.merge(o);
        }
    }

    /// `Validate`.
    pub fn validate(&mut self, conn: Option<&dyn Connection>, cluster: &str, node_shell_env: &str) {
        self.context
            .get_or_insert_with(Context::new)
            .validate(conn, cluster, node_shell_env);
    }

    /// Contexte (créé s'il manque).
    pub fn context_mut(&mut self) -> &mut Context {
        self.context.get_or_insert_with(Context::new)
    }
}

/// Erreurs de la config par contexte.
#[derive(Debug, Error)]
pub enum ContextError {
    /// Erreur d'entrée-sortie.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// YAML illisible, avec le contenu du fichier comme en Go.
    #[error("context-config yaml load failed: {0}\n{1}")]
    Yaml(YamlError, String),
}

/// Les fichiers déjà écrits pendant la session (ADR-031) : la première écriture d'un fichier
/// existant le copie d'abord en `<fichier>.bak`, les suivantes ne touchent plus la copie. Le
/// `.bak` garde donc l'état d'avant la session.
#[derive(Debug, Clone, Default)]
pub struct Backups(Arc<Mutex<HashSet<String>>>);

impl Backups {
    /// Suffixe de la copie.
    pub const SUFFIX: &str = ".bak";

    /// À appeler avant d'écrire `path`.
    ///
    /// # Errors
    /// Copie impossible : le fichier ne doit alors pas être écrit.
    pub fn before_write(&self, path: &str) -> io::Result<()> {
        let mut seen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.contains(path) {
            return Ok(());
        }
        match fs::metadata(path) {
            Ok(_) => {
                fs::copy(path, format!("{path}{}", Self::SUFFIX))?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        seen.insert(path.to_owned());
        Ok(())
    }
}

/// Dossier des configs de contexte (`data.Dir`).
#[derive(Debug, Clone)]
pub struct Dir {
    root: String,
    write: bool,
    backups: Backups,
}

impl Dir {
    /// `NewDir`, avec sa propre session de copies `.bak`.
    #[must_use]
    pub fn new(root: &str) -> Self {
        Self {
            root: root.to_owned(),
            write: true,
            backups: Backups::default(),
        }
    }

    /// Partage la session de copies `.bak` (une par processus).
    #[must_use]
    pub fn with_backups(mut self, backups: Backups) -> Self {
        self.backups = backups;
        self
    }

    /// Dossier en lecture seule : une config de contexte absente est générée en mémoire sans
    /// être écrite, et [`Dir::save`] n'écrit rien.
    #[must_use]
    pub const fn read_only(mut self, read_only: bool) -> Self {
        self.write = !read_only;
        self
    }

    /// Chemin du fichier de config d'un contexte.
    #[must_use]
    pub fn path(&self, context_name: &str, cluster: &str) -> String {
        join(&[
            &self.root,
            &sanitize_context_subpath(cluster, context_name),
            MAIN_CONFIG_FILE,
        ])
    }

    /// `Load` : lit la config du contexte, ou la crée si le fichier manque ou est vide.
    ///
    /// # Errors
    /// Droits insuffisants, erreur d'écriture ou YAML illisible.
    pub fn load(
        &self,
        context_name: &str,
        ct: &KubeContext,
        validator: &Validator,
    ) -> Result<ContextConfig, ContextError> {
        let path = self.path(context_name, &ct.cluster);
        match fs::metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err(e.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.gen_config(&path, ct, validator),
            Ok(m) if m.len() == 0 => self.gen_config(&path, ct, validator),
            Err(e) => Err(e.into()),
            Ok(_) => Self::load_config(&path, validator),
        }
    }

    fn gen_config(
        &self,
        path: &str,
        ct: &KubeContext,
        validator: &Validator,
    ) -> Result<ContextConfig, ContextError> {
        let mut cfg = ContextConfig::from_kube(ct);
        self.save(path, &mut cfg, validator)?;
        Ok(cfg)
    }

    /// `Save` : fusionne les favoris de la config sur disque puis écrit (`0600`). L'écriture se
    /// fait d'un bloc, après une copie `.bak` à la première écriture de la session (ADR-031).
    ///
    /// # Errors
    /// Erreur de création du dossier, de copie ou d'écriture.
    pub fn save(
        &self,
        path: &str,
        c: &mut ContextConfig,
        validator: &Validator,
    ) -> Result<(), ContextError> {
        if !self.write {
            return Ok(());
        }
        if let Ok(old) = Self::load_config(path, validator) {
            c.merge(&old);
        }
        ensure_dir_path(path, DEFAULT_DIR_MOD)?;
        self.backups.before_write(path)?;
        write_file_atomic(path, yaml::marshal(c).as_bytes())?;
        Ok(())
    }

    /// `loadConfig` : l'échec du schéma n'est qu'un avertissement, comme en Go.
    ///
    /// # Errors
    /// Erreur de lecture ou YAML illisible.
    pub fn load_config(path: &str, validator: &Validator) -> Result<ContextConfig, ContextError> {
        let bb = fs::read(Path::new(path))?;
        let _schema_warning = validator.validate(SchemaKind::Context, &bb);
        let mut cfg = ContextConfig::default();
        yaml::unmarshal(&bb, &mut cfg)
            .map_err(|e| ContextError::Yaml(e, String::from_utf8_lossy(&bb).into_owned()))?;
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AllValid;
    impl Connection for AllValid {
        fn is_valid_namespace(&self, _: &str) -> bool {
            true
        }
    }

    #[test]
    fn set_active_favorites() {
        let mut ns = Namespace::new();
        for (n, fav) in [
            ("all", vec!["all", "default"]),
            ("ns1", vec!["ns1", "all", "default"]),
            ("ns2", vec!["ns2", "ns1", "all", "default"]),
        ] {
            ns.set_active(n);
            assert_eq!(ns.active, n);
            assert_eq!(ns.favorites, fav);
        }
    }

    #[test]
    fn validate_max_ns() {
        let mut ns = Namespace::new();
        ns.favorites = [
            "ns9", "ns8", "ns7", "ns6", "ns5", "ns4", "ns3", "ns2", "ns1", "all", "default",
        ]
        .map(String::from)
        .to_vec();
        ns.validate(Some(&AllValid));
        assert_eq!(ns.favorites.len(), MAX_FAVORITES_NS);
    }

    #[test]
    fn merge_like_go() {
        let mk = |a: &str, lock: bool, f: &[&str]| Context {
            namespace: Some(Namespace {
                active: a.into(),
                lock_favorites: lock,
                favorites: f.iter().map(|s| (*s).to_owned()).collect(),
            }),
            ..Context::default()
        };
        let mut c1 = mk("ns1", false, &["ns1", "ns2", "ns3"]);
        c1.merge(&mk("ns10", false, &["ns10", "ns11", "ns12"]));
        assert_eq!(
            c1,
            mk("ns1", false, &["ns1", "ns2", "ns3", "ns10", "ns11", "ns12"])
        );
        let mut c1 = mk("ns1", true, &["ns1", "ns2", "ns3"]);
        c1.merge(&mk("ns10", false, &["ns10"]));
        assert_eq!(c1, mk("ns1", true, &["ns1", "ns2", "ns3"]));
        let mut c1 = Context::new();
        c1.merge(&Context::default());
        assert_eq!(c1, Context::new());
    }

    #[test]
    fn view_validate() {
        let mut v = View::default();
        v.validate();
        assert_eq!(v.active, "po");
    }
}
