//! État de l'application et `update` (architecture Elm, ADR-009).
//!
//! Port de `internal/ui/app.go` et de la partie cadre de `internal/view/app.go` : touches de
//! l'application, barre `:`/`/`, flash, état du logo, en-tête du cluster. Un seul thread possède
//! l'[`AppState`] ; tout arrive par [`Msg`] et [`update`] renvoie les [`Cmd`] que la boucle
//! exécute (quitter, rendre la main, interpréter une commande).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crossterm::event::Event;
use k9s_cmd::{Interpreter, should_add_suggest, suggest_sub_command};
use k9s_config::k9s::{CPU, K9s, MEM, SeverityLevel, Threshold, level_for, new_threshold};

use crate::action::{KeyAction, KeyActions};
use crate::buffer::{self, BufferKind, CmdBuff, PromptEvent};
use crate::cluster::ClusterMeta;
use crate::flash::{FlashLevel, FlashState, Timed};
use crate::history::History;
use crate::key::Key;
use crate::stack::Stack;
use crate::terminal::ChildCommand;
use crate::theme::Theme;
use crate::view::{Dialog, Effect, KeyOutcome, View};

/// Hauteur de l'art du logo (`LogoArtHeight`).
pub const LOGO_ART_HEIGHT: usize = 6;
/// Largeur du logo (`LogoWidth`).
pub const LOGO_WIDTH: u16 = 26;
/// Durée d'un message de l'indicateur d'état (en-tête masqué).
pub const INDICATOR_DELAY: Duration = Duration::from_secs(5);

/// Le petit logo (`LogoSmall`), avec « RS » dans le blanc de la dernière ligne (ADR-040).
pub const LOGO_SMALL: [&str; LOGO_ART_HEIGHT] = [
    r" ____  __ ________       ",
    r"|    |/  /   __   \______",
    r"|       /\____    /  ___/",
    r"|    \   \  /    /\___  \",
    r"|____|\__ \/____//____  /",
    r"         \/    RS     \/ ",
];

/// Largeur d'une tabulation dans le logo (`tview.TabSize`).
const TAB_SIZE: usize = 4;

/// Drapeaux d'affichage, tirés de la config k9s et des flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiFlags {
    /// En-tête (infos cluster, menu, logo) ; sinon une ligne d'état (`headless`).
    pub show_header: bool,
    /// Logo dans l'en-tête (`logoless`).
    pub show_logo: bool,
    /// Fil d'Ariane (`crumbsless`).
    pub show_crumbs: bool,
    /// Pas d'emoji (`noIcons`).
    pub no_icons: bool,
    /// Lecture seule : `[R]` au lieu de `[RW]` après le contexte.
    pub read_only: bool,
    /// Ctrl-C ne quitte pas (`noExitOnCtrlC`).
    pub no_exit_on_ctrl_c: bool,
}

impl Default for UiFlags {
    fn default() -> Self {
        Self {
            show_header: true,
            show_logo: true,
            show_crumbs: true,
            no_icons: false,
            read_only: false,
            no_exit_on_ctrl_c: false,
        }
    }
}

impl UiFlags {
    /// Depuis la config k9s (flags CLI déjà appliqués par `override_with`).
    #[must_use]
    pub fn from_k9s(k: &K9s) -> Self {
        Self {
            show_header: !k.is_headless(),
            show_logo: !k.is_logoless(),
            show_crumbs: !k.is_crumbsless(),
            no_icons: k.ui.no_icons,
            read_only: k.is_read_only(),
            no_exit_on_ctrl_c: k.no_exit_on_ctrl_c,
        }
    }
}

/// Ce que la barre `:` sait compléter (`App.suggestCommand`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Completion {
    /// Alias et noms de ressources.
    pub aliases: Vec<String>,
    /// Namespaces valides.
    pub namespaces: BTreeSet<String>,
    /// Contextes du kubeconfig.
    pub contexts: Vec<String>,
}

