//! `Factory` de k9s (`internal/watch/factory.go`) en reflectors kube-rs (ADR-009, ADR-014).
//!
//! Un store par (`Gvr`, namespace), créé et démarré à la première demande, comme les informers de
//! client-go. La clé suit `ensureFactory` : `all`, vide et `-` donnent le store de tous les
//! namespaces (clé vide) ; les namespaces (`v1/namespaces`) sont toujours dans ce store-là. Une
//! demande pour `ns1` crée son propre store `ns1`, même si le store de tous les namespaces tourne
//! déjà : Go ne réutilise pas l'informer global pour un namespace (une factory par namespace).
//!
//! Verrous (aucun n'est tenu pendant un `await`) :
//! - `stores` (`RwLock`) : la table des stores, tenue le temps d'une recherche ou d'une insertion ;
//! - `forwarders` (`Mutex`) : les port-forwards. Ordre : `forwarders` puis `stores`, jamais
//!   l'inverse (seul `validate_port_forwards` prend les deux) ;
//! - le statut d'un store est un `tokio::sync::watch` : lecture sans attente, notification gratuite ;
//! - chaque `Store` kube-rs a son propre verrou interne, tenu le temps de copier les `Arc`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, UNIX_EPOCH};

use futures::StreamExt as _;
use k9s_cmd::labels::Selector;
use k9s_kube::{
    ApiClient, BLANK_NAMESPACE, GET_ACCESS, Gvr, LIST_ACCESS, is_all_namespace, is_cluster_wide,
    is_namespaced, known, namespaced,
};
use kube::api::{Api, ApiResource, DynamicObject};
use kube::runtime::reflector::store::Writer;
use kube::runtime::reflector::{ObjectRef, Store};
use kube::runtime::{WatchStreamExt as _, watcher};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::Error;
use crate::forwarders::{Forwarder, Forwarders};

/// Le serveur ferme chaque watch au bout de 15 s (ADR-014), sinon un GVR calme dépasse le délai de
/// lecture de 20 s du client. Le watcher le relance aussitôt.
pub const WATCH_TIMEOUT_SECS: u32 = 15;

/// `defaultWaitTime` : attente maximale de la première synchro pour une lecture « avec attente ».
pub const STORE_WAIT_TIME: Duration = Duration::from_millis(500);

/// Une erreur de watch, telle que l'UI l'affiche.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchError {
    /// Le message (kube-rs ou k9s).
    pub message: String,
    /// Le code HTTP de l'API server quand il y en a un (401, 403, 410, 500…).
    pub code: Option<u16>,
}

impl WatchError {
    fn from_watcher(e: &watcher::Error) -> Self {
        let code = match e {
            watcher::Error::InitialListFailed(k)
            | watcher::Error::WatchStartFailed(k)
            | watcher::Error::WatchFailed(k) => match k {
                kube::Error::Api(s) => Some(s.code),
                _ => None,
            },
            watcher::Error::WatchError(s) => Some(s.code),
            watcher::Error::NoResourceVersion => None,
        };
        Self {
            message: e.to_string(),
            code,
        }
    }
}

/// L'état d'un store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// La première liste complète est dans le store (`HasSynced`). Reste vrai pendant une
    /// relance de liste : le store garde l'ancien contenu jusqu'à la fin de la nouvelle.
    pub synced: bool,
    /// La dernière erreur, effacée au premier événement réussi qui suit.
    pub error: Option<WatchError>,
    /// Compteur de changements (objets, synchro ou erreur), pour éviter un rendu inutile.
    pub version: u64,
    /// La tâche tourne. Faux après un refus d'accès ou un échec de connexion : la prochaine
    /// demande relance le store (Go refait `CanI` à chaque `List`).
    pub running: bool,
}

/// Le contenu d'un store à un instant donné.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Les objets, **non triés** (ordre arbitraire, comme le lister de client-go) ; le rendu trie.
    pub objects: Vec<Arc<DynamicObject>>,
    /// L'état du store au moment de la lecture.
    pub status: Status,
}

