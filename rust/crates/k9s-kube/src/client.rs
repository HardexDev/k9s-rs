//! `APIClient` de k9s (`internal/client/client.go`) sans état global (ADR-012) : client kube
//! construit à la demande, cache LRU à expiration (100 entrées, 5 min) pour `CanI`, la version du
//! serveur, la présence de metrics-server et les namespaces valides.
//!
//! En Go, k9s garde un client par usage (typé, dynamique, metrics, discovery). Avec kube-rs un seul
//! `kube::Client` sert tout ; seul le client des logs diffère (sans délai de lecture).
//! Toutes les méthodes prennent `&self` : l'état est derrière un `Mutex` jamais tenu pendant un `await`.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use k8s_openapi::api::core::v1::Namespace;
use k8s_openapi::apimachinery::pkg::version::Info;
use kube::api::{Api, ListParams, PostParams};

use crate::Error;
use crate::cache::{Clock, ExpireCache, system_clock};
use crate::config::Config;
use crate::discovery::{DiscoveryCache, WallClock};
use crate::gocompat::quote;
use crate::gvr::{Gvr, known};
use crate::ns::{BLANK_NAMESPACE, CLUSTER_SCOPE, NOT_NAMESPACED, is_cluster_wide};
use crate::rest::{READ_TIMEOUT, RestConfig};

const CACHE_SIZE: usize = 100;
/// `cacheExpiry` : durée de vie des entrées du cache.
pub const CACHE_EXPIRY: Duration = Duration::from_secs(5 * 60);
const CACHE_MX_API_KEY: &str = "metricsAPI";
const CACHE_SERVER_VERSION: &str = "serverVersion";
const CACHE_NS_KEY: &str = "validNamespaces";
const METRICS_GROUP: &str = "metrics.k8s.io";
const SUPPORTED_METRICS_VERSIONS: &[&str] = &["v1beta1"];

/// `ListAccess`.
pub const LIST_ACCESS: &[&str] = &["list"];
/// `GetAccess`.
pub const GET_ACCESS: &[&str] = &["get"];
/// `PatchAccess`.
pub const PATCH_ACCESS: &[&str] = &["patch"];
/// `MonitorAccess`.
pub const MONITOR_ACCESS: &[&str] = &["list", "watch"];
/// `ReadAllAccess`.
pub const READ_ALL_ACCESS: &[&str] = &["get", "list", "watch"];

/// Future renvoyée par un [`Dialer`].
pub type DialFuture<'a> = Pin<Box<dyn Future<Output = Result<kube::Client, Error>> + Send + 'a>>;

/// Construit un `kube::Client` depuis une [`RestConfig`]. Injecté pour brancher un service tower
/// simulé dans les tests.
pub trait Dialer: Send + Sync {
    /// `read_timeout` vaut `None` pour les flux longs (logs).
    fn dial<'a>(
        &'a self,
        rc: &'a RestConfig,
        default_ns: &'a str,
        read_timeout: Option<Duration>,
    ) -> DialFuture<'a>;
}

/// Le vrai dialer : `RestConfig` → `kube::Config` → `kube::Client`.
#[derive(Clone, Copy, Debug, Default)]
pub struct KubeDialer;

impl Dialer for KubeDialer {
    fn dial<'a>(
        &'a self,
        rc: &'a RestConfig,
        default_ns: &'a str,
        read_timeout: Option<Duration>,
    ) -> DialFuture<'a> {
        Box::pin(async move {
            let cfg = rc.to_kube_config(default_ns, read_timeout).await?;
            Ok(kube::Client::try_from(cfg)?)
        })
    }
}

#[derive(Clone)]
enum CacheValue {
    Bool(bool),
    Version(Box<Info>),
    Namespaces(BTreeSet<String>),
}

struct State {
    config: Config,
    client: Option<kube::Client>,
    log_client: Option<kube::Client>,
    discovery: Option<Arc<DiscoveryCache>>,
    cache: ExpireCache<CacheValue>,
    conn_ok: bool,
}

/// La connexion de k9s à un API server.
pub struct ApiClient {
    state: Mutex<State>,
    dialer: Arc<dyn Dialer>,
    clock: Clock,
    wall: WallClock,
}

