//! `client.Config` de k9s (`internal/client/config.go`) avec la sémantique de cli-runtime
//! `ConfigFlags` et de client-go `DirectClientConfig` (surcharges, validation, `rest.Config`).
//!
//! Le kubeconfig fusionné est lu une fois puis gardé (k9s crée ses flags avec
//! `UsePersistentConfig = true`) ; un changement de contexte repart d'une lecture fraîche.
//! La config in-cluster (compte de service) n'est pas portée : k9s tourne hors du cluster.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crate::Error;
use crate::gocompat::{self, quote};
use crate::kubeconfig::{
    AuthInfo, Cluster, Context, ExecView, KubeEnv, LoadingRules, RawConfig, aggregate,
};
use crate::rest::{Impersonate, RestConfig};

/// `DefaultCallTimeoutDuration` : délai d'un appel à l'API server sans `--request-timeout`.
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(120);

const DEFAULT_QPS: u32 = 50;
const DEFAULT_BURST: u32 = 100;

/// Les flags kube de la ligne de commande de k9s (`cmd/root.go`). Chaîne vide = flag absent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigFlags {
    /// `--kubeconfig`.
    pub kubeconfig: String,
    /// `--context`.
    pub context: String,
    /// `--cluster`.
    pub cluster: String,
    /// `--user`.
    pub user: String,
    /// `--namespace`, `-n`.
    pub namespace: String,
    /// `--as`.
    pub impersonate: String,
    /// `--as-group`, répétable.
    pub impersonate_groups: Vec<String>,
    /// `--insecure-skip-tls-verify`.
    pub insecure: bool,
    /// `--certificate-authority`.
    pub certificate_authority: String,
    /// `--client-key`.
    pub client_key: String,
    /// `--client-certificate`.
    pub client_certificate: String,
    /// `--token`.
    pub bearer_token: String,
    /// `--request-timeout`.
    pub request_timeout: String,
}

/// La config kube de k9s : flags, environnement et kubeconfig fusionné gardé en mémoire.
#[derive(Debug)]
pub struct Config {
    flags: ConfigFlags,
    env: KubeEnv,
    version: String,
    proxy: Option<String>,
    cache: Mutex<Option<RawConfig>>,
}

impl Clone for Config {
    fn clone(&self) -> Self {
        Self::with_env(self.flags.clone(), self.env.clone(), &self.version)
    }
}

impl Config {
    /// Crée la config depuis les flags et l'environnement du processus. `version` part dans le
    /// User-Agent (`k9s/<version> (<os>/<arch>)`).
    #[must_use]
    pub fn new(flags: ConfigFlags, version: &str) -> Self {
        Self::with_env(flags, KubeEnv::from_process(), version)
    }

    /// Crée la config avec un environnement explicite (tests, oracle).
    #[must_use]
    pub fn with_env(flags: ConfigFlags, env: KubeEnv, version: &str) -> Self {
        Self {
            flags,
            env,
            version: version.to_owned(),
            proxy: None,
            cache: Mutex::new(None),
        }
    }

    /// Les flags courants (après un éventuel changement de contexte).
    #[must_use]
    pub fn flags(&self) -> &ConfigFlags {
        &self.flags
    }

    /// L'environnement de chargement.
    #[must_use]
    pub fn env(&self) -> &KubeEnv {
        &self.env
    }

    /// La version de k9s annoncée dans le User-Agent.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// `CallTimeout` en nanosecondes, comme Go : `--request-timeout` lu par `time.ParseDuration`,
    /// 120 s s'il est absent ou invalide. Un entier sans unité (« 30 ») est donc invalide ici.
    #[must_use]
    pub fn call_timeout_nanos(&self) -> i64 {
        let t = &self.flags.request_timeout;
        if t.is_empty() {
            return i64::try_from(DEFAULT_CALL_TIMEOUT.as_nanos()).unwrap_or(i64::MAX);
        }
        gocompat::parse_duration(t)
            .unwrap_or_else(|| i64::try_from(DEFAULT_CALL_TIMEOUT.as_nanos()).unwrap_or(i64::MAX))
    }

