//! Clé `k9s` de `config.yaml` (`k9s.go`, `types.go`, `logger.go`, `threshold.go`,
//! `shell_pod.go`, `scans.go`, `flags.go`).

use std::collections::BTreeMap;

use crate::context::{Context, ContextConfig};
use crate::duration;
use crate::go_yaml_struct;

/// Taux de rafraîchissement par défaut et minimal, en secondes (`DefaultRefreshRate`).
pub const DEFAULT_REFRESH_RATE: f32 = 2.0;
/// Nombre de tentatives de connexion par défaut.
pub const DEFAULT_MAX_CONN_RETRY: i32 = 5;
/// Variable d'environnement de l'adresse des port-forwards.
pub const ENV_PF_ADDRESS: &str = "K9S_DEFAULT_PF_ADDRESS";
/// Adresse des port-forwards par défaut.
pub const DEFAULT_PF_ADDRESS: &str = "localhost";
/// Niveau de log par défaut.
pub const DEFAULT_LOG_LEVEL: &str = "info";
/// Clé CPU des seuils.
pub const CPU: &str = "cpu";
/// Clé mémoire des seuils.
pub const MEM: &str = "memory";

/// Lignes de logs affichées par défaut.
pub const DEFAULT_LOGGER_TAIL_COUNT: i64 = 100;
/// Nombre maximal de lignes de logs.
pub const MAX_LOG_THRESHOLD: i64 = 5_000;
/// `sinceSeconds` par défaut : suivre la fin des logs.
pub const DEFAULT_SINCE_SECONDS: i64 = -1;
/// Taille du tampon de logs par défaut.
pub const DEFAULT_LOG_BUFFER_SIZE: i64 = 50;

/// Image du pod shell par défaut.
pub const DEFAULT_SHELL_IMAGE: &str = "busybox:1.37.0";

/// Vendeurs GPU connus par défaut (`defaultGPUVendors`).
#[must_use]
pub fn default_gpu_vendors() -> BTreeMap<String, String> {
    [
        ("nvidia", "nvidia.com/gpu"),
        ("nvidia-shared", "nvidia.com/gpu.shared"),
        ("amd", "amd.com/gpu"),
        ("intel", "gpu.intel.com/i915"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

/// Options d'affichage (`config.UI`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ui {
    /// Souris active.
    pub enable_mouse: bool,
    /// Sans en-tête.
    pub headless: bool,
    /// Sans logo.
    pub logoless: bool,
    /// Sans fil d'Ariane.
    pub crumbsless: bool,
    /// Sans écran d'accueil.
    pub splashless: bool,
    /// Rechargement de la config à chaud.
    pub reactive: bool,
    /// Sans icônes.
    pub no_icons: bool,
    /// Couleurs inversées.
    pub invert: bool,
    /// Skin.
    pub skin: String,
    /// Logo ASCII.
    pub logo: String,
    /// Plein écran par défaut.
    pub defaults_to_full_screen: bool,
    /// GVR complet dans les titres.
    pub use_full_gvr_title: bool,
    // Valeurs des drapeaux de la ligne de commande. Elles font partie du struct comme en Go :
    // `Merge` copie tout `UI`, drapeaux compris.
    manual_headless: Option<bool>,
    manual_logoless: Option<bool>,
    manual_crumbsless: Option<bool>,
    manual_splashless: Option<bool>,
    manual_invert: Option<bool>,
}
go_yaml_struct!(Ui {
    enable_mouse => "enableMouse",
    headless => "headless",
    logoless => "logoless",
    crumbsless => "crumbsless",
    splashless => "splashless",
    reactive => "reactive",
    no_icons => "noIcons",
    invert => "invert",
    skin => "skin" [omitempty],
    logo => "logo" [omitempty],
    defaults_to_full_screen => "defaultsToFullScreen",
    use_full_gvr_title => "useFullGVRTitle",
});

/// Options des logs (`config.Logger`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Logger {
    /// Lignes affichées.
    pub tail_count: i64,
    /// Taille du tampon.
    pub buffer_size: i64,
    /// Secondes d'historique (`-1` : suivre la fin).
    pub since_seconds: i64,
    /// Retour à la ligne.
    pub text_wrap: bool,
    /// Défilement automatique désactivé.
    pub disable_autoscroll: bool,
    /// Colonnes figées.
    pub column_lock: bool,
    /// Horodatage affiché.
    pub show_time: bool,
    /// Taille du tampon de lignes.
    pub log_buffer_size: i64,
}
go_yaml_struct!(Logger {
    tail_count => "tail",
    buffer_size => "buffer",
    since_seconds => "sinceSeconds",
    text_wrap => "textWrap",
    disable_autoscroll => "disableAutoscroll",
    column_lock => "columnLock",
    show_time => "showTime",
    log_buffer_size => "logBufferSize",
});

impl Logger {
    /// `NewLogger`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tail_count: DEFAULT_LOGGER_TAIL_COUNT,
            buffer_size: MAX_LOG_THRESHOLD,
            since_seconds: DEFAULT_SINCE_SECONDS,
            text_wrap: false,
            disable_autoscroll: false,
            column_lock: false,
            show_time: false,
            log_buffer_size: DEFAULT_LOG_BUFFER_SIZE,
        }
    }

    /// `Validate`.
    pub fn validate(&mut self) {
        if self.tail_count <= 0 {
            self.tail_count = DEFAULT_LOGGER_TAIL_COUNT;
        }
        if self.tail_count > MAX_LOG_THRESHOLD {
            self.tail_count = MAX_LOG_THRESHOLD;
        }
        if self.buffer_size <= 0 || self.buffer_size > MAX_LOG_THRESHOLD {
            self.buffer_size = MAX_LOG_THRESHOLD;
        }
        if self.since_seconds == 0 {
            self.since_seconds = DEFAULT_SINCE_SECONDS;
        }
        if self.log_buffer_size <= 0 {
            self.log_buffer_size = DEFAULT_LOG_BUFFER_SIZE;
        }
    }
}