impl Completion {
    /// Suggestions pour la barre `:` : l'historique si vide, sinon les fins d'alias puis de
    /// namespace ou de contexte, triées.
    #[must_use]
    pub fn command(&self, s: &str, history: &History) -> Vec<String> {
        if s.is_empty() {
            return history.list().to_vec();
        }
        let ls = s.to_lowercase();
        let mut out: Vec<String> = self
            .aliases
            .iter()
            .filter_map(|a| should_add_suggest(&ls, a))
            .map(str::to_owned)
            .collect();
        out.extend(suggest_sub_command(s, &self.namespaces, &self.contexts));
        out.sort();
        out
    }
}

/// Suggestions pour la barre `/` (`Browser.suggestFilter`) : l'historique des filtres si vide,
/// sinon la fin des filtres passés qui commencent par `s`.
#[must_use]
pub fn filter_suggestions(s: &str, history: &History) -> Vec<String> {
    if s.is_empty() {
        return history.list().to_vec();
    }
    history
        .list()
        .iter()
        .filter(|h| h.as_str() != s)
        .filter_map(|h| h.strip_prefix(s))
        .map(str::to_owned)
        .collect()
}

/// Message pour [`update`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    /// Touche.
    Key(Key),
    /// Le terminal a changé de taille.
    Resize(u16, u16),
    /// Le temps passe (effacement des flashs).
    Tick(Instant),
    /// Nouvelles infos du cluster.
    ClusterInfo(ClusterMeta),
    /// Flash venu d'une tâche.
    Flash(FlashLevel, String),
    /// État du logo (`App.Status`).
    Status(FlashLevel, String),
    /// `App.ClearStatus(true)` : logo et flash remis à zéro.
    ClearStatus,
}

impl Msg {
    /// Traduit un événement du terminal ; `None` s'il ne concerne pas l'application.
    #[must_use]
    pub fn from_event(ev: Event) -> Option<Self> {
        match ev {
            Event::Key(k) => Key::from_event(k).map(Self::Key),
            Event::Resize(w, h) => Some(Self::Resize(w, h)),
            _ => None,
        }
    }

    /// Message issu du clavier ou du terminal : jeté s'il est en attente quand on rend la main.
    #[must_use]
    pub const fn is_input(&self) -> bool {
        matches!(self, Self::Key(_) | Self::Resize(..))
    }
}

/// Effet de bord demandé à la boucle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Quitter (`:q`, Ctrl-C…).
    Quit,
    /// Ligne `:` validée, à interpréter (`gotoResource`) ; jamais une commande de sortie.
    Command(String),
    /// Commande rejouée sans entrer dans l'historique (`gotoResource(c, "", true, false)`) :
    /// `[`, `]`, `-`, et Ctrl-A (`aliases`).
    Replay(String),
    /// Rendre le terminal à un processus enfant (ADR-015).
    Handover(ChildCommand),
    /// Ctrl-P : sauver la config du contexte (`saveCmd`).
    Persist,
    /// Commande empilée sur la vue courante, sans vider la pile
    /// (`gotoResource(c, "", false, true)`) : Entrée sur un namespace.
    Push(String),
    /// Entrée sur un contexte (`useCtx`) : changement de contexte, puis historique vidé.
    UseContext(String),
    /// Le namespace devient l'actif sans changer de vue (`switchNS`) : `u` sur un namespace,
    /// touches `0`-`9` des favoris.
    UseNamespace(String),
    /// `l` / `p` sur un pod ou un deployment (`LogsExtender.showLogs`) : la vue des logs,
    /// construite par l'appelant avec la config du logger.
    Logs(Box<crate::views::LogRequest>),
    /// `y` / `d` / Entrée (`viewCmd`, `describeCmd`) : la vue YAML ou describe, construite par
    /// l'appelant avec sa source et la config du moment.
    Details(Box<crate::views::DetailRequest>),
    /// OK du dialogue de suppression, ou Ctrl-K sur un pod : à exécuter sur le cluster.
    Delete(Box<crate::views::DeleteRequest>),
    /// `e` (`editCmd`, `browser.go:544`) : `kubectl edit` de l'objet `path` de la ressource,
    /// lancé par l'appelant au premier plan.
    Edit(k9s_kube::Gvr, String),
    /// `c`, `n` (`cpCmd`, `cpNsCmd`) : le texte à mettre dans le presse-papier, et le flash
    /// en cas de succès (`clipboardWrite`).
    Copy(String, String),
    /// Entrée sur une ressource qui a un saut personnalisé (`customJump`) : la vue cible,
    /// empilée par l'appelant sans vider la pile.
    Jump(Box<crate::views::Jump>),
    /// Shift-J (`jumpOwner`) : l'appelant cherche le GVR du propriétaire et l'ouvre seul
    /// (`gotoResource(gvr, fqn, false, true)`).
    JumpOwner(Box<crate::views::OwnerJump>),
    /// `l` avec une visionneuse de logs externe configurée (ADR-039) : l'appelant complète
    /// l'environnement de l'enfant, lance la commande et empile le panneau terminal.
    ExternalLogs(Box<crate::views::TermCommand>),
}