    /// `CallTimeout` ; une durée négative vaut zéro (le contexte Go expire tout de suite).
    #[must_use]
    pub fn call_timeout(&self) -> Duration {
        Duration::from_nanos(u64::try_from(self.call_timeout_nanos()).unwrap_or(0))
    }

    /// `SetProxy` : proxy HTTP du contexte k9s (`proxy.address`), prioritaire sur le kubeconfig.
    pub fn set_proxy(&mut self, address: Option<String>) {
        self.proxy = address;
    }

    /// `--request-timeout` posé après coup : en Go, `Config.Refine` écrit dans le pointeur
    /// partagé des flags kubectl (valeur `apiServerTimeout` de la config k9s si le flag est vide).
    pub fn set_request_timeout(&mut self, timeout: &str) {
        timeout.clone_into(&mut self.flags.request_timeout);
    }

    fn rules(&self) -> LoadingRules {
        LoadingRules::new(&self.env, &self.flags.kubeconfig)
    }

    /// `RawConfig` : le kubeconfig fusionné, lu au premier appel réussi puis gardé.
    ///
    /// # Errors
    /// Fichier explicite absent, fichier illisible ou invalide.
    pub fn raw_config(&self) -> Result<RawConfig, Error> {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(c) = cache.as_ref() {
            return Ok(c.clone());
        }
        let c = self.rules().load()?;
        *cache = Some(c.clone());
        Ok(c)
    }

    fn update_cache(&self, f: impl FnOnce(&mut RawConfig)) -> Result<RawConfig, Error> {
        let mut raw = self.raw_config()?;
        f(&mut raw);
        *self.cache.lock().unwrap_or_else(PoisonError::into_inner) = Some(raw.clone());
        Ok(raw)
    }

    /// Le nom du fichier où client-go écrirait une nouvelle entrée (`ConfigAccess().GetDefaultFilename()`).
    #[must_use]
    pub fn default_filename(&self) -> String {
        self.rules().default_filename()
    }

    /// `RESTConfig` : la config de connexion, avec User-Agent k9s, proxy et QPS par défaut.
    ///
    /// # Errors
    /// Kubeconfig illisible, contexte/cluster/utilisateur demandé absent, config invalide.
    pub fn rest_config(&self) -> Result<RestConfig, Error> {
        let raw = self.raw_config()?;
        let mut rc = Direct {
            raw: &raw,
            flags: &self.flags,
            env: &self.env,
        }
        .client_config()?;
        if rc.user_agent.is_empty() {
            rc.user_agent = user_agent(&self.version);
        }
        if let Some(p) = &self.proxy {
            rc.proxy_url = Some(p.clone());
        }
        if rc.qps == 0 {
            rc.qps = DEFAULT_QPS;
            rc.burst = DEFAULT_BURST;
        }
        Ok(rc)
    }

    /// `SwitchContext` : nouveaux flags pointant sur `name` et son cluster. Les flags `--user`,
    /// `--certificate-authority`, `--client-key` et `--client-certificate` sont perdus, comme en Go.
    ///
    /// # Errors
    /// `context "<name>" does not exist`.
    pub fn switch_context(&mut self, name: &str) -> Result<(), Error> {
        let ct = self
            .get_context(name)
            .map_err(|_| Error::Config(format!("context {} does not exist", quote(name))))?;
        let old = &self.flags;
        self.flags = ConfigFlags {
            kubeconfig: old.kubeconfig.clone(),
            context: name.to_owned(),
            cluster: ct.cluster,
            namespace: old.namespace.clone(),
            impersonate: old.impersonate.clone(),
            impersonate_groups: old.impersonate_groups.clone(),
            insecure: old.insecure,
            bearer_token: old.bearer_token.clone(),
            request_timeout: old.request_timeout.clone(),
            ..ConfigFlags::default()
        };
        *self.cache.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }

