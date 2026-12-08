//! Le démarrage (`cmd/root.go` `run` + `loadConfiguration`, `view.App.Init`) : logs, connexion,
//! config k9s, skin, discovery et alias, puis la boucle de l'interface.
//!
//! Écritures (ADR-031) : l'état par contexte (`clusters/<cluster>/<ctx>/config.yaml`) s'écrit
//! comme en Go, d'un bloc et avec un `.bak` à sa première écriture de la session. Sans
//! `K9S_RS_WRITE_CONFIG=1`, `config.yaml` global et les autres fichiers de config ne sont ni
//! créés ni écrits. Le fichier de logs et le cache de discovery s'écrivent toujours.

use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use k9s_config::alias::Aliases;
use k9s_config::config::{Config, Runtime as CfgRuntime};
use k9s_config::kube::{Connection, KubeContext, KubeSettings};
use k9s_config::paths::{DEFAULT_DIR_MOD, Env, Locations, ensure_dir_path};
use k9s_config::schema::Validator;
use k9s_config::styles::Styles;
use k9s_kube::{ApiClient, KubeDialer, NA};
use k9s_tui::views::{BrowserEnv, DataSource};
use k9s_tui::{AppState, ClusterMeta, FlashLevel, Msg, Theme};
use k9s_watch::Registry;
use tokio::runtime::Handle;

use crate::app::{ConfigSession, Controller};
use crate::cli::{Cli, Sub, info_text, version_text};
use crate::command::Commands;
use crate::meta::Metas;
use crate::source::KubeSource;

/// Version de k9s-rs (en-tête, User-Agent).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Variable qui autorise l'écriture de `config.yaml` global et des autres fichiers de config
/// (ADR-031) ; l'état par contexte s'écrit sans elle.
pub const WRITE_ENV: &str = "K9S_RS_WRITE_CONFIG";
/// Période de rafraîchissement des infos du cluster (`clusterInfoRefresh`).
const CLUSTER_REFRESH: Duration = Duration::from_secs(15);
/// Délai maximal de la discovery au démarrage.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);

/// Erreur fatale du démarrage, affichée sur la sortie d'erreur.
pub type BootError = String;

/// L'accès au kubeconfig et à la connexion pour la config k9s.
pub(crate) struct Kube {
    pub(crate) api: Arc<ApiClient>,
    pub(crate) rt: Handle,
}

impl KubeSettings for Kube {
    fn current_context_name(&self) -> Result<String, String> {
        self.api
            .with_config(k9s_kube::Config::current_context_name)
            .map_err(|e| e.to_string())
    }

    fn get_context(&self, name: &str) -> Result<KubeContext, String> {
        self.api
            .with_config(|c| c.get_context(name))
            .map(|c| KubeContext {
                cluster: c.cluster,
                namespace: c.namespace,
            })
            .map_err(|e| e.to_string())
    }

    fn set_proxy(&self, address: &str) {
        self.api
            .with_config_mut(|c| c.set_proxy(Some(address.to_owned())));
    }
}

impl Connection for Kube {
    fn is_valid_namespace(&self, ns: &str) -> bool {
        self.rt.block_on(self.api.is_valid_namespace(ns))
    }

    fn set_proxy_and_check(&self, address: &str) -> Option<bool> {
        self.set_proxy(address);
        Some(self.rt.block_on(self.api.check_connectivity()))
    }
}

/// `exec.LookPath` : un exécutable du `PATH`, sans le lancer.
fn in_path(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p).any(|d| std::fs::metadata(d.join(bin)).is_ok_and(|m| m.is_file()))
    })
}

fn level(l: &str) -> tracing::Level {
    match l {
        "debug" => tracing::Level::DEBUG,
        "warn" => tracing::Level::WARN,
        "error" => tracing::Level::ERROR,
        _ => tracing::Level::INFO,
    }
}