/// Actions clavier de l'application (`ui.App.bindKeys`, `view.App.bindKeys`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppAction {
    /// `:` ouvre la barre de commande.
    Cmd,
    /// Entrée valide la commande.
    Goto,
    /// Ctrl-C.
    Quit,
    /// Ctrl-E.
    ToggleHeader,
    /// Ctrl-G.
    ToggleCrumbs,
    /// Ctrl-P.
    Persist,
    /// Ctrl-U, Ctrl-Q : vide la barre de commande.
    ClearCmd,
    /// `?` : aide de la vue courante (`helpCmd`).
    Help,
    /// `[` : commande précédente de l'historique (`previousCommand`).
    HistoryBack,
    /// `]` : commande suivante de l'historique (`nextCommand`).
    HistoryForward,
    /// `-` : dernière commande, à la `cd -` (`lastCommand`).
    LastView,
    /// Ctrl-A : vue des alias (`aliasCmd`).
    Aliases,
}

/// Nom de la vue d'aide dans la pile (`client.HlpGVR.R()`).
pub const HELP_NAME: &str = "help";
/// Nom de la vue des alias dans la pile (`aliasTitle`).
pub const ALIASES_NAME: &str = "Aliases";

fn app_actions() -> KeyActions<AppAction> {
    use AppAction as A;
    [
        (Key::Char(':'), KeyAction::new("Cmd", A::Cmd, false)),
        (Key::Ctrl('p'), KeyAction::new("Persist", A::Persist, false)),
        (
            Key::Ctrl('u'),
            KeyAction::shared("Clear Filter", A::ClearCmd, false),
        ),
        (
            Key::Ctrl('q'),
            KeyAction::shared("Clear Filter", A::ClearCmd, false),
        ),
        (
            Key::Ctrl('e'),
            KeyAction::shared("ToggleHeader", A::ToggleHeader, false),
        ),
        (
            Key::Ctrl('g'),
            KeyAction::shared("ToggleCrumbs", A::ToggleCrumbs, false),
        ),
        (Key::Enter, KeyAction::new("Goto", A::Goto, false)),
        (Key::Ctrl('c'), KeyAction::new("Quit", A::Quit, false)),
        (Key::Char('?'), KeyAction::shared("Help", A::Help, false)),
        (
            Key::Char('['),
            KeyAction::shared("Go Back", A::HistoryBack, false),
        ),
        (
            Key::Char(']'),
            KeyAction::shared("Go Forward", A::HistoryForward, false),
        ),
        (
            Key::Char('-'),
            KeyAction::shared("Last View", A::LastView, false),
        ),
        (
            Key::Ctrl('a'),
            KeyAction::shared("Aliases", A::Aliases, false),
        ),
    ]
    .into_iter()
    .collect()
}

/// `logoLines` : l'art du logo, 6 lignes au plus, tabulations développées ; le petit logo si
/// l'art est vide.
#[must_use]
pub fn logo_lines(art: &str) -> Vec<String> {
    let art = art.replace("\r\n", "\n");
    let art = art.trim_end_matches('\n');
    if art.trim().is_empty() {
        return LOGO_SMALL.map(str::to_owned).to_vec();
    }
    art.splitn(LOGO_ART_HEIGHT + 1, '\n')
        .take(LOGO_ART_HEIGHT)
        .map(|l| l.replace('\t', &" ".repeat(TAB_SIZE)))
        .collect()
}