    /// `CurrentClusterName`. Le `current-context` du fichier doit exister même avec `--context`.
    ///
    /// # Errors
    /// Kubeconfig illisible, contexte courant ou demandé absent.
    pub fn current_cluster_name(&self) -> Result<String, Error> {
        if !self.flags.cluster.is_empty() {
            return Ok(self.flags.cluster.clone());
        }
        let cfg = self.raw_config()?;
        let mut ct = cfg.contexts.get(&cfg.current_context).ok_or_else(|| {
            Error::Config(format!(
                "invalid current context specified: {}",
                quote(&cfg.current_context)
            ))
        })?;
        if !self.flags.context.is_empty() {
            ct = cfg.contexts.get(&self.flags.context).ok_or_else(|| {
                Error::Config(format!(
                    "current-cluster - invalid context specified: {}",
                    quote(&self.flags.context)
                ))
            })?;
        }
        Ok(ct.cluster.clone())
    }

    /// `CurrentContextName` : `--context`, sinon le `current-context` du kubeconfig.
    ///
    /// # Errors
    /// Kubeconfig illisible.
    pub fn current_context_name(&self) -> Result<String, Error> {
        if !self.flags.context.is_empty() {
            return Ok(self.flags.context.clone());
        }
        let cfg = self
            .raw_config()
            .map_err(|e| Error::Config(format!("fail to load rawConfig: {e}")))?;
        Ok(cfg.current_context)
    }

    /// `CurrentContextNamespace` : le namespace déclaré dans le contexte courant.
    ///
    /// # Errors
    /// Kubeconfig illisible, contexte courant absent.
    pub fn current_context_namespace(&self) -> Result<String, Error> {
        Ok(self.current_context()?.namespace)
    }

    /// `CurrentContext`.
    ///
    /// # Errors
    /// Kubeconfig illisible, contexte courant absent.
    pub fn current_context(&self) -> Result<Context, Error> {
        let n = self.current_context_name()?;
        self.get_context(&n)
    }

    /// `GetContext`.
    ///
    /// # Errors
    /// Kubeconfig illisible, `getcontext - invalid context specified: "<n>"`.
    pub fn get_context(&self, n: &str) -> Result<Context, Error> {
        let cfg = self.raw_config()?;
        cfg.contexts.get(n).cloned().ok_or_else(|| {
            Error::Config(format!(
                "getcontext - invalid context specified: {}",
                quote(n)
            ))
        })
    }

    /// `Contexts` : tous les contextes par nom.
    ///
    /// # Errors
    /// Kubeconfig illisible.
    pub fn contexts(&self) -> Result<BTreeMap<String, Context>, Error> {
        Ok(self.raw_config()?.contexts)
    }

    /// `ContextNames`.
    ///
    /// # Errors
    /// Kubeconfig illisible.
    pub fn context_names(&self) -> Result<BTreeSet<String>, Error> {
        Ok(self.raw_config()?.contexts.into_keys().collect())
    }

    /// `DelContext` : retire le contexte en mémoire puis de son fichier d'origine.
    ///
    /// # Errors
    /// Kubeconfig illisible ou non réécrit.
    pub fn del_context(&self, n: &str) -> Result<(), Error> {
        let raw = self.update_cache(|raw| {
            raw.contexts.remove(n);
        })?;
        self.rules().modify_contexts(&raw)
    }

    /// `RenameContext` : renomme dans le fichier d'origine ; si c'était le contexte courant, bascule
    /// dessus. Le `current-context` du fichier n'est pas modifié, comme en Go.
    ///
    /// # Errors
    /// `context with name <new> already exists`, contexte inconnu, fichier non réécrit.
    pub fn rename_context(&mut self, old: &str, new: &str) -> Result<(), Error> {
        let raw = self.raw_config()?;
        if raw.contexts.contains_key(new) {
            return Err(Error::Config(format!(
                "context with name {new} already exists"
            )));
        }
        // Go insère un contexte nil puis panique à l'écriture ; ici, une erreur.
        if !raw.contexts.contains_key(old) {
            return Err(Error::Config(format!(
                "getcontext - invalid context specified: {}",
                quote(old)
            )));
        }
        let raw = self.update_cache(|raw| {
            if let Some(c) = raw.contexts.remove(old) {
                raw.contexts.insert(new.to_owned(), c);
            }
        })?;
        self.rules().modify_contexts(&raw)?;
        if self.current_context_name()? == old {
            return self.switch_context(new);
        }
        Ok(())
    }