/// Niveau de sévérité d'une jauge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SeverityLevel {
    /// Sous le seuil d'alerte.
    Low,
    /// Alerte.
    Medium,
    /// Critique.
    High,
}

/// Seuils d'une jauge, en pourcentage (`config.Severity`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Severity {
    /// Seuil critique.
    pub critical: i64,
    /// Seuil d'alerte.
    pub warn: i64,
}
go_yaml_struct!(Severity { critical => "critical", warn => "warn" });

impl Severity {
    /// `NewSeverity`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            critical: 90,
            warn: 70,
        }
    }

    /// `Validate` : une valeur hors de `]0, 100]` reprend sa valeur par défaut.
    pub const fn validate(&mut self) {
        let norm = Self::new();
        if !valid_range(self.warn) {
            self.warn = norm.warn;
        }
        if !valid_range(self.critical) {
            self.critical = norm.critical;
        }
    }
}

const fn valid_range(v: i64) -> bool {
    v > 0 && v <= 100
}

/// Seuils par jauge (`config.Threshold`, une map Go de pointeurs).
pub type Threshold = BTreeMap<String, Option<Severity>>;

/// `NewThreshold`.
#[must_use]
pub fn new_threshold() -> Threshold {
    [(CPU, Severity::new()), (MEM, Severity::new())]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), Some(v)))
        .collect()
}

/// `Threshold.Validate` : ajoute les jauges manquantes et corrige les autres.
///
/// En Go, une entrée `null` fait paniquer `Validate` ; ici elle reprend les valeurs par défaut.
pub fn validate_threshold(t: &mut Threshold) {
    for k in [CPU, MEM] {
        match t.get_mut(k) {
            Some(Some(s)) => s.validate(),
            _ => {
                t.insert(k.to_owned(), Some(Severity::new()));
            }
        }
    }
}

/// `Threshold.LevelFor`.
#[must_use]
pub fn level_for(t: &Threshold, k: &str, v: i64) -> SeverityLevel {
    let Some(Some(s)) = t.get(k) else {
        return SeverityLevel::Low;
    };
    if !(0..=100).contains(&v) {
        return SeverityLevel::Low;
    }
    if v >= s.critical {
        SeverityLevel::High
    } else if v >= s.warn {
        SeverityLevel::Medium
    } else {
        SeverityLevel::Low
    }
}