/// La clé du store qui sert `(gvr, ns)` : namespace vide pour tous les namespaces (`all`, vide,
/// `-`) et pour la ressource `v1/namespaces`.
#[must_use]
pub fn store_key(gvr: &Gvr, ns: &str) -> (Gvr, String) {
    let ns = if gvr.is(known::NS) || is_cluster_wide(ns) {
        BLANK_NAMESPACE
    } else {
        ns
    };
    (gvr.clone(), ns.to_owned())
}

struct Entry {
    /// Type dynamique du store : sert aux URL et aux clés `ObjectRef` (le `kind` reste vide).
    dyntype: ApiResource,
    store: Store<DynamicObject>,
    status: Arc<watch::Sender<Status>>,
    task: AbortHandle,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Inner {
    api: Arc<ApiClient>,
    rt: Handle,
    stores: RwLock<HashMap<(Gvr, String), Arc<Entry>>>,
    forwarders: Mutex<Forwarders>,
}

/// Les stores d'un contexte et ses port-forwards (`Factory`). Poignée bon marché à cloner,
/// utilisable depuis un thread sans runtime : les tâches partent sur le `Handle` donné.
///
/// Changement de contexte : [`Registry::terminate`], puis on continue avec le même registre (le
/// client kube est relu à chaque démarrage de store) ou on en crée un neuf.
#[derive(Clone)]
pub struct Registry {
    inner: Arc<Inner>,
}

impl Registry {
    /// `NewFactory` : aucun store, aucune requête.
    #[must_use]
    pub fn new(api: Arc<ApiClient>, rt: Handle) -> Self {
        Self {
            inner: Arc::new(Inner {
                api,
                rt,
                stores: RwLock::default(),
                forwarders: Mutex::default(),
            }),
        }
    }

    /// `Client` : la connexion du registre.
    #[must_use]
    pub fn client(&self) -> &Arc<ApiClient> {
        &self.inner.api
    }