    /// `CurrentGroupNames` : les groupes de `--as-group`.
    ///
    /// # Errors
    /// `unable to locate current group` sans `--as-group`.
    pub fn current_group_names(&self) -> Result<Vec<String>, Error> {
        if self.flags.impersonate_groups.is_empty() {
            return Err(Error::Config("unable to locate current group".to_owned()));
        }
        Ok(self.flags.impersonate_groups.clone())
    }

    /// `ImpersonateGroups` : les groupes de `--as-group`, séparés par des virgules.
    ///
    /// # Errors
    /// `no groups set`.
    pub fn impersonate_groups(&self) -> Result<String, Error> {
        if self.flags.impersonate_groups.is_empty() {
            return Err(Error::Config("no groups set".to_owned()));
        }
        Ok(self.flags.impersonate_groups.join(","))
    }

    /// `ImpersonateUser` : `--as`.
    ///
    /// # Errors
    /// `no user set`.
    pub fn impersonate_user(&self) -> Result<String, Error> {
        if self.flags.impersonate.is_empty() {
            return Err(Error::Config("no user set".to_owned()));
        }
        Ok(self.flags.impersonate.clone())
    }

    /// `CurrentUserName` : `--as`, sinon `--user`, sinon l'utilisateur du contexte courant.
    ///
    /// # Errors
    /// Kubeconfig illisible, `unable to locate current user`.
    pub fn current_user_name(&self) -> Result<String, Error> {
        if !self.flags.impersonate.is_empty() {
            return Ok(self.flags.impersonate.clone());
        }
        if !self.flags.user.is_empty() {
            return Ok(self.flags.user.clone());
        }
        let cfg = self.raw_config()?;
        let current = if self.flags.context.is_empty() {
            &cfg.current_context
        } else {
            &self.flags.context
        };
        cfg.contexts
            .get(current)
            .map(|c| c.user.clone())
            .ok_or_else(|| Error::Config("unable to locate current user".to_owned()))
    }

    /// `CurrentNamespaceName` : `--namespace`, sinon le namespace du contexte courant (vide s'il
    /// n'en déclare pas). La config doit être utilisable, sauf avec `--namespace`.
    ///
    /// # Errors
    /// Kubeconfig illisible, config invalide, contexte courant absent.
    pub fn current_namespace_name(&self) -> Result<String, Error> {
        let raw = self.raw_config()?;
        let direct = Direct {
            raw: &raw,
            flags: &self.flags,
            env: &self.env,
        };
        let (_, overridden) = direct.namespace()?;
        if overridden {
            return Ok(self.flags.namespace.clone());
        }
        self.current_context_namespace()
    }
}

/// `userAgent()` : `k9s/<version> (<GOOS>/<GOARCH>)`.
#[must_use]
pub fn user_agent(version: &str) -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "powerpc64" => "ppc64",
        "loongarch64" => "loong64",
        other => other,
    };
    format!("k9s/{version} ({os}/{arch})")
}

/// `DirectClientConfig` de client-go : le kubeconfig fusionné plus les surcharges des flags.
struct Direct<'a> {
    raw: &'a RawConfig,
    flags: &'a ConfigFlags,
    env: &'a KubeEnv,
}