/// `makeCacheKey` : `ns:gvr:name::verbe1,verbe2`.
#[must_use]
pub fn can_i_cache_key(ns: &str, gvr: &Gvr, name: &str, verbs: &[&str]) -> String {
    format!("{ns}:{gvr}:{name}::{}", verbs.join(","))
}

impl ApiClient {
    /// Un client marqué connecté, sans aucun appel réseau.
    #[must_use]
    pub fn new(config: Config, dialer: Arc<dyn Dialer>) -> Self {
        Self::with_clocks(config, dialer, system_clock(), Arc::new(SystemTime::now))
    }

    /// Comme [`ApiClient::new`], avec des horloges injectées (tests).
    #[must_use]
    pub fn with_clocks(
        config: Config,
        dialer: Arc<dyn Dialer>,
        clock: Clock,
        wall: WallClock,
    ) -> Self {
        Self {
            state: Mutex::new(State {
                config,
                client: None,
                log_client: None,
                discovery: None,
                cache: ExpireCache::new(CACHE_SIZE, Arc::clone(&clock)),
                conn_ok: true,
            }),
            dialer,
            clock,
            wall,
        }
    }

    /// `InitConnection` : crée le client et teste la présence de metrics-server. L'absence de
    /// metrics-server n'est pas une erreur ; toute autre erreur marque la connexion en échec.
    pub async fn init_connection(
        config: Config,
        dialer: Arc<dyn Dialer>,
    ) -> (Self, Result<(), Error>) {
        let a = Self::new(config, dialer);
        let res = a.init().await;
        (a, res)
    }

