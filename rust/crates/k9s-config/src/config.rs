//! `config.yaml` : chargement, fusion, surcharges, validation et sauvegarde (`config.go`).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::sync::Arc;

use thiserror::Error;

use crate::context::{
    Backups, Context, ContextConfig, ContextError, DEFAULT_VIEW, Dir, ENV_FG_NODE_SHELL,
};
use crate::duration;
use crate::go_yaml_struct;
use crate::k9s::{DEFAULT_PF_ADDRESS, ENV_PF_ADDRESS, Flags, K9s, is_bool_set};
use crate::kube::{self, Connection, KubeSettings};
use crate::paths::{DEFAULT_DIR_MOD, Env, Locations, ensure_dir_path, write_file};
use crate::schema::{SchemaKind, ValidationError, Validator};
use crate::yaml::{self, GoEncode, Out, YamlError};

/// Erreurs de la config.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Erreur d'entrée-sortie.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Erreur de la config de contexte.
    #[error(transparent)]
    Context(#[from] ContextError),
    /// Erreur du kubeconfig ou de l'activation d'un contexte (message Go).
    #[error("{0}")]
    Kube(String),
    /// Erreurs de lecture de `config.yaml` : schéma et/ou YAML (`errors.Join` en Go).
    /// La config est quand même fusionnée.
    #[error("{}", load_message(.path, .schema.as_ref(), .yaml.as_ref()))]
    Load {
        /// Fichier lu.
        path: String,
        /// Échec du schéma.
        schema: Option<ValidationError>,
        /// Échec du YAML.
        yaml: Option<YamlError>,
    },
}

fn load_message(path: &str, schema: Option<&ValidationError>, yaml: Option<&YamlError>) -> String {
    let mut parts = Vec::new();
    if let Some(e) = schema {
        parts.push(format!("k9s config file {path:?} load failed:\n{e}"));
    }
    if let Some(e) = yaml {
        parts.push(format!("main config.yaml load failed: {e}"));
    }
    parts.join("\n")
}

/// Dépendances de la config, injectées au lieu des variables globales du Go (ADR-012).
#[derive(Clone)]
pub struct Runtime {
    /// Emplacements des fichiers.
    pub locations: Arc<Locations>,
    /// Environnement.
    pub env: Arc<Env>,
    /// Validateur des schémas JSON.
    pub validator: Arc<Validator>,
    /// Accès au kubeconfig.
    pub kube: Arc<dyn KubeSettings + Send + Sync>,
    /// Connexion à l'API server, si établie.
    pub conn: Option<Arc<dyn Connection + Send + Sync>>,
    /// Écritures sur disque permises. Vrai : l'état par contexte s'écrit (ADR-031), et les
    /// autres fichiers aussi sauf [`Config::with_global_writes`]`(false)`. Faux : rien n'est créé
    /// ni écrit, l'état des contextes est gardé en mémoire.
    pub write: bool,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("locations", &self.locations)
            .field("conn", &self.conn.is_some())
            .finish_non_exhaustive()
    }
}

impl Runtime {
    fn pf_address(&self) -> &str {
        let a = self.env.get(ENV_PF_ADDRESS);
        if a.is_empty() { DEFAULT_PF_ADDRESS } else { a }
    }

    fn conn(&self) -> Option<&dyn Connection> {
        self.conn.as_deref().map(|c| c as &dyn Connection)
    }
}

/// Drapeaux kubectl utilisés par `Refine` (`genericclioptions.ConfigFlags`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KubeFlags {
    /// `--request-timeout`.
    pub timeout: Option<String>,
    /// `--context`.
    pub context: Option<String>,
    /// `--namespace`.
    pub namespace: Option<String>,
}

/// Forme fichier de `config.yaml` : `var cfg Config` décodé par yaml.v3.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigFile {
    /// Clé `k9s`.
    pub k9s: Option<K9s>,
}
go_yaml_struct!(ConfigFile { k9s => "k9s" });

/// La config de k9s (`config.Config`).
#[derive(Debug, Clone)]
pub struct Config {
    /// Clé `k9s`.
    pub k9s: K9s,
    /// Dépendances.
    pub rt: Runtime,
    /// Écriture coupée (`rt.write` faux) : configs de contexte « sauvées » en mémoire, par nom
    /// de contexte. Un contexte quitté puis repris retrouve son état de la session.
    memory: HashMap<String, ContextConfig>,
    /// `config.yaml` global (et les autres fichiers hors état par contexte) peut s'écrire.
    write_global: bool,
    /// Les copies `.bak` déjà faites dans la session (ADR-031).
    backups: Backups,
}