impl Direct<'_> {
    fn context_name(&self) -> (String, bool) {
        if self.flags.context.is_empty() {
            (self.raw.current_context.clone(), false)
        } else {
            (self.flags.context.clone(), true)
        }
    }

    fn context(&self) -> Result<Context, Error> {
        let (name, required) = self.context_name();
        let mut merged = match self.raw.contexts.get(&name) {
            Some(c) => c.clone(),
            None if required => {
                return Err(Error::Config(format!(
                    "context {} does not exist",
                    quote(&name)
                )));
            }
            None => Context::default(),
        };
        over(&mut merged.cluster, &self.flags.cluster);
        over(&mut merged.user, &self.flags.user);
        over(&mut merged.namespace, &self.flags.namespace);
        Ok(merged)
    }

    fn auth_info_name(&self) -> (String, bool) {
        if self.flags.user.is_empty() {
            (self.context().unwrap_or_default().user, false)
        } else {
            (self.flags.user.clone(), true)
        }
    }

    fn cluster_name(&self) -> (String, bool) {
        if self.flags.cluster.is_empty() {
            (self.context().unwrap_or_default().cluster, false)
        } else {
            (self.flags.cluster.clone(), true)
        }
    }

    fn auth_info(&self) -> Result<AuthInfo, Error> {
        let (name, required) = self.auth_info_name();
        let mut m = match self.raw.auth_infos.get(&name) {
            Some(a) => a.clone(),
            None if required => {
                return Err(Error::Config(format!(
                    "auth info {} does not exist",
                    quote(&name)
                )));
            }
            None => AuthInfo::default(),
        };
        let f = self.flags;
        // Un fichier en flag remplace aussi la donnée en ligne, sinon les deux coexisteraient.
        if !f.client_certificate.is_empty() {
            m.client_certificate.clone_from(&f.client_certificate);
            m.client_certificate_data.clear();
        }
        if !f.client_key.is_empty() {
            m.client_key.clone_from(&f.client_key);
            m.client_key_data.clear();
        }
        over(&mut m.token, &f.bearer_token);
        over(&mut m.impersonate, &f.impersonate);
        if !f.impersonate_groups.is_empty() {
            m.impersonate_groups.clone_from(&f.impersonate_groups);
        }
        Ok(m)
    }

    fn cluster(&self) -> Result<Cluster, Error> {
        let (name, required) = self.cluster_name();
        let mut m = Cluster {
            server: self.env.default_server(),
            ..Cluster::default()
        };
        match self.raw.clusters.get(&name) {
            Some(c) => merge_cluster(&mut m, c),
            None if required => {
                return Err(Error::Config(format!(
                    "cluster {} does not exist",
                    quote(&name)
                )));
            }
            None => {}
        }
        let f = self.flags;
        over(&mut m.certificate_authority, &f.certificate_authority);
        // `--insecure-skip-tls-verify` ou `--certificate-authority` remplacent tout le trio CA.
        if f.insecure || !f.certificate_authority.is_empty() {
            m.insecure_skip_tls_verify = f.insecure;
            m.certificate_authority.clone_from(&f.certificate_authority);
            m.certificate_authority_data.clear();
        }
        Ok(m)
    }

    /// `ConfirmUsable` : contexte existant, utilisateur et cluster valides.
    fn confirm_usable(&self) -> Result<(), Error> {
        let mut errs = Vec::new();
        let (context_name, _) = self.context_name();
        if !context_name.is_empty() && !self.raw.contexts.contains_key(&context_name) {
            errs.push(format!(
                "context was not found for specified context: {context_name}"
            ));
        }
        let (auth_name, _) = self.auth_info_name();
        errs.extend(validate_auth_info(
            &auth_name,
            &self.auth_info().unwrap_or_default(),
        ));
        let (cluster_name, _) = self.cluster_name();
        errs.extend(validate_cluster_info(
            &cluster_name,
            &self.cluster().unwrap_or_default(),
        ));
        if errs.is_empty() {
            return Ok(());
        }
        Err(Error::Config(format!(
            "invalid configuration: {}",
            aggregate(&errs)
        )))
    }

    /// `Namespace` : (namespace, vient-il de `--namespace`).
    fn namespace(&self) -> Result<(String, bool), Error> {
        if !self.flags.namespace.is_empty() {
            return Ok((self.flags.namespace.clone(), true));
        }
        self.confirm_usable()?;
        let ct = self.context()?;
        if ct.namespace.is_empty() {
            return Ok(("default".to_owned(), false));
        }
        Ok((ct.namespace, false))
    }

    /// `ClientConfig` : le `rest.Config` de client-go, avant les ajouts de k9s.
    fn client_config(&self) -> Result<RestConfig, Error> {
        let auth = self.auth_info()?;
        self.context()?;
        let cluster = self.cluster()?;
        self.confirm_usable()?;

        let mut rc = RestConfig {
            host: cluster.server.clone(),
            ..RestConfig::default()
        };
        if !cluster.proxy_url.is_empty() {
            parse_proxy_url(&cluster.proxy_url).map_err(Error::Config)?;
            rc.proxy_url = Some(cluster.proxy_url.clone());
        }
        rc.disable_compression = cluster.disable_compression;
        if !self.flags.request_timeout.is_empty() {
            rc.timeout_nanos =
                gocompat::parse_timeout(&self.flags.request_timeout).map_err(Error::Config)?;
        }
        rc.host = strip_query(&rc.host);
        if !auth.impersonate.is_empty() {
            rc.impersonate = impersonation(&auth);
        }
        // Les identifiants ne partent que sur une connexion TLS.
        if is_https(&rc.host) {
            if !auth.token.is_empty() {
                rc.bearer_token.clone_from(&auth.token);
                rc.bearer_token_file.clone_from(&auth.token_file);
            } else if !auth.token_file.is_empty() {
                let p = std::path::Path::new(&auth.token_file);
                rc.bearer_token = fs::read_to_string(p)
                    .map_err(|e| Error::Config(gocompat::path_error("open", p, &e)))?;
                rc.bearer_token_file.clone_from(&auth.token_file);
            }
            if !auth.client_certificate.is_empty() || !auth.client_certificate_data.is_empty() {
                rc.cert_file.clone_from(&auth.client_certificate);
                rc.cert_data.clone_from(&auth.client_certificate_data);
                rc.key_file.clone_from(&auth.client_key);
                rc.key_data.clone_from(&auth.client_key_data);
            }
            if !auth.username.is_empty() || !auth.password.is_empty() {
                rc.username.clone_from(&auth.username);
                rc.password.clone_from(&auth.password);
            }
            rc.auth_provider.clone_from(&auth.auth_provider);
            rc.exec.clone_from(&auth.exec);
            rc.ca_file.clone_from(&cluster.certificate_authority);
            rc.ca_data.clone_from(&cluster.certificate_authority_data);
            rc.insecure = cluster.insecure_skip_tls_verify;
            rc.server_name.clone_from(&cluster.tls_server_name);
        }
        Ok(rc)
    }
}