/// `Threshold.SeverityColor`.
#[must_use]
pub fn severity_color(t: &Threshold, k: &str, v: i64) -> &'static str {
    match level_for(t, k, v) {
        SeverityLevel::High => "red",
        SeverityLevel::Medium => "orangered",
        SeverityLevel::Low => "green",
    }
}

/// Secret de pull d'image (`v1.LocalObjectReference`, sans tag yaml : nom du champ en minuscules).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalObjectReference {
    /// Nom du secret.
    pub name: String,
}
go_yaml_struct!(LocalObjectReference { name => "name" });

/// Volume hostPath du pod shell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostPathVolume {
    /// Nom du volume.
    pub name: String,
    /// Point de montage.
    pub mount_path: String,
    /// Chemin sur le nœud.
    pub host_path: String,
    /// Lecture seule.
    pub read_only: bool,
}
go_yaml_struct!(HostPathVolume {
    name => "name",
    mount_path => "mountPath",
    host_path => "hostPath",
    read_only => "readOnly" [omitempty],
});

/// Pod utilisé pour le shell sur un nœud (`config.ShellPod`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellPod {
    /// Image.
    pub image: String,
    /// Commande.
    pub command: Vec<String>,
    /// Arguments.
    pub args: Vec<String>,
    /// Namespace.
    pub namespace: String,
    /// Limites de ressources.
    pub limits: BTreeMap<String, String>,
    /// Labels.
    pub labels: BTreeMap<String, String>,
    /// Secrets de pull.
    pub image_pull_secrets: Vec<LocalObjectReference>,
    /// Politique de pull.
    pub image_pull_policy: String,
    /// TTY.
    pub tty: bool,
    /// Volumes hostPath.
    pub host_path_volume: Vec<HostPathVolume>,
}
go_yaml_struct!(ShellPod {
    image => "image",
    command => "command" [omitempty],
    args => "args" [omitempty],
    namespace => "namespace",
    limits => "limits" [omitempty],
    labels => "labels" [omitempty],
    image_pull_secrets => "imagePullSecrets" [omitempty],
    image_pull_policy => "imagePullPolicy" [omitempty],
    tty => "tty" [omitempty],
    host_path_volume => "hostPathVolume" [omitempty],
});

fn default_limits() -> BTreeMap<String, String> {
    [("cpu", "100m"), ("memory", "100Mi")]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

impl ShellPod {
    /// `NewShellPod`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            image: DEFAULT_SHELL_IMAGE.to_owned(),
            namespace: "default".to_owned(),
            limits: default_limits(),
            ..Self::default()
        }
    }

    /// `Validate`.
    pub fn validate(&mut self) {
        if self.image.is_empty() {
            DEFAULT_SHELL_IMAGE.clone_into(&mut self.image);
        }
        if self.limits.is_empty() {
            self.limits = default_limits();
        }
    }
}

/// Exclusions du scan d'images (`config.ScanExcludes`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanExcludes {
    /// Namespaces exclus.
    pub namespaces: Vec<String>,
    /// Labels exclus : clé → valeurs.
    pub labels: BTreeMap<String, Vec<String>>,
}
go_yaml_struct!(ScanExcludes { namespaces => "namespaces", labels => "labels" });

/// Scan d'images (`config.ImageScans`, hors MVP : ADR-007).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageScans {
    /// Scan actif.
    pub enable: bool,
    /// Exclusions.
    pub exclusions: ScanExcludes,
}
go_yaml_struct!(ImageScans { enable => "enable", exclusions => "exclusions" });

impl ImageScans {
    /// `ShouldExclude`.
    #[must_use]
    pub fn should_exclude(&self, ns: &str, labels: &BTreeMap<String, String>) -> bool {
        if !self.enable {
            return false;
        }
        let ex = &self.exclusions;
        ex.namespaces.iter().any(|n| n == ns)
            || labels
                .iter()
                .any(|(k, v)| ex.labels.get(k).is_some_and(|vv| vv.contains(v)))
    }
}