impl GoEncode for Config {
    fn go_encode(&self) -> Out {
        Out::Map(vec![("k9s".into(), self.k9s.go_encode())])
    }

    fn is_zero(&self) -> bool {
        false
    }
}

impl Config {
    /// `NewConfig`.
    #[must_use]
    pub fn new(rt: Runtime) -> Self {
        let k9s = K9s::new(&rt.locations.dumps_dir, rt.pf_address());
        Self {
            k9s,
            write_global: rt.write,
            rt,
            memory: HashMap::new(),
            backups: Backups::default(),
        }
    }

    /// ADR-031 : `false` garde `config.yaml` global et les autres fichiers de config en lecture
    /// seule ; seul l'état par contexte s'écrit. Par défaut, suit `rt.write`.
    #[must_use]
    pub const fn with_global_writes(mut self, on: bool) -> Self {
        self.write_global = on;
        self
    }

    /// Les fichiers de config hors état par contexte peuvent s'écrire (`K9S_RS_WRITE_CONFIG=1`).
    #[must_use]
    pub const fn global_writes(&self) -> bool {
        self.rt.write && self.write_global
    }

    /// Le dossier des configs de contexte, avec la session de copies `.bak`.
    fn dir(&self) -> Dir {
        Dir::new(&self.rt.locations.contexts_dir)
            .read_only(!self.rt.write)
            .with_backups(self.backups.clone())
    }