fn impersonation(a: &AuthInfo) -> Impersonate {
    Impersonate {
        user: a.impersonate.clone(),
        uid: a.impersonate_uid.clone(),
        groups: a.impersonate_groups.clone(),
        extra: a.impersonate_user_extra.clone(),
    }
}

fn over(dst: &mut String, src: &str) {
    if !src.is_empty() {
        src.clone_into(dst);
    }
}

/// `merge` de client-go : seules les valeurs non nulles de `src` écrasent `dst`.
fn merge_cluster(dst: &mut Cluster, src: &Cluster) {
    over(&mut dst.server, &src.server);
    over(&mut dst.tls_server_name, &src.tls_server_name);
    over(&mut dst.certificate_authority, &src.certificate_authority);
    over(
        &mut dst.certificate_authority_data,
        &src.certificate_authority_data,
    );
    over(&mut dst.proxy_url, &src.proxy_url);
    over(&mut dst.location_of_origin, &src.location_of_origin);
    dst.insecure_skip_tls_verify |= src.insecure_skip_tls_verify;
    dst.disable_compression |= src.disable_compression;
    if src.extensions.is_some() {
        dst.extensions.clone_from(&src.extensions);
    }
}

fn validate_cluster_info(name: &str, c: &Cluster) -> Vec<String> {
    let mut errs = Vec::new();
    if c.server.is_empty() {
        if name.is_empty() {
            errs.push("default cluster has no server defined".to_owned());
        } else {
            errs.push(format!("no server found for cluster {}", quote(name)));
        }
    }
    if !c.proxy_url.is_empty()
        && let Err(e) = parse_proxy_url(&c.proxy_url)
    {
        errs.push(format!(
            "invalid 'proxy-url' {} for cluster {}: {e}",
            quote(&c.proxy_url),
            quote(name)
        ));
    }
    if !c.certificate_authority.is_empty() && !c.certificate_authority_data.is_empty() {
        errs.push(format!(
            "certificate-authority-data and certificate-authority are both specified for {name}. \
             certificate-authority-data will override."
        ));
    }
    if !c.certificate_authority.is_empty() {
        let p = std::path::Path::new(&c.certificate_authority);
        if let Err(e) = fs::File::open(p) {
            errs.push(format!(
                "unable to read certificate-authority {} for {name} due to {}",
                c.certificate_authority,
                gocompat::path_error("open", p, &e)
            ));
        }
    }
    errs
}