/// Drapeaux de la ligne de commande qui surchargent la config (`config.Flags`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flags {
    /// `--refresh`.
    pub refresh_rate: Option<f32>,
    /// `--logLevel`.
    pub log_level: Option<String>,
    /// `--logFile`.
    pub log_file: Option<String>,
    /// `--headless`.
    pub headless: Option<bool>,
    /// `--logoless`.
    pub logoless: Option<bool>,
    /// `--command`.
    pub command: Option<String>,
    /// `--all-namespaces`.
    pub all_namespaces: Option<bool>,
    /// `--readonly`.
    pub read_only: Option<bool>,
    /// `--write`.
    pub write: Option<bool>,
    /// `--crumbsless`.
    pub crumbsless: Option<bool>,
    /// `--splashless`.
    pub splashless: Option<bool>,
    /// `--invert`.
    pub invert: Option<bool>,
    /// `--screen-dump-dir`.
    pub screen_dump_dir: Option<String>,
}

impl Flags {
    /// `NewFlags` : valeurs par défaut des drapeaux.
    #[must_use]
    pub fn new(log_file: &str, dumps_dir: &str) -> Self {
        Self {
            refresh_rate: Some(DEFAULT_REFRESH_RATE),
            log_level: Some(DEFAULT_LOG_LEVEL.to_owned()),
            log_file: Some(log_file.to_owned()),
            headless: Some(false),
            logoless: Some(false),
            command: Some(String::new()),
            all_namespaces: Some(false),
            read_only: Some(false),
            write: Some(false),
            crumbsless: Some(false),
            splashless: Some(false),
            invert: Some(false),
            screen_dump_dir: Some(dumps_dir.to_owned()),
        }
    }
}

/// `IsBoolSet`.
#[must_use]
pub fn is_bool_set(b: Option<bool>) -> bool {
    b == Some(true)
}

fn is_string_set(s: Option<&String>) -> bool {
    s.is_some_and(|s| !s.is_empty())
}

/// Surcharges venant des drapeaux (champs privés `manual*` de `K9s`).
#[derive(Debug, Clone, Default, PartialEq)]
struct Manual {
    refresh_rate: f32,
    read_only: Option<bool>,
    command: Option<String>,
    screen_dump_dir: Option<String>,
}

/// Contexte actif (champs privés de `K9s`).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Active {
    pub(crate) context_name: String,
    pub(crate) config: Option<ContextConfig>,
    pub(crate) context_switch: bool,
    refresh_rate_warned: bool,
}

/// Options globales de k9s (`config.K9s`). Les dépendances (kubeconfig, connexion, dossiers)
/// vivent dans [`crate::config::Runtime`] et sont passées aux méthodes qui en ont besoin.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct K9s {
    /// Rafraîchissement auto des vues live.
    pub live_view_auto_refresh: bool,
    /// Vendeurs GPU déclarés dans le fichier.
    pub gpu_vendors: BTreeMap<String, String>,
    /// Dossier des dumps.
    pub screen_dump_dir: String,
    /// Rafraîchissement en secondes.
    pub refresh_rate: f32,
    /// Délai des appels à l'API server (durée Go).
    pub api_server_timeout: String,
    /// Tentatives de connexion.
    pub max_conn_retry: i32,
    /// Lecture seule.
    pub read_only: bool,
    /// Ctrl-C ne quitte pas.
    pub no_exit_on_ctrl_c: bool,
    /// Adresse des port-forwards.
    pub port_forward_address: String,
    /// Affichage.
    pub ui: Ui,
    /// Pas de vérification de version.
    pub skip_latest_rev_check: bool,
    /// Pas de comptage des pods.
    pub disable_pod_counting: bool,
    /// Pod shell.
    pub shell_pod: Option<ShellPod>,
    /// Scan d'images.
    pub image_scans: ImageScans,
    /// Logs.
    pub logger: Logger,
    /// Seuils ; `None` est la map nil de Go.
    pub thresholds: Option<Threshold>,
    /// Vue par défaut.
    pub default_view: String,
    /// Vendeurs GPU connus : remplace la variable globale `KnownGPUVendors` (ADR-012).
    pub known_gpu_vendors: BTreeMap<String, String>,
    manual: Manual,
    pub(crate) active: Active,
}
go_yaml_struct!(K9s {
    live_view_auto_refresh => "liveViewAutoRefresh",
    gpu_vendors => "gpuVendors",
    screen_dump_dir => "screenDumpDir" [omitempty],
    refresh_rate => "refreshRate",
    api_server_timeout => "apiServerTimeout",
    max_conn_retry => "maxConnRetry",
    read_only => "readOnly",
    no_exit_on_ctrl_c => "noExitOnCtrlC",
    port_forward_address => "portForwardAddress",
    ui => "ui",
    skip_latest_rev_check => "skipLatestRevCheck",
    disable_pod_counting => "disablePodCounting",
    shell_pod => "shellPod",
    image_scans => "imageScans",
    logger => "logger",
    thresholds => "thresholds",
    default_view => "defaultView",
});

