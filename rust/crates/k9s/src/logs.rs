//! La vraie source des logs (`dao.Pod.TailLogs`, `tailLogs`, `readLogs`, `podLogs`) : une tâche
//! tokio par conteneur sur le client sans délai de lecture (`dial_logs`, ADR-014), et
//! l'ouverture de la vue des logs par le contrôleur.
//!
//! Les lignes vont dans l'[`Inbox`] de la vue ; un `Msg::Tick` réveille la boucle (au plus toutes
//! les 50 ms, le `flushTimeout` de k9s), sinon la vue les lit au tick suivant.
//!
//! Écarts avec le Go : pas de `CanI` sur `pods/log` (le refus du serveur s'affiche) ; le
//! premier échec d'un flux part en flash (Go réessaie en silence) ; les pods d'un deployment
//! sont listés par l'API, pas lus dans le cache des watchs.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::{AsyncBufRead, AsyncBufReadExt};
use k8s_openapi::api::core::v1::Pod;
use k9s_kube::{ApiClient, namespaced};
use k9s_tui::views::logs::{
    Containers, Inbox, LogEvent, LogOptions, LogParams, LogRequest, LogSource, LogTarget, LogView,
    Streams, error_item, pod_streams,
};
use k9s_tui::{AppState, Msg};
use kube::api::{Api, ListParams};
use tokio::runtime::Handle;
use tokio::task::AbortHandle;

use crate::app::{Controller, Session};

/// `logRetryCount`.
const RETRIES: u32 = 20;
/// `logBackoffInitial`.
const BACKOFF_INITIAL: Duration = Duration::from_millis(500);
/// `logBackoffMax / 2` : l'intervalle maximal du backoff exponentiel.
const BACKOFF_MAX: Duration = Duration::from_secs(15);
/// `defaultFlushTimeout` : délai minimal entre deux réveils de la boucle.
const FLUSH: Duration = Duration::from_millis(50);

/// Réveille la boucle de l'UI quand des lignes arrivent, au plus toutes les [`FLUSH`].
struct Waker {
    tx: Sender<Msg>,
    last: Mutex<Option<Instant>>,
}

impl Waker {
    fn wake(&self) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|t| t.elapsed() < FLUSH) {
            return;
        }
        let now = Instant::now();
        *last = Some(now);
        let _ = self.tx.send(Msg::Tick(now));
    }
}

/// Les tâches d'une vue ; une tâche ajoutée après l'arrêt est tuée tout de suite.
#[derive(Clone, Default)]
struct Tasks(Arc<Mutex<(Vec<AbortHandle>, bool)>>);

impl Tasks {
    fn add(&self, h: AbortHandle) {
        let mut st = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if st.1 {
            h.abort();
        } else {
            st.0.push(h);
        }
    }
}

/// Lâché avec la vue : arrête tous ses flux.
struct Guard(Tasks);

impl Drop for Guard {
    fn drop(&mut self) {
        let mut st = (self.0).0.lock().unwrap_or_else(PoisonError::into_inner);
        st.1 = true;
        for h in st.0.drain(..) {
            h.abort();
        }
    }
}

/// Ce que partage chaque tâche d'un flux.
#[derive(Clone)]
struct Ctx {
    api: Arc<ApiClient>,
    waker: Arc<Waker>,
    inbox: Inbox,
    tasks: Tasks,
}

impl Ctx {
    fn push(&self, ev: LogEvent) {
        if self.inbox.push(ev) {
            self.waker.wake();
        }
    }

    fn spawn_stream(&self, rt: &Handle, o: LogOptions) {
        let me = self.clone();
        let h = rt.spawn(async move { me.stream(o).await });
        self.tasks.add(h.abort_handle());
    }