fn validate_auth_info(name: &str, a: &AuthInfo) -> Vec<String> {
    let mut errs = Vec::new();
    let mut methods = Vec::new();
    if !a.token.is_empty() {
        methods.push("token");
    }
    if !a.username.is_empty() || !a.password.is_empty() {
        methods.push("basicAuth");
    }
    if !a.client_certificate.is_empty() || !a.client_certificate_data.is_empty() {
        if !a.client_certificate.is_empty() && !a.client_certificate_data.is_empty() {
            errs.push(format!(
                "client-cert-data and client-cert are both specified for {name}. client-cert-data will override."
            ));
        }
        if !a.client_key.is_empty() && !a.client_key_data.is_empty() {
            errs.push(format!(
                "client-key-data and client-key are both specified for {name}; client-key-data will override"
            ));
        }
        if a.client_key.is_empty() && a.client_key_data.is_empty() {
            errs.push(format!(
                "client-key-data or client-key must be specified for {name} to use the clientCert authentication \
                 method."
            ));
        }
        for (what, path) in [
            ("client-cert", &a.client_certificate),
            ("client-key", &a.client_key),
        ] {
            if path.is_empty() {
                continue;
            }
            let p = std::path::Path::new(path);
            if let Err(e) = fs::File::open(p) {
                errs.push(format!(
                    "unable to read {what} {path} for {name} due to {}",
                    gocompat::path_error("open", p, &e)
                ));
            }
        }
    }
    if let Some(exec) = &a.exec {
        errs.extend(validate_exec(
            name,
            ExecView::of(exec),
            a.auth_provider.is_some(),
        ));
    }
    if methods.len() > 1 {
        errs.push(format!(
            "more than one authentication method found for {name}; found [{}], only one is allowed",
            methods.join(" ")
        ));
    }
    if (!a.impersonate_uid.is_empty()
        || !a.impersonate_groups.is_empty()
        || !a.impersonate_user_extra.is_empty())
        && a.impersonate.is_empty()
    {
        errs.push(format!(
            "requesting uid, groups or user-extra for {name} without impersonating a user"
        ));
    }
    errs
}

fn validate_exec(name: &str, exec: ExecView, with_provider: bool) -> Vec<String> {
    let mut errs = Vec::new();
    if with_provider {
        errs.push(format!(
            "authProvider cannot be provided in combination with an exec plugin for {name}"
        ));
    }
    if exec.command.is_empty() {
        errs.push(format!(
            "command must be specified for {name} to use exec authentication plugin"
        ));
    }
    if exec.api_version.is_empty() {
        errs.push(format!(
            "apiVersion must be specified for {name} to use exec authentication plugin"
        ));
    }
    if exec.env.iter().any(|v| v.name.is_empty()) {
        errs.push(format!(
            "env variable name must be specified for {name} to use exec authentication plugin"
        ));
    }
    match exec.interactive_mode.as_str() {
        "" => errs.push(format!(
            "interactiveMode must be specified for {name} to use exec authentication plugin"
        )),
        "Never" | "IfAvailable" | "Always" => {}
        other => errs.push(format!(
            "invalid interactiveMode for {name}: {}",
            quote(other)
        )),
    }
    errs
}