    fn read(&self) -> RwLockReadGuard<'_, HashMap<(Gvr, String), Arc<Entry>>> {
        self.inner
            .stores
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, HashMap<(Gvr, String), Arc<Entry>>> {
        self.inner
            .stores
            .write()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn fwd(&self) -> MutexGuard<'_, Forwarders> {
        self.inner
            .forwarders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// `ForResource` : le store de `(gvr, ns)`, démarré s'il n'existe pas ou si sa tâche s'est
    /// arrêtée (refus, pas de connexion). La dernière erreur passe au store relancé.
    fn ensure(&self, gvr: &Gvr, ns: &str) -> Arc<Entry> {
        let key = store_key(gvr, ns);
        if let Some(e) = self.read().get(&key)
            && e.status.borrow().running
        {
            return Arc::clone(e);
        }
        let mut stores = self.write();
        let error = match stores.get(&key) {
            Some(e) if e.status.borrow().running => return Arc::clone(e),
            Some(e) => e.status.borrow().error.clone(),
            None => None,
        };
        let entry = Arc::new(self.spawn(&key, error));
        stores.insert(key, Arc::clone(&entry));
        entry
    }

    fn spawn(&self, (gvr, ns): &(Gvr, String), error: Option<WatchError>) -> Entry {
        let dyntype = api_resource(gvr);
        let writer = Writer::new(dyntype.clone());
        let store = writer.as_reader();
        let (tx, _) = watch::channel(Status {
            running: true,
            error,
            ..Status::default()
        });
        let status = Arc::new(tx);
        tracing::debug!(gvr = %gvr, ns, "Starting store");
        let task = self
            .inner
            .rt
            .spawn(run(
                Arc::clone(&self.inner.api),
                gvr.clone(),
                ns.clone(),
                writer,
                Arc::clone(&status),
            ))
            .abort_handle();
        Entry {
            dyntype,
            store,
            status,
            task,
        }
    }

    /// `List` sans attente : démarre le store au besoin et renvoie son contenu tout de suite (vide
    /// tant que la première liste n'est pas finie). C'est la lecture du tick de 2 s de l'UI.
    /// `sel` filtre sur les labels, côté cache, comme le lister de Go.
    #[must_use]
    pub fn list(&self, gvr: &Gvr, ns: &str, sel: Option<&Selector>) -> Snapshot {
        let ns = cleanse(ns);
        snapshot(&self.ensure(gvr, ns), ns, sel)
    }

    /// `List` avec attente : vérifie l'accès (`list`), démarre le store et attend au plus
    /// [`STORE_WAIT_TIME`] sa première synchro.
    ///
    /// # Errors
    /// Accès refusé, pas de connexion.
    pub async fn list_wait(
        &self,
        gvr: &Gvr,
        ns: &str,
        sel: Option<&Selector>,
    ) -> Result<Snapshot, Error> {
        let ns = cleanse(ns);
        let e = self.authorized(gvr, ns, LIST_ACCESS).await?;
        wait_synced(&e).await;
        Ok(snapshot(&e, ns, sel))
    }

    /// `CanForResource` : vérifie les `verbs` sur la ressource puis démarre son store.
    ///
    /// # Errors
    /// Accès refusé, pas de connexion.
    pub async fn can_for_resource(&self, gvr: &Gvr, ns: &str, verbs: &[&str]) -> Result<(), Error> {
        self.authorized(gvr, ns, verbs).await.map(drop)
    }

    async fn authorized(&self, gvr: &Gvr, ns: &str, verbs: &[&str]) -> Result<Arc<Entry>, Error> {
        // Le nom du namespace compte pour certaines règles RBAC.
        let name = if gvr.is(known::NS) { ns } else { "" };
        if !self.inner.api.can_i(ns, gvr, name, verbs).await? {
            return Err(Error::Access(denied(verbs, ns, gvr)));
        }
        Ok(self.ensure(gvr, ns))
    }

    /// `Get` sans attente : l'objet `fqn` (`ns/nom`, ou `nom` / `-/nom` hors namespace) s'il est
    /// dans le cache. Démarre le store au besoin.
    #[must_use]
    pub fn get(&self, gvr: &Gvr, fqn: &str) -> Option<Arc<DynamicObject>> {
        let (ns, n) = namespaced(fqn);
        let ns = cleanse(ns);
        lookup(&self.ensure(gvr, ns), ns, n)
    }

    /// `Get` avec attente : vérifie l'accès (`get`), attend au plus [`STORE_WAIT_TIME`] la synchro,
    /// puis, si le cache est encore froid (grosse liste en cours), demande l'objet à l'API server.
    ///
    /// # Errors
    /// Accès refusé, pas de connexion, objet absent (`<ressource>.<groupe> "<nom>" not found`).
    pub async fn get_wait(&self, gvr: &Gvr, fqn: &str) -> Result<Arc<DynamicObject>, Error> {
        let (ns, n) = namespaced(fqn);
        let ns = cleanse(ns);
        // RBAC d'un namespace : son nom sert de namespace (RoleBindings internes).
        let auth_ns = if gvr.is(known::NS) { n } else { ns };
        if !self.inner.api.can_i(auth_ns, gvr, n, GET_ACCESS).await? {
            return Err(Error::Access(denied(GET_ACCESS, auth_ns, gvr)));
        }
        let e = self.ensure(gvr, ns);
        wait_synced(&e).await;
        if !e.status.borrow().synced {
            let client = self.inner.api.dial().await?;
            let api: Api<DynamicObject> = if is_cluster_wide(ns) {
                Api::all_with(client, &e.dyntype)
            } else {
                Api::namespaced_with(client, ns, &e.dyntype)
            };
            let o = api.get(n).await.map_err(k9s_kube::Error::from)?;
            return Ok(Arc::new(o));
        }
        lookup(&e, ns, n).ok_or_else(|| Error::NotFound(not_found(gvr, n)))
    }

    /// Le statut de `(gvr, ns)` et ses changements, store démarré au besoin. L'UI peut s'en
    /// servir pour rafraîchir plus tôt ; le flux se ferme si le store est arrêté ou relancé.
    #[must_use]
    pub fn subscribe(&self, gvr: &Gvr, ns: &str) -> watch::Receiver<Status> {
        self.ensure(gvr, cleanse(ns)).status.subscribe()
    }

    /// Arrête et oublie le store de `(gvr, ns)`.
    pub fn stop(&self, gvr: &Gvr, ns: &str) {
        let key = store_key(gvr, cleanse(ns));
        let removed = self.write().remove(&key);
        drop(removed);
    }

    /// `Terminate` : arrête tous les stores et tous les port-forwards (changement de contexte,
    /// sortie). Le registre reste utilisable : les stores repartent à la demande suivante.
    pub fn terminate(&self) {
        let stores = std::mem::take(&mut *self.write());
        drop(stores);
        self.fwd().delete_all();
    }

    /// Les stores existants, triés (`DumpFactory`).
    #[must_use]
    pub fn keys(&self) -> Vec<(Gvr, String)> {
        let mut keys: Vec<_> = self.read().keys().cloned().collect();
        keys.sort();
        keys
    }

    /// `AddForwarder` : enregistre `pf` sous sa clé `id()`.
    pub fn add_forwarder(&self, pf: Arc<dyn Forwarder>) {
        self.fwd().insert(pf.id(), pf);
    }

    /// `DeleteForwarder` : arrête les forwards de `path` ; renvoie leur nombre.
    pub fn delete_forwarder(&self, path: &str) -> usize {
        let count = self.fwd().kill(path);
        tracing::warn!(count, gvr = path, "Deleted portforward");
        count
    }

    /// `Forwarders` : une copie des forwards actifs.
    #[must_use]
    pub fn forwarders(&self) -> Forwarders {
        self.fwd().clone()
    }

    /// `ForwarderFor`.
    #[must_use]
    pub fn forwarder_for(&self, path: &str) -> Option<Arc<dyn Forwarder>> {
        self.fwd().get(path)
    }

    /// `ValidatePortForwards` : arrête les forwards dont le pod a disparu ou a été recréé après le
    /// forward. Une clé mal formée arrête la vérification (comme en Go). Écart : un store de pods
    /// pas encore synchronisé ne tue rien (Go tue le forward sur un cache froid).
    pub fn validate_port_forwards(&self) {
        let pod = Gvr::new(known::POD);
        let mut ff = self.fwd();
        let keys: Vec<String> = ff.keys().map(str::to_owned).collect();
        for k in keys {
            let tokens: Vec<&str> = k.split(':').collect();
            if tokens.len() != 2 {
                tracing::error!(key = %k, "Invalid port-forward key");
                return;
            }
            let path = tokens[0].split('|').next().unwrap_or_default();
            let (ns, n) = namespaced(path);
            let ns = cleanse(ns);
            let e = self.ensure(&pod, ns);
            if !e.status.borrow().synced {
                continue;
            }
            let Some(f) = ff.get(&k) else { continue };
            let stale = lookup(&e, ns, n).is_none_or(|o| {
                let created = o
                    .metadata
                    .creation_timestamp
                    .as_ref()
                    .map_or(i64::MIN, |t| t.0.as_second());
                let age = f
                    .age()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
                created > age
            });
            if stale {
                f.stop();
                ff.remove(&k);
            }
        }
    }
}

/// `all` devient vide (`IsAllNamespace`).
fn cleanse(ns: &str) -> &str {
    if is_all_namespace(ns) {
        BLANK_NAMESPACE
    } else {
        ns
    }
}

fn api_resource(gvr: &Gvr) -> ApiResource {
    ApiResource {
        group: gvr.g().to_owned(),
        version: gvr.v().to_owned(),
        api_version: gvr.gv().api_version(),
        kind: String::new(),
        plural: gvr.r().to_owned(),
    }
}

/// Le message de refus de `CanForResource` : `[list watch] access denied on resource "ns":"gvr"`.
fn denied(verbs: &[&str], ns: &str, gvr: &Gvr) -> String {
    format!(
        "[{}] access denied on resource {ns:?}:{:?}",
        verbs.join(" "),
        gvr.as_str()
    )
}

/// `errors.NewNotFound(GroupResource, name)` de client-go.
fn not_found(gvr: &Gvr, name: &str) -> String {
    if gvr.g().is_empty() {
        format!("{} {name:?} not found", gvr.r())
    } else {
        format!("{}.{} {name:?} not found", gvr.r(), gvr.g())
    }
}

fn snapshot(e: &Entry, ns: &str, sel: Option<&Selector>) -> Snapshot {
    let status = e.status.borrow().clone();
    let no_labels = BTreeMap::new();
    // `ByNamespace(ns)` : seul un namespace précis filtre (les namespaces eux-mêmes n'en ont pas).
    let objects = e
        .store
        .state()
        .into_iter()
        .filter(|o| !is_namespaced(ns) || o.metadata.namespace.as_deref() == Some(ns))
        .filter(|o| sel.is_none_or(|s| s.matches(o.metadata.labels.as_ref().unwrap_or(&no_labels))))
        .collect();
    Snapshot { objects, status }
}

fn lookup(e: &Entry, ns: &str, name: &str) -> Option<Arc<DynamicObject>> {
    let mut r = ObjectRef::new_with(name, e.dyntype.clone());
    if !is_cluster_wide(ns) {
        r = r.within(ns);
    }
    e.store.get(&r)
}

/// `waitForCacheSync` : au plus [`STORE_WAIT_TIME`], pour ce store seulement.
async fn wait_synced(e: &Entry) {
    let mut rx = e.status.subscribe();
    let ready = rx.wait_for(|s| s.synced || !s.running);
    if tokio::time::timeout(STORE_WAIT_TIME, ready).await.is_err() {
        tracing::debug!("store not synced after {STORE_WAIT_TIME:?}");
    }
}

/// La tâche d'un store : `CanI(list)`, client, puis list + watch jusqu'à l'arrêt.
async fn run(
    api: Arc<ApiClient>,
    gvr: Gvr,
    ns: String,
    writer: Writer<DynamicObject>,
    status: Arc<watch::Sender<Status>>,
) {
    let client = match connect(&api, &gvr, &ns).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(gvr = %gvr, ns, error = %e, "store not started");
            status.send_modify(|s| {
                s.running = false;
                s.error = Some(WatchError {
                    message: e.to_string(),
                    code: None,
                });
                s.version += 1;
            });
            return;
        }
    };
    let dyntype = api_resource(&gvr);
    let resource: Api<DynamicObject> = if ns.is_empty() {
        Api::all_with(client, &dyntype)
    } else {
        Api::namespaced_with(client, &ns, &dyntype)
    };
    let cfg = watcher::Config::default()
        .any_semantic()
        .timeout(WATCH_TIMEOUT_SECS);
    let stream = watcher(resource, cfg)
        .default_backoff()
        // k9s masque déjà les managedFields ; les garder coûte ~25 % de RSS (ADR-014).
        .modify(|o: &mut DynamicObject| o.metadata.managed_fields = None)
        .reflect(writer);
    let mut stream = std::pin::pin!(stream);
    while let Some(ev) = stream.next().await {
        if let Err(e) = &ev {
            tracing::warn!(gvr = %gvr, ns, error = %e, "watch failed");
        }
        status.send_if_modified(|s| record(s, &ev));
    }
}

async fn connect(api: &ApiClient, gvr: &Gvr, ns: &str) -> Result<kube::Client, Error> {
    let name = if gvr.is(known::NS) { ns } else { "" };
    if !api.can_i(ns, gvr, name, LIST_ACCESS).await? {
        return Err(Error::Access(denied(LIST_ACCESS, ns, gvr)));
    }
    Ok(api.dial().await?)
}

/// Reporte un événement du watcher sur le statut ; renvoie vrai s'il a changé.
fn record(s: &mut Status, ev: &Result<watcher::Event<DynamicObject>, watcher::Error>) -> bool {
    match ev {
        // Début de liste : le store ne change qu'à `InitDone`.
        Ok(watcher::Event::Init) => return false,
        Ok(watcher::Event::InitApply(_)) => {
            if s.error.take().is_none() {
                return false;
            }
        }
        Ok(watcher::Event::InitDone) => {
            s.synced = true;
            s.error = None;
        }
        Ok(watcher::Event::Apply(_) | watcher::Event::Delete(_)) => s.error = None,
        Err(e) => s.error = Some(WatchError::from_watcher(e)),
    }
    s.version += 1;
    true
}