/// Les logs vont dans le fichier de k9s, jamais sur le terminal.
fn init_logs(path: &str, lvl: &str) -> Result<(), BootError> {
    ensure_dir_path(path, DEFAULT_DIR_MOD).map_err(|e| format!("log dir init failed: {e}"))?;
    let f: File = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("log file {path:?} init failed: {e}"))?;
    tracing_subscriber::fmt()
        .with_writer(Mutex::new(f))
        .with_ansi(false)
        .with_max_level(level(lvl))
        .init();
    Ok(())
}

/// `activeSkin` : `K9S_SKIN`, puis le skin du contexte, puis `ui.skin` ; le fichier doit exister.
pub(crate) fn theme(config: &Config, env: &Env, loc: &Locations, validator: &Validator) -> Theme {
    let invert = config.k9s.ui.invert;
    let mut styles = Styles::new();
    styles.reset(invert);
    let ctx_skin = config
        .k9s
        .active_config()
        .and_then(|c| c.context.as_ref())
        .map(|c| c.skin.clone())
        .unwrap_or_default();
    let skin = [
        env.get("K9S_SKIN"),
        ctx_skin.as_str(),
        config.k9s.ui.skin.as_str(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .map(|s| loc.skin_file(s))
    .find(|p| std::path::Path::new(p).exists());
    if let Some(path) = skin
        && let Err(e) = styles.load(&path, invert, validator)
    {
        tracing::warn!(skin = %path, error = %e, "Unable to load skin, using stock skin");
        styles = Styles::new();
        styles.reset(invert);
    }
    Theme::new(styles)
}

/// Alias (`Aliases.Load` sans créer `aliases.yaml`) et métadonnées de la discovery.
pub(crate) fn commands(
    api: &ApiClient,
    rt: &Handle,
    config: &mut Config,
    validator: &Validator,
) -> Commands {
    let metas = if api.connection_ok() {
        let found = rt.block_on(async {
            let d = api.cached_discovery().map_err(|e| e.to_string())?;
            let c = api.dial().await.map_err(|e| e.to_string())?;
            tokio::time::timeout(DISCOVERY_TIMEOUT, d.server_groups_and_resources(&c))
                .await
                .map_err(|_| "discovery timed out".to_owned())?
                .map_err(|e| e.to_string())
        });
        match found {
            Ok(d) => Metas::load(&d.preferred_resources()),
            Err(e) => {
                tracing::error!(error = %e, "Load cluster resources failed");
                Metas::load(&[])
            }
        }
    } else {
        Metas::load(&[])
    };
    let mut aliases = Aliases::new();
    aliases.load_default_aliases();
    let global = if config.global_writes() {
        config
            .rt
            .locations
            .ensure_aliases_cfg_file()
            .unwrap_or_else(|_| config.rt.locations.aliases_file.clone())
    } else {
        config.rt.locations.aliases_file.clone()
    };
    for path in [global, config.context_aliases_path()] {
        if let Err(e) = aliases.load_file(&path, validator) {
            tracing::error!(path, error = %e, "Aliases load failed");
        }
    }
    metas.define_aliases(&mut aliases);
    Commands { aliases, metas }
}

/// Les infos de l'en-tête (`model.ClusterInfo`), sans métriques. Le contexte est relu après
/// l'appel au serveur : un changement de contexte en cours ne laisse pas l'ancien nom.
pub(crate) async fn cluster_meta(api: &ApiClient) -> ClusterMeta {
    let or_na = |r: Result<String, k9s_kube::Error>| {
        r.ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| NA.to_owned())
    };
    let k8s = match api.server_version().await {
        Ok(v) => v.git_version,
        Err(_) => NA.to_owned(),
    };
    let context = api.active_context();
    ClusterMeta {
        context: if context.is_empty() {
            NA.to_owned()
        } else {
            context.to_owned()
        },
        cluster: or_na(api.with_config(k9s_kube::Config::current_cluster_name)),
        user: or_na(api.with_config(k9s_kube::Config::current_user_name)),
        k9s_version: VERSION.to_owned(),
        k9s_latest: None,
        k8s_version: k8s,
        cpu: None,
        mem: None,
    }
}

/// Le point d'entrée : sous-commandes, ou l'interface.
///
/// # Errors
/// Erreur fatale (logs, `kubectl` absent, terminal).
pub fn run(cli: &Cli) -> Result<(), BootError> {
    let env = Env::from_process();
    let loc = Locations::resolve(&env);
    let mut out = std::io::stdout();
    match &cli.command {
        Some(Sub::Version { short }) => {
            let _ = out.write_all(version_text(*short, VERSION, "dev", NA).as_bytes());
            return Ok(());
        }
        Some(Sub::Info) => {
            let rows = [
                ("Config", loc.config_file.as_str()),
                ("Custom Views", &loc.views_file),
                ("Custom Jumps", &loc.jumps_file),
                ("Plugins", &loc.plugins_file),
                ("Hotkeys", &loc.hotkeys_file),
                ("Aliases", &loc.aliases_file),
                ("Skins", &loc.skins_dir),
                ("Context Configs", &loc.contexts_dir),
                ("Logs", &loc.log_file),
                ("Benchmarks", &loc.benchmarks_dir),
                ("ScreenDumps", &loc.dumps_dir),
            ];
            let _ = out.write_all(info_text(VERSION, &rows).as_bytes());
            return Ok(());
        }
        None => {}
    }
    if !in_path("kubectl") {
        return Err("kubectl not found in PATH: k9s-rs needs it (ADR-005)".to_owned());
    }
    let write = env.get(WRITE_ENV) == "1";
    let flags = cli.k9s_flags(&loc.log_file);
    if write {
        loc.ensure()
            .map_err(|e| format!("config dirs init failed: {e}"))?;
    }
    init_logs(
        flags.log_file.as_deref().unwrap_or(&loc.log_file),
        flags.log_level.as_deref().unwrap_or("info"),
    )?;
    tracing::info!(version = VERSION, write, "🐶 K9s-rs starting up...");
    if !in_path("helm") {
        tracing::warn!("helm not found in PATH: helm actions will be unavailable (ADR-005)");
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime init failed: {e}"))?;
    let handle = rt.handle().clone();
    let res = run_ui(cli, env, loc, flags, write, &handle);
    rt.shutdown_timeout(Duration::from_secs(1));
    res
}

fn run_ui(
    cli: &Cli,
    env: Env,
    loc: Locations,
    flags: k9s_config::k9s::Flags,
    write: bool,
    rt: &Handle,
) -> Result<(), BootError> {
    let kcfg = k9s_kube::Config::new(cli.config_flags(), VERSION);
    let api = Arc::new(ApiClient::new(kcfg, Arc::new(KubeDialer)));
    if let Err(e) = rt.block_on(api.init()) {
        tracing::error!(error = %e, "Kubernetes connection init failed");
    }
    let validator = Arc::new(Validator::new().map_err(|e| e.to_string())?);
    let kube = Arc::new(Kube {
        api: Arc::clone(&api),
        rt: rt.clone(),
    });
    let env = Arc::new(env);
    let cfg_rt = CfgRuntime {
        locations: Arc::new(loc.clone()),
        env: Arc::clone(&env),
        validator: Arc::clone(&validator),
        kube: kube.clone(),
        conn: Some(kube),
        write: true,
    };
    let mut config = Config::new(cfg_rt).with_global_writes(write);
    if let Err(e) = config.load(&loc.config_file, false) {
        tracing::warn!(error = %e, "Fail to load global/context configuration");
    }
    config.k9s.override_with(&flags);
    let mut kf = cli.kube_flags();
    if let Err(e) = config.refine(Some(&mut kf), Some(&flags)) {
        tracing::error!(error = %e, "Fail to refine k9s config");
    }
    if let Some(t) = &kf.timeout {
        api.with_config_mut(|c| c.set_request_timeout(t));
    }
    let context = config.k9s.active_context_name().to_owned();
    let mut conn_error = None;
    if !context.is_empty() {
        if !rt.block_on(api.check_connectivity()) || !api.connection_ok() {
            tracing::warn!("💣 Kubernetes connectivity toast!");
            conn_error = Some(format!("k8s connection failed for context: {context}"));
        } else {
            tracing::info!("✅ Kubernetes connectivity OK");
        }
    } else {
        tracing::info!("No context configured");
    }
    if let Err(e) = config.save(false) {
        tracing::error!(error = %e, "K9s config save failed");
    }
    if !config.k9s.default_view.is_empty() {
        let v = config.k9s.default_view.clone();
        config.set_active_view(&v);
    }

    let theme = theme(&config, &env, &loc, &validator);
    let commands = commands(&api, rt, &mut config, &validator);
    let registry = Registry::new(Arc::clone(&api), rt.clone());
    let kube_source = Rc::new(KubeSource::new(registry.clone(), rt.clone()));
    let source: Rc<dyn DataSource> = kube_source.clone();
    let benv = Rc::new(BrowserEnv {
        source,
        refresh: config.k9s.refresh_duration(),
        gpu_vendors: config.k9s.known_gpu_vendors.values().cloned().collect(),
        clock: Rc::new(jiff::Timestamp::now),
        namespaces: RefCell::default(),
        read_only: std::cell::Cell::new(config.k9s.is_read_only()),
    });

    let mut st = AppState::from_k9s(theme, &config.k9s);
    st.completion.aliases = commands.completions();
    if api.connection_ok() {
        st.completion.namespaces = rt.block_on(api.valid_namespace_names()).unwrap_or_default();
    }
    st.completion.contexts = api
        .with_config(k9s_kube::Config::context_names)
        .map(|n| n.into_iter().collect())
        .unwrap_or_default();
    if let Some(e) = &conn_error {
        st.flash_mut().set(FlashLevel::Err, e.clone());
    }

    let runtime = k9s_tui::Runtime::new();
    let tx = runtime.sender();
    let info_api = Arc::clone(&api);
    rt.spawn(async move {
        loop {
            let meta = cluster_meta(&info_api).await;
            if tx.send(Msg::ClusterInfo(meta)).is_err() {
                break;
            }
            tokio::time::sleep(CLUSTER_REFRESH).await;
        }
    });

    let connected = api.connection_ok();
    let ops: Arc<dyn crate::details::ClusterOps> =
        Arc::new(crate::details::KubeCluster::new(Arc::clone(&api)));
    let mut ctrl = Controller {
        commands,
        session: ConfigSession {
            config,
            api: Arc::clone(&api),
            registry: registry.clone(),
            source: kube_source,
            rt: rt.clone(),
        },
        env: benv,
        logs: Some(Rc::new(crate::logs::KubeLogSource::new(
            Arc::clone(&api),
            rt.clone(),
            runtime.sender(),
        ))),
        details: Some(Rc::new(crate::details::KubeDetails::new(
            Arc::clone(&ops),
            Arc::new(crate::details::Kubectl::default()),
            rt.clone(),
            Some(runtime.sender()),
        ))),
        deleter: Some(Rc::new(crate::details::KubeDeleter::new(
            ops,
            rt.clone(),
            runtime.sender(),
        ))),
    };
    ctrl.start(&mut st, connected);
    let res = runtime.run(&mut st, |st, c| ctrl.on_cmd(st, c));
    // `BailOut` : la sortie sauve l'état du contexte actif (`Save(true)`).
    if let Err(e) = ctrl.session.config.save(true) {
        tracing::error!(error = %e, "Config save failed!");
    }
    registry.terminate();
    res.map_err(|e| format!("terminal error: {e}"))
}