impl K9s {
    /// `NewK9s` : valeurs par défaut. `pf_address` est le résultat de `defaultPFAddress`.
    #[must_use]
    pub fn new(dumps_dir: &str, pf_address: &str) -> Self {
        Self {
            refresh_rate: DEFAULT_REFRESH_RATE,
            max_conn_retry: DEFAULT_MAX_CONN_RETRY,
            api_server_timeout: duration::format(duration::DEFAULT_CALL_TIMEOUT),
            screen_dump_dir: dumps_dir.to_owned(),
            logger: Logger::new(),
            thresholds: Some(new_threshold()),
            port_forward_address: pf_address.to_owned(),
            shell_pod: Some(ShellPod::new()),
            known_gpu_vendors: default_gpu_vendors(),
            ..Self::default()
        }
    }

    /// `Merge` : copie les champs du fichier ; les seuils seulement s'ils sont présents.
    /// Les vendeurs GPU du fichier s'ajoutent aux vendeurs connus.
    pub fn merge(&mut self, k1: &Self) {
        for (k, v) in &k1.gpu_vendors {
            self.known_gpu_vendors.insert(k.clone(), v.clone());
        }
        self.live_view_auto_refresh = k1.live_view_auto_refresh;
        self.default_view.clone_from(&k1.default_view);
        self.screen_dump_dir.clone_from(&k1.screen_dump_dir);
        self.refresh_rate = k1.refresh_rate;
        self.api_server_timeout.clone_from(&k1.api_server_timeout);
        self.max_conn_retry = k1.max_conn_retry;
        self.read_only = k1.read_only;
        self.no_exit_on_ctrl_c = k1.no_exit_on_ctrl_c;
        self.port_forward_address
            .clone_from(&k1.port_forward_address);
        self.ui.clone_from(&k1.ui);
        self.skip_latest_rev_check = k1.skip_latest_rev_check;
        self.disable_pod_counting = k1.disable_pod_counting;
        self.shell_pod.clone_from(&k1.shell_pod);
        self.logger.clone_from(&k1.logger);
        self.image_scans.clone_from(&k1.image_scans);
        if k1.thresholds.is_some() {
            self.thresholds.clone_from(&k1.thresholds);
        }
    }

    /// `ToggleContextSwitch`.
    pub const fn toggle_context_switch(&mut self, b: bool) {
        self.active.context_switch = b;
    }

    /// Vrai pendant un changement de contexte.
    #[must_use]
    pub const fn context_switch(&self) -> bool {
        self.active.context_switch
    }

    /// `AppScreenDumpDir` : le drapeau `--screen-dump-dir` l'emporte et remplace la valeur.
    pub fn app_screen_dump_dir(&mut self, default_dumps_dir: &str) -> String {
        let mut d = self.screen_dump_dir.clone();
        if let Some(m) = self
            .manual
            .screen_dump_dir
            .as_ref()
            .filter(|m| !m.is_empty())
        {
            d.clone_from(m);
            self.screen_dump_dir.clone_from(m);
        }
        if d.is_empty() {
            default_dumps_dir.clone_into(&mut d);
        }
        d
    }

    /// `ContextScreenDumpDir`.
    pub fn context_screen_dump_dir(&mut self, default_dumps_dir: &str) -> String {
        let dir = self.app_screen_dump_dir(default_dumps_dir);
        crate::gopath::join(&[&dir, &self.context_path()])
    }