/// L'état de l'application.
pub struct AppState {
    /// Skin.
    pub theme: Theme,
    /// Drapeaux d'affichage (modifiés par Ctrl-E et Ctrl-G).
    pub ui: UiFlags,
    /// Pile des vues.
    pub stack: Stack,
    /// Données de complétion de la barre `:`.
    pub completion: Completion,
    /// Historique des commandes.
    pub cmd_history: History,
    /// Historique des filtres.
    pub filter_history: History,
    /// Seuils CPU/mémoire de l'alerte du logo.
    pub thresholds: Threshold,
    /// Art du logo.
    pub logo: Vec<String>,
    cmd: CmdBuff,
    filter: CmdBuff,
    flash: FlashState,
    logo_status: Option<(FlashLevel, String)>,
    indicator: Timed,
    cluster: Option<ClusterMeta>,
    prev_cluster: Option<ClusterMeta>,
    actions: KeyActions<AppAction>,
    dialog: Option<Box<dyn Dialog>>,
    posted: Vec<Cmd>,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("ui", &self.ui)
            .field("stack", &self.stack)
            .field("cmd", &self.cmd)
            .field("filter", &self.filter)
            .field("flash", &self.flash)
            .finish_non_exhaustive()
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(Theme::stock(), UiFlags::default())
    }
}

impl AppState {
    /// Application vide : pas de vue, pas d'infos cluster.
    #[must_use]
    pub fn new(theme: Theme, ui: UiFlags) -> Self {
        Self {
            theme,
            ui,
            stack: Stack::new(),
            completion: Completion::default(),
            cmd_history: History::default(),
            filter_history: History::default(),
            thresholds: new_threshold(),
            logo: logo_lines(""),
            cmd: CmdBuff::new(BufferKind::Command),
            filter: CmdBuff::new(BufferKind::Filter),
            flash: FlashState::default(),
            logo_status: None,
            indicator: Timed::new(INDICATOR_DELAY),
            cluster: None,
            prev_cluster: None,
            actions: app_actions(),
            dialog: None,
            posted: Vec::new(),
        }
    }

    /// Depuis la config k9s : drapeaux, seuils et logo.
    #[must_use]
    pub fn from_k9s(theme: Theme, k: &K9s) -> Self {
        let mut s = Self::new(theme, UiFlags::from_k9s(k));
        if let Some(t) = &k.thresholds {
            s.thresholds.clone_from(t);
        }
        s.logo = logo_lines(k.logo());
        s
    }

    /// Les actions clavier de l'application.
    #[must_use]
    pub const fn actions(&self) -> &KeyActions<AppAction> {
        &self.actions
    }

    /// Le tampon `:`.
    #[must_use]
    pub const fn cmd_buff(&self) -> &CmdBuff {
        &self.cmd
    }

    /// Le tampon `/`.
    #[must_use]
    pub const fn filter_buff(&self) -> &CmdBuff {
        &self.filter
    }

    /// Le tampon affiché dans la barre, s'il y en a un d'actif.
    #[must_use]
    pub const fn prompt(&self) -> Option<&CmdBuff> {
        if self.cmd.is_active() {
            Some(&self.cmd)
        } else if self.filter.is_active() {
            Some(&self.filter)
        } else {
            None
        }
    }

    /// `InCmdMode` : la barre est ouverte.
    #[must_use]
    pub const fn in_cmd_mode(&self) -> bool {
        self.prompt().is_some()
    }

    /// Le flash.
    #[must_use]
    pub const fn flash(&self) -> &FlashState {
        &self.flash
    }

    /// La boîte de dialogue ouverte.
    #[must_use]
    pub fn dialog(&self) -> Option<&dyn Dialog> {
        self.dialog.as_deref()
    }

    /// Ouvre une boîte de dialogue (remplace celle qui serait ouverte).
    pub fn open_dialog(&mut self, d: Box<dyn Dialog>) {
        self.dialog = Some(d);
    }

    /// Renvoie une commande à la boucle, traitée juste après celle en cours (le contrôleur qui
    /// rend la main à `kubectl edit`).
    pub fn post(&mut self, c: Cmd) {
        self.posted.push(c);
    }