/// Le schéma d'une URL selon `url.Parse` : lettres, puis lettres, chiffres, `+`, `-`, `.`, puis `:`.
fn url_scheme(s: &str) -> Result<Option<&str>, String> {
    for (i, c) in s.char_indices() {
        if c.is_ascii_alphabetic() {
            continue;
        }
        if c.is_ascii_digit() || c == '+' || c == '-' || c == '.' {
            if i == 0 {
                return Ok(None);
            }
            continue;
        }
        if c == ':' {
            if i == 0 {
                return Err("missing protocol scheme".to_owned());
            }
            return Ok(Some(&s[..i]));
        }
        return Ok(None);
    }
    Ok(None)
}

/// `parseProxyURL` de clientcmd : seuls http, https et socks5.
fn parse_proxy_url(s: &str) -> Result<(), String> {
    let scheme = url_scheme(s)
        .map_err(|_| format!("could not parse: {s}"))?
        .unwrap_or_default()
        .to_lowercase();
    match scheme.as_str() {
        "http" | "https" | "socks5" => Ok(()),
        _ => Err(format!(
            "unsupported scheme {}, must be http, https, or socks5",
            quote(&scheme)
        )),
    }
}

/// `IsConfigTransportTLS` sur un `rest.Config` qui n'a encore que son hôte : vrai si l'URL a le
/// schéma https et un hôte. Un hôte sans schéma est traité en http, donc sans identifiants.
fn is_https(host: &str) -> bool {
    match url_scheme(host) {
        Ok(Some(scheme)) => {
            let rest = &host[scheme.len() + 1..];
            scheme.eq_ignore_ascii_case("https")
                && rest
                    .strip_prefix("//")
                    .is_some_and(|r| !r.is_empty() && !r.starts_with(['/', '?', '#']))
        }
        _ => false,
    }
}

/// Retire la requête (et ce qui suit) d'un hôte qui a un chemin, comme `ClientConfig` avec
/// `url.ParseRequestURI` : `https://h/prefix/?q=1#f` devient `https://h/prefix/`.
fn strip_query(host: &str) -> String {
    let Ok(Some(scheme)) = url_scheme(host) else {
        return host.to_owned();
    };
    let Some(rest) = host[scheme.len() + 1..].strip_prefix("//") else {
        return host.to_owned();
    };
    let before_query = rest.split_once('?').map_or(rest, |(b, _)| b);
    let path = before_query.find('/').map_or("", |i| &before_query[i..]);
    if path.len() <= 1 {
        return host.to_owned();
    }
    format!(
        "{}://{}",
        scheme.to_lowercase(),
        before_query.replace('#', "%23")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_helpers() {
        assert!(is_https("https://a:443"));
        assert!(is_https("HTTPS://a"));
        assert!(!is_https("http://a"));
        assert!(!is_https("noscheme.example:6443"));
        assert!(!is_https("https://"));
        assert_eq!(
            strip_query("https://c:443/prefix/?q=1#frag"),
            "https://c:443/prefix/"
        );
        assert_eq!(strip_query("https://c:443/?q=1"), "https://c:443/?q=1");
        assert_eq!(strip_query("https://c:443"), "https://c:443");
    }

    #[test]
    fn proxy_schemes() {
        assert!(parse_proxy_url("http://p:3128").is_ok());
        assert!(parse_proxy_url("socks5://p").is_ok());
        assert_eq!(
            parse_proxy_url("ftp://p").err().unwrap_or_default(),
            "unsupported scheme \"ftp\", must be http, https, or socks5"
        );
        assert_eq!(
            parse_proxy_url("p:3128").err().unwrap_or_default(),
            "unsupported scheme \"p\", must be http, https, or socks5"
        );
    }

    #[test]
    fn user_agent_like_go() {
        let ua = user_agent("v1.2.3");
        assert!(ua.starts_with("k9s/v1.2.3 ("), "{ua}");
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(ua, "k9s/v1.2.3 (linux/amd64)");
        }
    }
}