    fn context_path(&self) -> String {
        let Some(cfg) = &self.active.config else {
            return "na".into();
        };
        let cluster = cfg.context.as_ref().map_or("", |c| c.cluster_name.as_str());
        crate::paths::sanitize_context_subpath(cluster, &self.active.context_name)
    }

    /// `Reset` : oublie le contexte actif.
    pub fn reset(&mut self) {
        self.active.config = None;
        self.active.context_name.clear();
    }

    /// `ActiveContextName`.
    #[must_use]
    pub fn active_context_name(&self) -> &str {
        &self.active.context_name
    }

    /// Config du contexte actif, si chargée.
    #[must_use]
    pub const fn active_config(&self) -> Option<&ContextConfig> {
        self.active.config.as_ref()
    }

    /// Contexte actif déjà chargé.
    pub fn loaded_context_mut(&mut self) -> Option<&mut Context> {
        self.active.config.as_mut().and_then(|c| c.context.as_mut())
    }

    /// `Override` : applique les drapeaux de la ligne de commande.
    pub fn override_with(&mut self, flags: &Flags) {
        if let Some(r) = flags.refresh_rate {
            #[allow(clippy::float_cmp)]
            if r != DEFAULT_REFRESH_RATE {
                self.manual.refresh_rate = r;
            }
        }
        self.ui.manual_headless = flags.headless;
        self.ui.manual_logoless = flags.logoless;
        self.ui.manual_crumbsless = flags.crumbsless;
        self.ui.manual_splashless = flags.splashless;
        self.ui.manual_invert = flags.invert;
        if flags.read_only == Some(true) {
            self.manual.read_only = Some(true);
        }
        if flags.write == Some(true) {
            self.manual.read_only = Some(false);
        }
        self.manual.command.clone_from(&flags.command);
        self.manual
            .screen_dump_dir
            .clone_from(&flags.screen_dump_dir);
    }

    /// `IsHeadless`.
    #[must_use]
    pub fn is_headless(&self) -> bool {
        is_bool_set(self.ui.manual_headless) || self.ui.headless
    }

    /// `IsLogoless`.
    #[must_use]
    pub fn is_logoless(&self) -> bool {
        is_bool_set(self.ui.manual_logoless) || self.ui.logoless
    }

    /// `IsCrumbsless`.
    #[must_use]
    pub fn is_crumbsless(&self) -> bool {
        is_bool_set(self.ui.manual_crumbsless) || self.ui.crumbsless
    }

    /// `IsSplashless`.
    #[must_use]
    pub fn is_splashless(&self) -> bool {
        is_bool_set(self.ui.manual_splashless) || self.ui.splashless
    }

    /// `IsInvert`.
    #[must_use]
    pub fn is_invert(&self) -> bool {
        is_bool_set(self.ui.manual_invert) || self.ui.invert
    }

    /// `Logo` : le logo du contexte l'emporte sur celui de `ui`.
    #[must_use]
    pub fn logo(&self) -> &str {
        if let Some(cfg) = &self.active.config {
            let art = cfg.logo();
            if !art.trim().is_empty() {
                return art;
            }
        }
        if self.ui.logo.trim().is_empty() {
            return "";
        }
        &self.ui.logo
    }

    /// `GetRefreshRate` : jamais sous [`DEFAULT_REFRESH_RATE`].
    pub fn refresh_rate(&mut self) -> f32 {
        let mut rate = self.refresh_rate;
        if self.manual.refresh_rate != 0.0 {
            rate = self.manual.refresh_rate;
        }
        if rate < DEFAULT_REFRESH_RATE {
            if !self.active.refresh_rate_warned {
                tracing::warn!(
                    requested = f64::from(rate),
                    minimum = f64::from(DEFAULT_REFRESH_RATE),
                    "Refresh rate is below minimum, capping to minimum value"
                );
                self.active.refresh_rate_warned = true;
            }
            return DEFAULT_REFRESH_RATE;
        }
        rate
    }

    /// `RefreshDuration`.
    pub fn refresh_duration(&mut self) -> std::time::Duration {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let ns = (self.refresh_rate() * 1e9_f32) as u64;
        std::time::Duration::from_nanos(ns)
    }