    /// La partie réseau d'[`ApiClient::init_connection`], pour un client déjà construit.
    ///
    /// # Errors
    /// Toute erreur de connexion autre que l'absence de metrics-server.
    pub async fn init(&self) -> Result<(), Error> {
        match self.supports_metrics_resources().await {
            Ok(()) | Err(Error::NoMetricServer | Error::MetricsUnsupported) => Ok(()),
            Err(e) => {
                if self.has_active_context() {
                    tracing::warn!(error = %e, "Fail to locate metrics-server");
                }
                self.lock().conn_ok = false;
                Err(e)
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lit la config kube courante.
    pub fn with_config<R>(&self, f: impl FnOnce(&Config) -> R) -> R {
        f(&self.lock().config)
    }

    /// Modifie la config kube courante (ex. `set_proxy`).
    pub fn with_config_mut<R>(&self, f: impl FnOnce(&mut Config) -> R) -> R {
        f(&mut self.lock().config)
    }

    /// `ConnectionOK`.
    #[must_use]
    pub fn connection_ok(&self) -> bool {
        self.lock().conn_ok
    }

    /// `ActiveContext` : le contexte courant, vide en cas d'erreur.
    #[must_use]
    pub fn active_context(&self) -> String {
        self.with_config(Config::current_context_name)
            .unwrap_or_else(|e| {
                tracing::error!(error = %e, "unable to located active cluster");
                String::new()
            })
    }

    /// `HasActiveContext`.
    #[must_use]
    pub fn has_active_context(&self) -> bool {
        self.with_config(Config::current_context_name)
            .is_ok_and(|c| !c.is_empty())
    }

    /// `ActiveNamespace` : le namespace courant, vide en cas d'erreur.
    #[must_use]
    pub fn active_namespace(&self) -> String {
        self.current_namespace_name().unwrap_or_default()
    }

    /// `IsActiveNamespace` : tout namespace est actif quand le namespace courant est « tous ».
    #[must_use]
    pub fn is_active_namespace(&self, ns: &str) -> bool {
        let active = self.active_namespace();
        active == BLANK_NAMESPACE || active == ns
    }

    /// `CurrentNamespaceName`.
    ///
    /// # Errors
    /// Voir [`Config::current_namespace_name`].
    pub fn current_namespace_name(&self) -> Result<String, Error> {
        self.with_config(Config::current_namespace_name)
    }

    /// `RestConfig`.
    ///
    /// # Errors
    /// Voir [`Config::rest_config`].
    pub fn rest_config(&self) -> Result<RestConfig, Error> {
        self.with_config(Config::rest_config)
    }

    fn cache_get(&self, key: &str) -> Option<CacheValue> {
        self.lock().cache.get(key)
    }

    fn cache_add(&self, key: &str, v: CacheValue) {
        self.lock().cache.add(key, v, CACHE_EXPIRY);
    }

    fn default_ns(&self) -> String {
        let ns = self
            .with_config(Config::current_context_namespace)
            .unwrap_or_default();
        if ns.is_empty() {
            "default".to_owned()
        } else {
            ns
        }
    }

    /// `Dial` : le client partagé, créé au premier appel.
    ///
    /// # Errors
    /// `no connection to dial`, config invalide.
    pub async fn dial(&self) -> Result<kube::Client, Error> {
        {
            let st = self.lock();
            if !st.conn_ok {
                return Err(Error::Connection("no connection to dial".to_owned()));
            }
            if let Some(c) = &st.client {
                return Ok(c.clone());
            }
        }
        let rc = self.rest_config()?;
        let c = self
            .dialer
            .dial(&rc, &self.default_ns(), Some(READ_TIMEOUT))
            .await?;
        self.lock().client = Some(c.clone());
        Ok(c)
    }

    /// `DialLogs` : un client sans délai de lecture, pour suivre des logs.
    ///
    /// # Errors
    /// `dialLogs - no connection to dial`, config invalide.
    pub async fn dial_logs(&self) -> Result<kube::Client, Error> {
        {
            let st = self.lock();
            if !st.conn_ok {
                return Err(Error::Connection(
                    "dialLogs - no connection to dial".to_owned(),
                ));
            }
            if let Some(c) = &st.log_client {
                return Ok(c.clone());
            }
        }
        let rc = self.rest_config()?;
        let c = self.dialer.dial(&rc, &self.default_ns(), None).await?;
        self.lock().log_client = Some(c.clone());
        Ok(c)
    }

    /// `CachedDiscovery` : le cache disque de discovery de l'API server courant.
    ///
    /// # Errors
    /// `no connection to cached dial`, config invalide.
    pub fn cached_discovery(&self) -> Result<Arc<DiscoveryCache>, Error> {
        {
            let st = self.lock();
            if !st.conn_ok {
                return Err(Error::Connection("no connection to cached dial".to_owned()));
            }
            if let Some(d) = &st.discovery {
                return Ok(Arc::clone(d));
            }
        }
        let rc = self.rest_config()?;
        let base = self.with_config(|c| c.env().kube_cache_dir());
        let d = Arc::new(DiscoveryCache::new(&base, &rc.host, Arc::clone(&self.wall)));
        self.lock().discovery = Some(Arc::clone(&d));
        Ok(d)
    }

    /// `CanI` : l'utilisateur peut-il faire tous les `verbs` sur la ressource ? Une demande
    /// `SelfSubjectAccessReview` par verbe, résultat gardé 5 min. Un refus frais est une erreur,
    /// un refus en cache renvoie `Ok(false)`, comme en Go.
    ///
    /// # Errors
    /// Pas de connexion, échec de l'API, refus (`(<verbe>) access denied ...`).
    pub async fn can_i(
        &self,
        ns: &str,
        gvr: &Gvr,
        name: &str,
        verbs: &[&str],
    ) -> Result<bool, Error> {
        if !self.connection_ok() {
            return Err(Error::Connection(
                "ACCESS -- No API server connection".to_owned(),
            ));
        }
        let mut ns = ns;
        if gvr.is(known::NS) {
            // Le nom du namespace compte pour certaines règles RBAC.
            ns = name;
        }
        if is_cluster_wide(ns) {
            ns = BLANK_NAMESPACE;
        }
        let sec = Gvr::new(known::SEC);
        // Helm range ses releases dans des secrets.
        let gvr = if gvr.is(known::HM) { &sec } else { gvr };
        let key = can_i_cache_key(ns, gvr, name, verbs);
        if let Some(CacheValue::Bool(b)) = self.cache_get(&key) {
            return Ok(b);
        }

        let client = self.dial().await?;
        let timeout = self.with_config(Config::call_timeout);
        let res = tokio::time::timeout(timeout, self.review(client, ns, gvr, name, verbs)).await;
        let res = res.unwrap_or_else(|_| Err(Error::Timeout(timeout)));
        self.cache_add(&key, CacheValue::Bool(res.is_ok()));
        res.map(|()| true)
    }

    async fn review(
        &self,
        client: kube::Client,
        ns: &str,
        gvr: &Gvr,
        name: &str,
        verbs: &[&str],
    ) -> Result<(), Error> {
        let api: Api<SelfSubjectAccessReview> = Api::all(client);
        for v in verbs {
            let sar = make_sar(ns, gvr, name, v);
            tracing::debug!(gvr = %gvr, ns, name, verb = v, "[CAN] access");
            let resp = api
                .create(&PostParams::default(), &sar)
                .await
                .inspect_err(|e| {
                    tracing::warn!(error = %e, "Auth request failed");
                })?;
            let allowed = resp.status.as_ref().is_some_and(|s| s.allowed);
            if !allowed {
                return Err(Error::Access(format!(
                    "({v}) access denied for user on resource {}:{gvr} in namespace {}",
                    quote(name),
                    quote(ns)
                )));
            }
        }
        Ok(())
    }

    /// `ServerVersion`, gardée 5 min.
    ///
    /// # Errors
    /// Pas de connexion, échec de l'API.
    pub async fn server_version(&self) -> Result<Info, Error> {
        if let Some(CacheValue::Version(v)) = self.cache_get(CACHE_SERVER_VERSION) {
            return Ok(*v);
        }
        if !self.connection_ok() {
            return Err(Error::Connection("no connection to cached dial".to_owned()));
        }
        let client = self.dial().await?;
        let info = client.apiserver_version().await?;
        self.cache_add(
            CACHE_SERVER_VERSION,
            CacheValue::Version(Box::new(info.clone())),
        );
        Ok(info)
    }

    /// `IsValidNamespace` : `all`, vide, `-` et `*` sont toujours valides.
    pub async fn is_valid_namespace(&self, ns: &str) -> bool {
        if is_cluster_wide(ns) || ns == NOT_NAMESPACED {
            return true;
        }
        match self.valid_namespace_names().await {
            Ok(nn) => nn.contains(ns),
            Err(e) => {
                tracing::warn!(ns, error = %e, "Namespace validation failed");
                false
            }
        }
    }

    /// `ValidNamespaceNames` : les namespaces du cluster, gardés 5 min. Sans droit de liste, un
    /// ensemble vide est mis en cache (les appels suivants le renvoient sans erreur, comme en Go).
    ///
    /// # Errors
    /// `user not authorized to list all namespaces`, échec de l'API.
    pub async fn valid_namespace_names(&self) -> Result<BTreeSet<String>, Error> {
        if let Some(CacheValue::Namespaces(nn)) = self.cache_get(CACHE_NS_KEY) {
            return Ok(nn);
        }
        let ok = self
            .can_i(CLUSTER_SCOPE, &Gvr::new(known::NS), "", LIST_ACCESS)
            .await;
        if !matches!(ok, Ok(true)) {
            self.cache_add(CACHE_NS_KEY, CacheValue::Namespaces(BTreeSet::new()));
            return Err(Error::Access(
                "user not authorized to list all namespaces".to_owned(),
            ));
        }
        let client = self.dial().await?;
        let timeout = self.with_config(Config::call_timeout);
        let api: Api<Namespace> = Api::all(client);
        let list = tokio::time::timeout(timeout, api.list(&ListParams::default()))
            .await
            .map_err(|_| Error::Timeout(timeout))??;
        let nn: BTreeSet<String> = list
            .items
            .into_iter()
            .filter_map(|n| n.metadata.name)
            .collect();
        self.cache_add(CACHE_NS_KEY, CacheValue::Namespaces(nn.clone()));
        Ok(nn)
    }

    /// `CheckConnectivity` : un client neuf demande la version du serveur. En cas de succès il
    /// devient le client partagé (et un client qui était déconnecté repart de zéro) ; en cas
    /// d'échec la connexion passe en échec et le cache est vidé.
    pub async fn check_connectivity(&self) -> bool {
        let ok = self.try_connect().await;
        let mut st = self.lock();
        if ok {
            if !st.conn_ok {
                Self::reset_state(&mut st, &self.clock);
            }
        } else {
            st.conn_ok = false;
        }
        if !st.conn_ok {
            st.cache.clear();
        }
        st.conn_ok
    }

    async fn try_connect(&self) -> bool {
        let rc = match self.rest_config() {
            Ok(rc) => rc,
            Err(e) => {
                tracing::error!(error = %e, "RestConfig load failed");
                return false;
            }
        };
        let client = match self
            .dialer
            .dial(&rc, &self.default_ns(), Some(READ_TIMEOUT))
            .await
        {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(error = %e, "Unable to connect to api server");
                return false;
            }
        };
        let timeout = self.with_config(Config::call_timeout);
        match tokio::time::timeout(timeout, client.apiserver_version()).await {
            Ok(Ok(_)) => {
                self.lock().client = Some(client);
                true
            }
            Ok(Err(e)) => {
                tracing::error!(error = %e, "Unable to fetch server version");
                false
            }
            Err(_) => {
                tracing::error!("Unable to fetch server version: timeout");
                false
            }
        }
    }

    /// `HasMetrics` : metrics-server répond-il ?
    pub async fn has_metrics(&self) -> bool {
        self.supports_metrics_resources().await.is_ok()
    }

    async fn supports_metrics_resources(&self) -> Result<(), Error> {
        if let Some(CacheValue::Bool(supported)) = self.cache_get(CACHE_MX_API_KEY) {
            return if supported {
                Ok(())
            } else {
                Err(Error::NoMetricServer)
            };
        }
        let res = self.metrics_group_served().await;
        // Comme le `defer` Go : le résultat est mis en cache même quand l'appel échoue.
        self.cache_add(CACHE_MX_API_KEY, CacheValue::Bool(res.is_ok()));
        res
    }

    async fn metrics_group_served(&self) -> Result<(), Error> {
        let client = match self.dial().await {
            Ok(c) => c,
            Err(e) => {
                if self.has_active_context() {
                    tracing::warn!(error = %e, "Unable to dial API client for metrics");
                }
                return Err(e);
            }
        };
        let groups = client.list_api_groups().await?;
        let served = groups
            .groups
            .iter()
            .filter(|g| g.name == METRICS_GROUP)
            .any(|g| {
                g.versions
                    .iter()
                    .any(|v| SUPPORTED_METRICS_VERSIONS.contains(&v.version.as_str()))
            });
        if served {
            Ok(())
        } else {
            Err(Error::MetricsUnsupported)
        }
    }

    /// `SwitchContext` : change de contexte, repart d'un état neuf (cache, clients, proxy), teste
    /// la connexion puis invalide le cache de discovery.
    ///
    /// # Errors
    /// Contexte inconnu ; `no connection to cached dial` si le nouveau cluster ne répond pas.
    pub async fn switch_context(&self, name: &str) -> Result<(), Error> {
        tracing::debug!(context = name, "Switching context");
        {
            let mut st = self.lock();
            st.config.switch_context(name)?;
            Self::reset_state(&mut st, &self.clock);
            // `NewConfig(flags)` : la config repart des seuls flags (le proxy est perdu).
            st.config = Config::with_env(
                st.config.flags().clone(),
                st.config.env().clone(),
                st.config.version(),
            );
        }
        if !self.check_connectivity().await {
            tracing::warn!(context = name, "SwitchContext: connectivity check failed");
        }
        self.cached_discovery()?.invalidate();
        Ok(())
    }

    /// `reset` : cache, clients et discovery oubliés, connexion supposée bonne.
    pub fn reset(&self) {
        let mut st = self.lock();
        Self::reset_state(&mut st, &self.clock);
    }

    fn reset_state(st: &mut State, clock: &Clock) {
        st.cache = ExpireCache::new(CACHE_SIZE, Arc::clone(clock));
        st.client = None;
        st.log_client = None;
        st.discovery = None;
        st.conn_ok = true;
    }
}

/// `makeSAR`.
fn make_sar(ns: &str, gvr: &Gvr, name: &str, verb: &str) -> SelfSubjectAccessReview {
    let ns = if ns == CLUSTER_SCOPE {
        BLANK_NAMESPACE
    } else {
        ns
    };
    let opt = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                namespace: opt(ns),
                group: opt(gvr.g()),
                version: opt(gvr.v()),
                resource: opt(gvr.r()),
                subresource: opt(gvr.sub_resource()),
                name: opt(name),
                verb: opt(verb),
                ..ResourceAttributes::default()
            }),
            ..SelfSubjectAccessReviewSpec::default()
        },
        ..SelfSubjectAccessReview::default()
    }
}