    /// Les commandes renvoyées par [`Self::post`], vidées.
    pub fn take_posted(&mut self) -> Vec<Cmd> {
        std::mem::take(&mut self.posted)
    }

    /// Le flash, modifiable.
    pub const fn flash_mut(&mut self) -> &mut FlashState {
        &mut self.flash
    }

    /// État du logo.
    #[must_use]
    pub fn logo_status(&self) -> Option<(FlashLevel, &str)> {
        self.logo_status.as_ref().map(|(l, m)| (*l, m.as_str()))
    }

    /// Message temporaire de la ligne d'état (en-tête masqué).
    #[must_use]
    pub fn indicator_message(&self) -> Option<(FlashLevel, &str)> {
        self.indicator.message()
    }

    /// Infos du cluster, et les précédentes (pour les flèches de variation).
    #[must_use]
    pub const fn cluster(&self) -> Option<(&ClusterMeta, &ClusterMeta)> {
        match (&self.cluster, &self.prev_cluster) {
            (Some(c), Some(p)) => Some((c, p)),
            (Some(c), None) => Some((c, c)),
            _ => None,
        }
    }

    /// `App.Status` : l'état va au logo si l'en-tête est affiché, sinon à la ligne d'état.
    pub fn set_status(&mut self, level: FlashLevel, msg: &str) {
        if self.ui.show_header {
            self.logo_status = Some((level, msg.to_owned()));
        } else {
            self.indicator.set(level, msg);
        }
    }

    /// `App.ClearStatus` : logo remis à zéro, et le flash aussi si demandé.
    pub fn clear_status(&mut self, flash: bool) {
        self.logo_status = None;
        if flash {
            self.flash.clear();
        }
    }

    /// Empile une vue ; la barre `/` de la vue précédente est fermée.
    pub fn push_view(&mut self, v: Box<dyn View>) {
        self.filter.reset();
        self.stack.push(v);
    }

    /// `PrevCmd` : dépile, sauf la dernière vue.
    pub fn pop_view(&mut self) {
        if !self.stack.is_last() && self.stack.pop().is_some() {
            self.filter.reset();
        }
    }

    /// `ClusterInfoChanged` : garde les précédentes infos pour les variations, puis lève ou
    /// efface l'alerte CPU/mémoire (`setDefCon`).
    pub fn set_cluster(&mut self, meta: ClusterMeta) {
        let prev = self.cluster.take().unwrap_or_else(|| meta.clone());
        let metrics = meta.cpu.zip(meta.mem);
        self.prev_cluster = Some(prev);
        self.cluster = Some(meta);
        if let Some((cpu, mem)) = metrics {
            self.defcon(cpu, mem);
        }
    }

    fn defcon(&mut self, cpu: i64, mem: i64) {
        let mut set = false;
        for (gauge, v, label) in [(CPU, cpu, "CPU"), (MEM, mem, "Memory")] {
            let l = level_for(&self.thresholds, gauge, v);
            if l > SeverityLevel::Low {
                let (level, word) = match l {
                    SeverityLevel::High => (FlashLevel::Err, "Critical"),
                    _ => (FlashLevel::Warn, "Warning"),
                };
                self.set_status(level, &format!("{word} {label} level!"));
                set = true;
            }
        }
        if !set {
            // Comme en Go : chaque rafraîchissement sans alerte efface aussi le flash.
            self.clear_status(true);
        }
    }