    /// `IsReadOnly` : drapeau, puis contexte, puis config globale.
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        let mut ro = self.read_only;
        if let Some(r) = self
            .active
            .config
            .as_ref()
            .and_then(|c| c.context.as_ref())
            .and_then(|c| c.read_only)
        {
            ro = r;
        }
        self.manual.read_only.unwrap_or(ro)
    }

    /// Commande imposée par `--command`, consommée par `ActiveView`.
    pub(crate) fn take_manual_command(&mut self) -> Option<String> {
        match &mut self.manual.command {
            Some(c) if !c.is_empty() => Some(std::mem::take(c)),
            _ => None,
        }
    }

    /// Vrai si `--command` est renseigné.
    pub(crate) fn has_manual_command(&self) -> bool {
        is_string_set(self.manual.command.as_ref())
    }

    /// Partie de `Validate` qui ne dépend que de la config (sans activation de contexte).
    pub(crate) fn validate_fields(&mut self, pf_env: &str) {
        if self.refresh_rate <= 0.0 {
            self.refresh_rate = DEFAULT_REFRESH_RATE;
        }
        if self.max_conn_retry <= 0 {
            self.max_conn_retry = DEFAULT_MAX_CONN_RETRY;
        }
        if !pf_env.is_empty() {
            pf_env.clone_into(&mut self.port_forward_address);
        }
        if self.port_forward_address.is_empty() {
            DEFAULT_PF_ADDRESS.clone_into(&mut self.port_forward_address);
        }
    }

    /// Fin de `Validate` : pod shell, logs, seuils.
    pub(crate) fn validate_tail(&mut self) {
        if let Some(sp) = &mut self.shell_pod {
            sp.validate();
        }
        self.logger.validate();
        validate_threshold(self.thresholds.get_or_insert_with(Threshold::new));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logger_validate() {
        let mut l = Logger::default();
        l.validate();
        assert_eq!(l, Logger::new());
        let mut l = Logger {
            tail_count: 10_000,
            buffer_size: 10_000,
            ..Logger::new()
        };
        l.validate();
        assert_eq!(
            (l.tail_count, l.buffer_size),
            (MAX_LOG_THRESHOLD, MAX_LOG_THRESHOLD)
        );
    }

    #[test]
    fn threshold_levels() {
        let mut t = Threshold::new();
        validate_threshold(&mut t);
        assert_eq!(t, new_threshold());
        assert_eq!(level_for(&t, CPU, 95), SeverityLevel::High);
        assert_eq!(level_for(&t, CPU, 75), SeverityLevel::Medium);
        assert_eq!(level_for(&t, CPU, 101), SeverityLevel::Low);
        assert_eq!(severity_color(&t, MEM, 90), "red");
        let mut t: Threshold = [(
            CPU.to_owned(),
            Some(Severity {
                critical: 0,
                warn: 101,
            }),
        )]
        .into();
        validate_threshold(&mut t);
        assert_eq!(t, new_threshold());
    }

    #[test]
    fn refresh_rate_capped() {
        let mut k = K9s::new("/d", DEFAULT_PF_ADDRESS);
        k.refresh_rate = 0.5;
        assert!((k.refresh_rate() - 2.0).abs() < f32::EPSILON);
        k.refresh_rate = 3.0;
        assert!((k.refresh_rate() - 3.0).abs() < f32::EPSILON);
        k.override_with(&Flags {
            refresh_rate: Some(10.0),
            ..Flags::default()
        });
        assert!((k.refresh_rate() - 10.0).abs() < f32::EPSILON);
        assert_eq!(k.refresh_duration(), std::time::Duration::from_secs(10));
    }

    #[test]
    fn scans_exclude() {
        let mut s = ImageScans {
            enable: true,
            ..ImageScans::default()
        };
        s.exclusions.namespaces = vec!["ns1".into()];
        s.exclusions
            .labels
            .insert("app".into(), vec!["a".into(), "b".into()]);
        let ll: BTreeMap<String, String> = [("app".to_owned(), "b".to_owned())].into();
        assert!(s.should_exclude("ns2", &ll));
        assert!(s.should_exclude("ns1", &BTreeMap::new()));
        assert!(!s.should_exclude("ns2", &BTreeMap::new()));
        s.enable = false;
        assert!(!s.should_exclude("ns1", &ll));
    }
}