    /// `tailLogs` : demande, lecture, et nouvelles tentatives avec backoff.
    async fn stream(&self, o: LogOptions) {
        let (ns, name) = namespaced(&o.path);
        let (ns, name) = (ns.to_owned(), name.to_owned());
        let lp = kube_params(&o.to_params());
        let info = o.info();
        let mut delay = BACKOFF_INITIAL;
        let mut reported = false;
        for _ in 0..RETRIES {
            let reader = async {
                let c = self.api.dial_logs().await.map_err(|e| e.to_string())?;
                Api::<Pod>::namespaced(c, &ns)
                    .log_stream(&name, &lp)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            match reader {
                Ok(r) => match read_lines(r, &o, |ev| self.push(ev)).await {
                    Ok(()) => return,
                    Err(e) => {
                        tracing::debug!(container = %info, error = %e, "Log stream error, retrying");
                    }
                },
                Err(e) => {
                    tracing::error!(container = %info, error = %e, "Log request failed");
                    if !reported {
                        reported = true;
                        self.push(LogEvent::Failed(format!("logs {info}: {e}")));
                    }
                }
            }
            if self.should_stop(&ns, &name).await {
                tracing::debug!(container = %info, "Stopping log retry - pod is terminating or deleted");
                return;
            }
            tokio::time::sleep(delay).await;
            delay = delay.mul_f64(1.5).min(BACKOFF_MAX);
        }
        let msg = format!("failed to maintain log stream after {RETRIES} retries");
        self.push(LogEvent::Line(error_item(&o, &msg)));
    }

    /// `shouldStopRetrying` : pod introuvable, en suppression ou terminé.
    async fn should_stop(&self, ns: &str, name: &str) -> bool {
        let Ok(c) = self.api.dial().await else {
            return true;
        };
        match Api::<Pod>::namespaced(c, ns).get(name).await {
            Err(_) => true,
            Ok(p) => {
                let phase = p.status.and_then(|s| s.phase);
                p.metadata.deletion_timestamp.is_some()
                    || matches!(phase.as_deref(), Some("Succeeded" | "Failed"))
            }
        }
    }

    /// `podLogs` : les pods du sélecteur, puis un flux par conteneur de chacun.
    async fn pods(&self, rt: Handle, opts: LogOptions, selector: String) {
        let (ns, _) = namespaced(&opts.path);
        let listed = async {
            let c = self.api.dial().await.map_err(|e| e.to_string())?;
            Api::<Pod>::namespaced(c, ns)
                .list(&ListParams::default().labels(&selector))
                .await
                .map_err(|e| e.to_string())
        }
        .await;
        let pods = match listed {
            Ok(l) => l.items,
            Err(e) => {
                self.push(LogEvent::Failed(e));
                return;
            }
        };
        for p in pods {
            let spec = serde_json::to_value(&p.spec).unwrap_or_default();
            let cc = Containers::from_spec(p.metadata.annotations.as_ref(), &spec);
            let mut o = opts.clone();
            o.multi_pods = true;
            o.path = format!(
                "{}/{}",
                p.metadata.namespace.unwrap_or_default(),
                p.metadata.name.unwrap_or_default()
            );
            for s in pod_streams(&o, &cc) {
                self.spawn_stream(&rt, s);
            }
        }
    }
}

/// `readLogs` : une ligne par `\n` ; à la fin du flux, la ligne partielle puis
/// `stream closed: EOF for …`. `Err` : erreur de lecture, à retenter.
async fn read_lines(
    r: impl AsyncBufRead,
    o: &LogOptions,
    push: impl Fn(LogEvent),
) -> Result<(), String> {
    let mut r = std::pin::pin!(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf).await {
            Ok(0) => {
                let msg = format!("stream closed: EOF for {}", o.info());
                push(LogEvent::Line(error_item(o, &msg)));
                return Ok(());
            }
            Ok(_) => {
                let s = String::from_utf8_lossy(&buf);
                let line = s.trim_end_matches(['\n', '\r']).to_owned();
                push(LogEvent::Line(o.to_log_item(line)));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Nos paramètres vers ceux de kube.
fn kube_params(p: &LogParams) -> kube::api::LogParams {
    kube::api::LogParams {
        container: p.container.clone(),
        follow: p.follow,
        limit_bytes: p.limit_bytes,
        pretty: false,
        previous: p.previous,
        since_seconds: p.since_seconds,
        since_time: None,
        tail_lines: p.tail_lines,
        timestamps: p.timestamps,
    }
}

/// La source branchée sur le cluster.
pub struct KubeLogSource {
    api: Arc<ApiClient>,
    rt: Handle,
    waker: Arc<Waker>,
}

impl std::fmt::Debug for KubeLogSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KubeLogSource").finish_non_exhaustive()
    }
}

impl KubeLogSource {
    /// Une source sur `api` ; les tâches partent sur `rt`, les réveils sur `tx`.
    #[must_use]
    pub fn new(api: Arc<ApiClient>, rt: Handle, tx: Sender<Msg>) -> Self {
        Self {
            api,
            rt,
            waker: Arc::new(Waker {
                tx,
                last: Mutex::new(None),
            }),
        }
    }
}

impl LogSource for KubeLogSource {
    fn tail(&self, req: &LogRequest, inbox: Inbox) -> Streams {
        let ctx = Ctx {
            api: Arc::clone(&self.api),
            waker: Arc::clone(&self.waker),
            inbox,
            tasks: Tasks::default(),
        };
        match &req.target {
            LogTarget::Pod(cc) => {
                for o in pod_streams(&req.opts, cc) {
                    ctx.spawn_stream(&self.rt, o);
                }
            }
            LogTarget::Pods { selector } => {
                let (me, rt) = (ctx.clone(), self.rt.clone());
                let (opts, sel) = (req.opts.clone(), selector.clone());
                let h = self.rt.spawn(async move { me.pods(rt, opts, sel).await });
                ctx.tasks.add(h.abort_handle());
            }
        }
        Box::new(Guard(ctx.tasks))
    }

    fn waker(&self) -> Option<k9s_tui::views::Wake> {
        let w = Arc::clone(&self.waker);
        Some(Arc::new(move || w.wake()))
    }
}

impl<S: Session> Controller<S> {
    /// `showLogs` : empile la vue des logs, avec la config du logger du moment.
    pub fn open_logs(&mut self, st: &mut AppState, req: LogRequest) {
        let Some(src) = self.logs.clone() else {
            st.flash_mut().err("logs are not available");
            return;
        };
        let settings = self.session.log_settings();
        st.push_view(Box::new(LogView::new(req, settings, src)));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn opts() -> LogOptions {
        LogOptions {
            path: "ns/p".into(),
            container: "app".into(),
            lines: 100,
            since_seconds: -1,
            ..LogOptions::default()
        }
    }

    #[test]
    fn lecture_des_lignes_et_fin_du_flux() {
        let data = b"t1 one\r\nt2 two\nt3 partial".to_vec();
        let got = RefCell::new(Vec::new());
        let res = futures::executor::block_on(read_lines(
            futures::io::Cursor::new(data),
            &opts(),
            |ev| got.borrow_mut().push(ev),
        ));
        assert_eq!(res, Ok(()));
        let got = got.into_inner();
        let texts: Vec<_> = got
            .iter()
            .map(|e| match e {
                LogEvent::Line(i) => (i.text.clone(), i.is_error, i.container.clone()),
                LogEvent::Failed(m) => (m.clone(), true, String::new()),
            })
            .collect();
        assert_eq!(texts[0], ("t1 one".into(), false, "app".into()));
        assert_eq!(texts[1], ("t2 two".into(), false, "app".into()));
        assert_eq!(texts[2], ("t3 partial".into(), false, "app".into()));
        assert!(texts[3].1, "erreur de fin");
        assert!(
            texts[3].0.ends_with(" stream closed: EOF for ns/p (app)"),
            "{:?}",
            texts[3]
        );
    }

    #[test]
    fn parametres_kube() {
        let mut o = opts();
        o.since_seconds = 60;
        o.previous = true;
        let p = kube_params(&o.to_params());
        assert_eq!(p.container.as_deref(), Some("app"));
        assert!(p.follow && p.timestamps && p.previous);
        assert_eq!((p.tail_lines, p.since_seconds), (Some(100), Some(60)));
    }
}