    fn on_key(&mut self, k: Key) -> Vec<Cmd> {
        if let Some(d) = self.dialog.as_mut() {
            // La boîte modale prend tout, sauf Ctrl-C (tview quitte quand même).
            if self
                .actions
                .get(k)
                .is_some_and(|a| a.action == AppAction::Quit)
            {
                return self.app_action(AppAction::Quit).unwrap_or_default();
            }
            return match d.handle_key(k) {
                Some(fx) => {
                    self.dialog = None;
                    self.apply(fx)
                }
                None => Vec::new(),
            };
        }
        if let Some(v) = self.stack.top_mut()
            && v.captures_input()
        {
            return match v.handle_key(k) {
                KeyOutcome::Handled(effects) => self.apply(effects),
                KeyOutcome::Ignored => Vec::new(),
            };
        }
        if let Some(a) = self.actions.get(k).map(|a| a.action)
            && let Some(cmds) = self.app_action(a)
        {
            return cmds;
        }
        if let Some(kind) = self.prompt().map(CmdBuff::kind) {
            self.prompt_key(kind, k);
            return Vec::new();
        }
        let outcome = self
            .stack
            .top_mut()
            .map_or(KeyOutcome::Ignored, |v| v.handle_key(k));
        match outcome {
            KeyOutcome::Handled(effects) => self.apply(effects),
            KeyOutcome::Ignored => {
                if k == Key::Char('/') && self.stack.top().is_some_and(View::filterable) {
                    self.activate(BufferKind::Filter);
                }
                Vec::new()
            }
        }
    }

    /// Une action de l'application ; `None` laisse passer la touche (`return evt` en Go).
    fn app_action(&mut self, a: AppAction) -> Option<Vec<Cmd>> {
        match a {
            AppAction::Cmd => {
                if self.in_cmd_mode() {
                    return None;
                }
                self.activate(BufferKind::Command);
            }
            AppAction::Goto => {
                if !self.cmd.is_active() || self.cmd.is_empty() {
                    return None;
                }
                let line = self.cmd.text().to_owned();
                self.cmd.reset();
                let cmd = if Interpreter::new(&line).is_bail_cmd() {
                    Cmd::Quit
                } else {
                    Cmd::Command(line)
                };
                return Some(vec![cmd]);
            }
            AppAction::Quit => {
                // En barre de commande sans `noExitOnCtrlC`, tview quitte aussi.
                return Some(if self.ui.no_exit_on_ctrl_c {
                    Vec::new()
                } else {
                    vec![Cmd::Quit]
                });
            }
            AppAction::ToggleHeader | AppAction::ToggleCrumbs => {
                if self.in_cmd_mode() {
                    return None;
                }
                if a == AppAction::ToggleHeader {
                    self.ui.show_header = !self.ui.show_header;
                } else {
                    self.ui.show_crumbs = !self.ui.show_crumbs;
                }
            }
            AppAction::Persist => return Some(vec![Cmd::Persist]),
            AppAction::ClearCmd => {
                if !self.cmd.is_active() {
                    return None;
                }
                self.cmd.clear_text();
            }
            AppAction::Help => {
                if self.in_cmd_mode() {
                    return None;
                }
                if self.stack.top().is_some_and(|v| v.name() == HELP_NAME) {
                    self.pop_view();
                } else {
                    let hints = self.stack.top().map(View::hints).unwrap_or_default();
                    self.push_view(Box::new(crate::views::Help::new(hints)));
                }
            }
            AppAction::HistoryBack | AppAction::HistoryForward | AppAction::LastView => {
                if self.in_cmd_mode() {
                    return None;
                }
                let (line, warn) = match a {
                    AppAction::HistoryBack => (
                        self.cmd_history.back().map(str::to_owned),
                        "Can't go back any further",
                    ),
                    AppAction::HistoryForward => (
                        self.cmd_history.forward().map(str::to_owned),
                        "Can't go forward any further",
                    ),
                    _ => (
                        self.cmd_history.top().map(str::to_owned),
                        "No previous view to switch to",
                    ),
                };
                return Some(match line {
                    Some(l) => vec![Cmd::Replay(l)],
                    None => {
                        self.flash.warn(warn);
                        Vec::new()
                    }
                });
            }
            AppAction::Aliases => {
                if self.stack.top().is_some_and(|v| v.name() == ALIASES_NAME) {
                    self.pop_view();
                } else {
                    return Some(vec![Cmd::Replay("aliases".to_owned())]);
                }
            }
        }
        Some(Vec::new())
    }

    const fn buff_mut(&mut self, kind: BufferKind) -> &mut CmdBuff {
        match kind {
            BufferKind::Command => &mut self.cmd,
            BufferKind::Filter => &mut self.filter,
        }
    }