    /// `IsReadOnly`.
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.k9s.is_read_only()
    }

    /// `ActiveClusterName`.
    ///
    /// # Errors
    /// Contexte inconnu du kubeconfig.
    pub fn active_cluster_name(&self, context_name: &str) -> Result<String, ConfigError> {
        self.rt
            .kube
            .get_context(context_name)
            .map(|c| c.cluster)
            .map_err(ConfigError::Kube)
    }

    fn active_cluster(&mut self) -> Option<String> {
        self.active_context().ok().map(|c| c.cluster_name.clone())
    }

    /// `ContextHotkeysPath` (vide sans contexte actif).
    pub fn context_hotkeys_path(&mut self) -> String {
        let Some(cl) = self.active_cluster() else {
            return String::new();
        };
        self.rt
            .locations
            .context_hotkeys_file(&cl, self.k9s.active_context_name())
    }

    /// `ContextAliasesPath` (vide sans contexte actif).
    pub fn context_aliases_path(&mut self) -> String {
        let Some(cl) = self.active_cluster() else {
            return String::new();
        };
        self.rt
            .locations
            .context_aliases_file(&cl, self.k9s.active_context_name())
    }

    /// `ContextPluginsPath`.
    ///
    /// # Errors
    /// Pas de contexte actif.
    pub fn context_plugins_path(&mut self) -> Result<String, ConfigError> {
        let cl = self.active_context()?.cluster_name.clone();
        Ok(self
            .rt
            .locations
            .context_plugins_file(&cl, self.k9s.active_context_name()))
    }

    /// `Refine` : applique les drapeaux kubectl et k9s, active le contexte et le namespace.
    ///
    /// # Errors
    /// Activation du contexte impossible, ou dossier des dumps non créé.
    pub fn refine(
        &mut self,
        flags: Option<&mut KubeFlags>,
        k9s_flags: Option<&Flags>,
    ) -> Result<(), ConfigError> {
        let Some(flags) = flags else { return Ok(()) };
        if flags.timeout.as_ref().is_none_or(String::is_empty) {
            let d = duration::parse(&self.k9s.api_server_timeout)
                .unwrap_or(duration::DEFAULT_CALL_TIMEOUT);
            flags.timeout = Some(duration::format(d));
        }
        if let Some(ctx) = flags.context.clone().filter(|c| !c.is_empty()) {
            self.k9s_activate(&ctx).map_err(|e| {
                ConfigError::Kube(format!("k8sflags. unable to activate context {ctx:?}: {e}"))
            })?;
        } else {
            let n = self.rt.kube.current_context_name().map_err(|e| {
                ConfigError::Kube(format!(
                    "unable to retrieve kubeconfig current context \"\": {e}"
                ))
            })?;
            if !n.is_empty() {
                self.k9s_activate(&n).map_err(|e| {
                    ConfigError::Kube(format!("unable to activate context {n:?}: {e}"))
                })?;
            }
        }

        let mut ns = if k9s_flags.is_some_and(|f| is_bool_set(f.all_namespaces)) {
            self.reset_active_view();
            kube::NAMESPACE_ALL.to_owned()
        } else if let Some(n) = flags.namespace.clone().filter(|n| !n.is_empty()) {
            self.reset_active_view();
            n
        } else {
            self.active_context_namespace()?
        };
        if ns.is_empty() {
            kube::DEFAULT_NAMESPACE.clone_into(&mut ns);
        }
        self.set_active_namespace(&ns)?;
        if self.rt.write {
            let dumps = self.k9s.app_screen_dump_dir(&self.rt.locations.dumps_dir);
            ensure_dir_path(&dumps, DEFAULT_DIR_MOD)?;
        }
        Ok(())
    }

    /// `Reset`.
    pub fn reset(&mut self) {
        self.k9s.reset();
    }

    /// `ActivateContext`.
    ///
    /// # Errors
    /// `set current context failed. <cause>`.
    pub fn activate_context(&mut self, n: &str) -> Result<&mut Context, ConfigError> {
        self.k9s_activate(n)
            .map_err(|e| ConfigError::Kube(format!("set current context failed. {e}")))?;
        self.loaded_context()
    }

    fn loaded_context(&mut self) -> Result<&mut Context, ConfigError> {
        self.k9s
            .loaded_context_mut()
            .ok_or_else(|| ConfigError::Kube("no active context available".into()))
    }

    /// `K9s.ActivateContext` : charge (ou crée) la config du contexte puis valide.
    ///
    /// # Errors
    /// Contexte inconnu, config illisible, ou connexion impossible avec le proxy du contexte.
    pub fn k9s_activate(&mut self, context_name: &str) -> Result<(), ConfigError> {
        context_name.clone_into(&mut self.k9s.active.context_name);
        let ct = self
            .rt
            .kube
            .get_context(context_name)
            .map_err(ConfigError::Kube)?;
        let cfg = self.load_context(context_name, &ct)?;
        let proxy = cfg
            .context
            .as_ref()
            .and_then(|c| c.proxy.as_ref())
            .map(|p| p.address.clone());
        self.k9s.active.config = Some(cfg);
        if let Some(addr) = proxy {
            self.rt.kube.set_proxy(&addr);
            if let Some(conn) = self.rt.conn()
                && conn.set_proxy_and_check(&addr) == Some(false)
            {
                return Err(ConfigError::Kube(format!(
                    "unable to connect to context {context_name:?}"
                )));
            }
        }
        self.k9s_validate(context_name, &ct.cluster);
        let ctx = self.loaded_context()?;
        let nsp = ctx.namespace_mut();
        if ct.namespace != kube::BLANK_NAMESPACE {
            nsp.active = ct.namespace;
        } else if nsp.active.is_empty() {
            kube::DEFAULT_NAMESPACE.clone_into(&mut nsp.active);
        }
        Ok(())
    }

    /// La config d'un contexte : celle gardée en mémoire si l'écriture est coupée,
    /// sinon `Dir.Load`.
    fn load_context(
        &self,
        context_name: &str,
        ct: &kube::KubeContext,
    ) -> Result<ContextConfig, ConfigError> {
        if let Some(cfg) = self.memory.get(context_name) {
            return Ok(cfg.clone());
        }
        Ok(self.dir().load(context_name, ct, &self.rt.validator)?)
    }

    /// `K9s.Reload` : relit la config du contexte actif.
    ///
    /// # Errors
    /// Pas de contexte actif, contexte inconnu ou config illisible.
    pub fn reload(&mut self) -> Result<(), ConfigError> {
        if self.k9s.context_switch() {
            return Ok(());
        }
        let name = self.k9s.active_context_name().to_owned();
        if name.is_empty() {
            return Err(ConfigError::Kube("no active context available".into()));
        }
        let ct = self.rt.kube.get_context(&name).map_err(ConfigError::Kube)?;
        let mut cfg = self.load_context(&name, &ct)?;
        cfg.validate(
            self.rt.conn(),
            &ct.cluster,
            self.rt.env.get(ENV_FG_NODE_SHELL),
        );
        self.k9s.active.config = Some(cfg);
        Ok(())
    }

    /// `K9s.Validate`.
    pub fn k9s_validate(&mut self, context_name: &str, cluster_name: &str) {
        self.k9s.validate_fields(self.rt.env.get(ENV_PF_ADDRESS));
        if self.k9s.active.config.is_none() {
            let _ignored = self.k9s_activate(context_name);
        }
        self.k9s.validate_tail();
        let conn = self.rt.conn.clone();
        let node_shell = self.rt.env.get(ENV_FG_NODE_SHELL).to_owned();
        if let Some(cfg) = &mut self.k9s.active.config {
            cfg.validate(
                conn.as_deref().map(|c| c as &dyn Connection),
                cluster_name,
                &node_shell,
            );
        }
    }

    /// `K9s.ActiveContext` : le contexte chargé, sinon activation du contexte nommé.
    ///
    /// # Errors
    /// Pas de contexte actif ou activation impossible.
    pub fn active_context(&mut self) -> Result<&mut Context, ConfigError> {
        if self.k9s.loaded_context_mut().is_none() {
            let name = self.k9s.active_context_name().to_owned();
            if name.is_empty() {
                return Err(ConfigError::Kube("no active context available".into()));
            }
            self.k9s_activate(&name)?;
        }
        self.loaded_context()
    }

    /// `CurrentContext`.
    ///
    /// # Errors
    /// Voir [`Self::active_context`].
    pub fn current_context(&mut self) -> Result<&mut Context, ConfigError> {
        self.active_context()
    }

    /// `K9s.ActiveContextNamespace`.
    ///
    /// # Errors
    /// Voir [`Self::active_context`].
    pub fn active_context_namespace(&mut self) -> Result<String, ConfigError> {
        if self.k9s.active_context_name().is_empty() {
            return Ok(kube::DEFAULT_NAMESPACE.into());
        }
        Ok(self.active_context()?.namespace_mut().active.clone())
    }

    /// `ActiveNamespace` : `default` en cas d'erreur.
    pub fn active_namespace(&mut self) -> String {
        self.active_context_namespace().unwrap_or_else(|e| {
            tracing::error!(error = %e, "Unable to assert active namespace. Using default");
            kube::DEFAULT_NAMESPACE.into()
        })
    }

    /// `FavNamespaces`.
    pub fn fav_namespaces(&mut self) -> Vec<String> {
        let conn = self.rt.conn.clone();
        let node_shell = self.rt.env.get(ENV_FG_NODE_SHELL).to_owned();
        let Ok(ct) = self.active_context() else {
            return Vec::new();
        };
        let cluster = ct.cluster_name.clone();
        ct.validate(
            conn.as_deref().map(|c| c as &dyn Connection),
            &cluster,
            &node_shell,
        );
        ct.namespace_mut().favorites.clone()
    }

    /// `SetActiveNamespace`.
    ///
    /// # Errors
    /// Voir [`Self::active_context`].
    pub fn set_active_namespace(&mut self, ns: &str) -> Result<(), ConfigError> {
        if ns == kube::NOT_NAMESPACED || self.k9s.active_context_name().is_empty() {
            return Ok(());
        }
        self.active_context()?.namespace_mut().set_active(ns);
        Ok(())
    }

    /// `ActiveView` : `--command` l'emporte une seule fois.
    pub fn active_view(&mut self) -> String {
        let Ok(ct) = self.active_context() else {
            return DEFAULT_VIEW.into();
        };
        let v = ct.view_mut().active.clone();
        self.k9s.take_manual_command().unwrap_or(v)
    }

    /// `ResetActiveView` : retire le namespace de la vue active.
    pub fn reset_active_view(&mut self) {
        if self.k9s.has_manual_command() {
            return;
        }
        let v = self.active_view();
        if v.is_empty() {
            return;
        }
        let p = k9s_cmd::Interpreter::new(&v);
        if p.has_ns() {
            self.set_active_view(p.cmd());
        }
    }

    /// `SetActiveView`.
    pub fn set_active_view(&mut self, view: &str) {
        if let Ok(ct) = self.active_context() {
            view.clone_into(&mut ct.view_mut().active);
        }
    }

    /// `SetConnection`.
    pub fn set_connection(&mut self, conn: Option<Arc<dyn Connection + Send + Sync>>) {
        if conn.is_some() {
            self.rt.conn = conn;
        }
    }

    /// `Merge`.
    pub fn merge(&mut self, c1: &ConfigFile) {
        if let Some(k) = &c1.k9s {
            self.k9s.merge(k);
        }
    }

    /// `Load` : crée le fichier s'il manque (via `Save`), le lit, le valide et le fusionne.
    /// Sans [`Config::global_writes`] (ADR-031), un fichier absent laisse les valeurs par défaut.
    /// Les erreurs de schéma et de YAML n'empêchent pas la fusion.
    ///
    /// # Errors
    /// Fichier illisible, ou [`ConfigError::Load`].
    pub fn load(&mut self, path: &str, force: bool) -> Result<(), ConfigError> {
        if matches!(fs::metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            if !self.global_writes() {
                return Ok(());
            }
            self.save(force)?;
        }
        let bb = fs::read(path)?;
        let schema = self.rt.validator.validate(SchemaKind::K9s, &bb).err();
        let mut cfg = ConfigFile::default();
        let yaml = yaml::unmarshal(&bb, &mut cfg).err();
        self.merge(&cfg);
        if schema.is_none() && yaml.is_none() {
            return Ok(());
        }
        Err(ConfigError::Load {
            path: path.to_owned(),
            schema,
            yaml,
        })
    }

    /// `Save` : écrit la config du contexte actif (ADR-031 : d'un bloc, `.bak` à la première
    /// écriture), et `config.yaml` s'il manque et si [`Config::global_writes`]. Sans `rt.write`,
    /// rien n'est écrit : la config du contexte est gardée en mémoire (si `force` ou si elle n'y
    /// est pas encore), et `ActivateContext` la reprendra de là.
    ///
    /// # Errors
    /// Cluster introuvable ou erreur d'écriture.
    pub fn save(&mut self, force: bool) -> Result<(), ConfigError> {
        let context_name = self.k9s.active_context_name().to_owned();
        if context_name.is_empty() {
            return Ok(());
        }
        if !self.rt.write {
            if (force || !self.memory.contains_key(&context_name))
                && let Some(cfg) = self.k9s.active_config()
            {
                self.memory.insert(context_name, cfg.clone());
            }
            return Ok(());
        }
        let cluster = self.active_cluster_name(&context_name).map_err(|e| {
            ConfigError::Kube(format!(
                "unable to locate associated cluster for context {context_name:?}: {e}"
            ))
        })?;
        self.k9s_validate(&context_name, &cluster);
        self.k9s_save(&context_name, &cluster, force)?;
        let main = self.rt.locations.config_file.clone();
        if self.global_writes()
            && matches!(fs::metadata(&main), Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            return self.save_file(&main);
        }
        Ok(())
    }

    /// `K9s.Save` : écrit la config du contexte si elle manque ou si `force`.
    ///
    /// En Go, une config de contexte absente fait paniquer ; ici rien n'est écrit.
    ///
    /// # Errors
    /// Erreur d'écriture.
    pub fn k9s_save(
        &mut self,
        context_name: &str,
        cluster_name: &str,
        force: bool,
    ) -> Result<(), ConfigError> {
        let path = self.rt.locations.context_config(cluster_name, context_name);
        let missing = matches!(fs::metadata(&path), Err(e) if e.kind() == io::ErrorKind::NotFound);
        if !(missing || force) {
            return Ok(());
        }
        let dir = self.dir();
        if let Some(cfg) = &mut self.k9s.active.config {
            dir.save(&path, cfg, &self.rt.validator)?;
        }
        Ok(())
    }

    /// `SaveFile` : écrit `config.yaml` (`0600`, dossier en `0744`). Rien sans
    /// [`Config::global_writes`] (ADR-031).
    ///
    /// # Errors
    /// Erreur d'écriture.
    pub fn save_file(&self, path: &str) -> Result<(), ConfigError> {
        if !self.global_writes() {
            return Ok(());
        }
        ensure_dir_path(path, DEFAULT_DIR_MOD)?;
        write_file(path, yaml::marshal(self).as_bytes())?;
        Ok(())
    }

    /// `Validate`.
    pub fn validate(&mut self, context_name: &str, cluster_name: &str) {
        self.k9s_validate(context_name, cluster_name);
    }
}