    /// `ResetPrompt` : vide le tampon, l'active et calcule les suggestions.
    fn activate(&mut self, kind: BufferKind) {
        let b = self.buff_mut(kind);
        b.clear_text();
        b.set_active(true);
        self.notify(kind);
    }

    /// `FishBuff.Notify` : recalcule les suggestions du tampon.
    fn notify(&mut self, kind: BufferKind) {
        let ss = match kind {
            BufferKind::Command => self.completion.command(self.cmd.text(), &self.cmd_history),
            BufferKind::Filter => filter_suggestions(self.filter.text(), &self.filter_history),
        };
        self.buff_mut(kind).set_suggestions(ss);
    }

    fn prompt_key(&mut self, kind: BufferKind, k: Key) {
        let ev = buffer::handle_key(self.buff_mut(kind), k);
        if ev == PromptEvent::Typed {
            self.notify(kind);
        }
        if kind != BufferKind::Filter || ev == PromptEvent::Consumed {
            return;
        }
        if ev == PromptEvent::Accepted {
            self.filter_history.push(self.filter.text());
        }
        let text = self.filter.text().to_owned();
        if let Some(v) = self.stack.top_mut() {
            v.set_filter(&text);
        }
    }

    fn apply(&mut self, effects: Vec<Effect>) -> Vec<Cmd> {
        let mut cmds = Vec::new();
        for e in effects {
            match e {
                Effect::Push(v) => self.push_view(v),
                Effect::Pop => self.pop_view(),
                Effect::Flash(l, m) => self.flash.set(l, m),
                Effect::Status(l, m) => self.set_status(l, &m),
                Effect::Cmd(c) => {
                    // `resourceDelete`, `killCmd` : chaque objet supprimé perd sa marque.
                    if let (Cmd::Delete(r), Some(v)) = (&c, self.stack.top_mut()) {
                        v.delete_marks(&r.paths);
                    }
                    cmds.push(c);
                }
                Effect::Dialog(d) => self.dialog = Some(d),
            }
        }
        cmds
    }
}

/// `update` : applique un message à l'état et renvoie les commandes pour la boucle.
pub fn update(state: &mut AppState, msg: Msg) -> Vec<Cmd> {
    match msg {
        Msg::Key(k) => return state.on_key(k),
        Msg::Resize(..) => {}
        Msg::Tick(now) => {
            state.flash.tick(now);
            state.indicator.tick(now);
            let effects = state.stack.top_mut().map(|v| v.tick(now));
            if let Some(effects) = effects {
                return state.apply(effects);
            }
        }
        Msg::ClusterInfo(m) => state.set_cluster(m),
        Msg::Flash(l, m) => state.flash.set(l, m),
        Msg::Status(l, m) => state.set_status(l, &m),
        Msg::ClearStatus => state.clear_status(true),
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_personnalise() {
        assert_eq!(logo_lines("  \n"), LOGO_SMALL.map(str::to_owned).to_vec());
        assert_eq!(logo_lines("a\r\nb\tc\n\n"), ["a", "b    c"]);
        let tall = "1\n2\n3\n4\n5\n6\n7\n8";
        assert_eq!(logo_lines(tall), ["1", "2", "3", "4", "5", "6"]);
    }

    #[test]
    fn completion_commande() {
        let c = Completion {
            aliases: ["pods", "po", "deploy", "dp"].map(String::from).to_vec(),
            namespaces: ["default", "kube-system"].map(String::from).into(),
            contexts: vec!["dev".into()],
        };
        let mut h = History::default();
        assert!(c.command("", &h).is_empty());
        h.push("po");
        assert_eq!(c.command("", &h), ["po"]);
        assert_eq!(c.command("PO", &h), ["ds"]);
        assert_eq!(c.command("po kube", &h), ["-system"]);
    }

    #[test]
    fn suggestions_de_filtre() {
        let mut h = History::default();
        for f in ["nginx", "ngx", "redis"] {
            h.push(f);
        }
        assert_eq!(filter_suggestions("", &h), ["nginx", "ngx", "redis"]);
        assert_eq!(filter_suggestions("ng", &h), ["inx", "x"]);
        assert!(filter_suggestions("ngx", &h).is_empty());
    }
}
