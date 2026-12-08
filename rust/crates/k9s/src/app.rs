//! Le contrôleur : exécute les commandes que l'état de l'application renvoie à la boucle
//! (`gotoResource`, `Command.exec`, `saveCmd`), change de contexte et de namespace
//! (`useContext`, `switchContext`, `switchNS`), et choisit la vue de départ (`defaultCmd`).

use std::rc::Rc;

use k9s_cmd::Interpreter;
use k9s_kube::known;
use k9s_render::Row;
use k9s_tui::views::{Browser, BrowserEnv, Help, NsState, Spec};
use k9s_tui::{AppState, Cmd, HELP_NAME, View};

use crate::command::{Action, Commands, active_view_line, alias_header};
pub use crate::session::{ConfigSession, ContextInfo, Session};

/// `ctxCmd` : la vue des contextes.
const CTX_CMD: &str = "ctx";

/// Message flash quand la sauvegarde de la config est coupée (ADR-025).
pub const SAVE_DISABLED: &str =
    "k9s-rs: config saving is disabled (set K9S_RS_WRITE_CONFIG=1 to enable)";

/// Le contrôleur.
pub struct Controller<S> {
    /// Alias et métadonnées.
    pub commands: Commands,
    /// La config.
    pub session: S,
    /// Ce que partagent les navigateurs.
    pub env: Rc<BrowserEnv>,
    /// La source des logs ; `None` : pas de vue des logs (tests).
    pub logs: Option<Rc<dyn k9s_tui::views::LogSource>>,
    /// La source des vues YAML et describe ; `None` : pas de vue (tests).
    pub details: Option<Rc<dyn k9s_tui::views::DetailSource>>,
    /// L'exécuteur des suppressions ; `None` : suppression indisponible.
    pub deleter: Option<Rc<dyn crate::details::Deleter>>,
}

impl<S> std::fmt::Debug for Controller<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Controller").finish_non_exhaustive()
    }
}

impl<S: Session> Controller<S> {
    /// Une commande remontée par `update` (`Quit` et `Handover` restent à la boucle).
    pub fn on_cmd(&mut self, st: &mut AppState, c: Cmd) {
        match c {
            Cmd::Command(l) => self.goto(st, &l, true),
            Cmd::Replay(l) => self.goto(st, &l, false),
            Cmd::Push(l) => self.report(st, &l, |me, st| me.run_in(st, &l, false, true)),
            Cmd::UseContext(name) => self.use_context(st, &name),
            Cmd::UseNamespace(ns) => self.use_namespace(st, &ns),
            Cmd::Persist => match self.session.save() {
                Ok(true) => st.flash_mut().info("current context config saved"),
                Ok(false) => st.flash_mut().warn(SAVE_DISABLED),
                Err(e) => st.flash_mut().err(e),
            },
            Cmd::Logs(req) => self.open_logs(st, *req),
            Cmd::Details(req) => self.open_details(st, *req),
            Cmd::Delete(req) => self.delete(st, &req),
            Cmd::Quit | Cmd::Handover(_) => {}
        }
        self.sync_read_only(st);
    }

    /// `Config.IsReadOnly` peut changer avec le contexte : en-tête et navigateurs suivent.
    pub fn sync_read_only(&mut self, st: &mut AppState) {
        let ro = self.session.read_only();
        st.ui.read_only = ro;
        self.env.read_only.set(ro);
    }

    /// `gotoResource` : une erreur part en flash (le Go ouvre une boîte de dialogue).
    pub fn goto(&mut self, st: &mut AppState, line: &str, push: bool) {
        self.report(st, line, |me, st| me.run(st, line, push));
    }

    fn report(
        &mut self,
        st: &mut AppState,
        line: &str,
        f: impl FnOnce(&mut Self, &mut AppState) -> Result<(), String>,
    ) {
        if let Err(e) = f(self, st) {
            tracing::warn!(line, error = %e, "Command failed");
            st.flash_mut().err(e);
        }
    }

    /// `Command.run` puis `exec`, en vidant la pile.
    ///
    /// # Errors
    /// Le message à afficher.
    pub fn run(&mut self, st: &mut AppState, line: &str, push: bool) -> Result<(), String> {
        self.run_in(st, line, true, push)
    }

    /// `Command.run` : `clear` vide la pile et retient la vue active (`clearStack`).
    fn run_in(
        &mut self,
        st: &mut AppState,
        line: &str,
        clear: bool,
        push: bool,
    ) -> Result<(), String> {
        let ns = self.session.active_namespace();
        match self.commands.interpret(line, &ns)? {
            Action::Quit => tracing::info!("Quit command ignored outside of the prompt"),
            Action::Help => {
                if st.stack.top().is_some_and(|v| v.name() == HELP_NAME) {
                    st.pop_view();
                } else {
                    let hints = st.stack.top().map(View::hints).unwrap_or_default();
                    st.push_view(Box::new(Help::new(hints)));
                }
            }
            Action::Aliases { filter } => {
                let rows = self.commands.alias_rows();
                let v = Browser::aliases(alias_header(), rows, &filter, Rc::clone(&self.env));
                st.push_view(Box::new(v));
                if push {
                    st.cmd_history.push(line);
                }
            }
            Action::Contexts => {
                // `contextCmd` : la vue des contextes vide toujours la pile.
                let rows = self.context_rows()?;
                self.session.set_active_view(line.trim());
                st.stack.clear();
                st.push_view(Box::new(Browser::contexts(rows, Rc::clone(&self.env))));
                if push {
                    st.cmd_history.push(line.trim());
                }
            }
            Action::UseContext(name) => self.switch_context(st, &name, None)?,
            Action::Browse(b) => {
                // `@contexte` : changement de contexte d'abord, puis la ligne est relue dans le
                // nouveau contexte (alias et namespace actif ont changé).
                if let Some(ctx) = b.context.as_deref()
                    && ctx != self.session.active_context()
                {
                    self.switch_context(st, ctx, b.ns_arg.as_deref())?;
                    return self.run_in(st, line, clear, push);
                }
                if let Some(ns) = &b.switch_ns {
                    let ns = if ns == k9s_kube::CLUSTER_SCOPE {
                        ""
                    } else {
                        ns
                    };
                    self.session.set_active_namespace(ns)?;
                }
                if clear {
                    self.session.set_active_view(&active_view_line(&b.line));
                    st.stack.clear();
                }
                st.push_view(Box::new(Browser::new(b.spec, Rc::clone(&self.env))));
                if push {
                    st.cmd_history.push(&b.line);
                }
                self.sync_ns();
            }
        }
        Ok(())
    }

    /// Les lignes de la vue des contextes (`dao.Context.List` + `render.Context`).
    fn context_rows(&mut self) -> Result<Vec<Row>, String> {
        Ok(self
            .session
            .contexts()?
            .into_iter()
            .map(|c| {
                let mut name = c.name.clone();
                if c.current {
                    name.push_str("(*)");
                }
                Row::new(c.name, vec![name, c.cluster, c.user, c.namespace])
            })
            .collect())
    }

    /// `useContext` + `App.switchContext` : arrête la vue du sommet, change de contexte, recharge
    /// alias, skin, en-tête et complétion, puis ouvre la vue active du nouveau contexte. Sans
    /// connexion, la vue des contextes s'ouvre avec une erreur (`defaultCmd`).
    fn switch_context(
        &mut self,
        st: &mut AppState,
        name: &str,
        ns_arg: Option<&str>,
    ) -> Result<(), String> {
        if let Some(top) = st.stack.top_mut() {
            top.stop();
        }
        if let Err(e) = self.session.switch_context(name, ns_arg) {
            tracing::error!(context = name, error = %e, "Context switch failed");
            if let Some(top) = st.stack.top_mut() {
                top.start();
            }
            return Err(e);
        }
        let mut view = self.session.active_view();
        if Interpreter::new(&view).is_context_cmd() {
            known::POD.clone_into(&mut view);
            self.session.set_active_view(&view);
        }
        let ns = self.session.active_namespace();
        if ns_arg.is_none() && !self.session.is_valid_namespace(&ns) {
            tracing::warn!(ns, "Unable to validate namespace");
        }
        st.flash_mut().info(format!("Using {ns:?} namespace"));
        if let Err(e) = self.session.save() {
            tracing::error!(error = %e, "Fail to save config to disk");
        }
        self.commands = self.session.commands();
        st.completion.aliases = self.commands.completions();
        st.completion.namespaces = self.session.namespaces();
        st.theme = self.session.theme();
        st.set_cluster(self.session.cluster_meta());
        self.refresh_ns_access();
        tracing::debug!(context = name, ns, view, "Switching Context");
        if !self.session.connected() {
            self.run(st, CTX_CMD, true)?;
            st.flash_mut()
                .err(format!("k8s connection failed for context: {name}"));
            return Ok(());
        }
        st.flash_mut()
            .info(format!("Switching context to {name:?}::{ns:?}"));
        if let Err(e) = self.run(st, &view, true) {
            tracing::error!(command = %view, error = %e, "Command exec failed. Using contexts view");
            self.run(st, CTX_CMD, true)?;
            st.flash_mut().err(e);
        }
        Ok(())
    }

    /// `Context.useCtx` (Entrée sur un contexte) : changement de contexte, historique vidé.
    fn use_context(&mut self, st: &mut AppState, name: &str) {
        match self.switch_context(st, name, None) {
            Ok(()) => st.cmd_history.clear(),
            Err(e) => st.flash_mut().err(e),
        }
    }

    /// `App.switchNS` : le namespace devient l'actif (`-` devient vide), sans changer de vue.
    fn use_namespace(&mut self, st: &mut AppState, ns: &str) {
        if self.session.active_namespace() != ns {
            let ns = if ns == k9s_kube::CLUSTER_SCOPE {
                ""
            } else {
                ns
            };
            if let Err(e) = self.session.set_active_namespace(ns) {
                st.flash_mut().err(e);
                return;
            }
        }
        self.sync_ns();
    }

    /// Republie le namespace actif et les favoris pour les vues ([`NsState`]).
    fn sync_ns(&mut self) {
        let can_list_all = self.env.namespaces.borrow().can_list_all;
        let ns = NsState {
            active: self.session.active_namespace(),
            favorites: self.session.favorites(),
            can_list_all,
        };
        *self.env.namespaces.borrow_mut() = ns;
    }

    /// Relit le droit de lister tous les namespaces (touche `0`), puis [`Self::sync_ns`].
    fn refresh_ns_access(&mut self) {
        let can = self.session.can_list_all_namespaces();
        self.env.namespaces.borrow_mut().can_list_all = can;
        self.sync_ns();
    }

    /// `defaultCmd(true)` : sans connexion, la vue des contextes ; sinon la vue active de la
    /// config (ou `--command`), et la vue des contextes si elle est vide ou échoue.
    pub fn start(&mut self, st: &mut AppState, connected: bool) {
        self.sync_read_only(st);
        self.refresh_ns_access();
        if connected {
            let view = self.session.active_view();
            let line = if view.trim().is_empty() {
                CTX_CMD.to_owned()
            } else {
                view
            };
            match self.run(st, &line, true) {
                Ok(()) if !st.stack.is_empty() => return,
                Ok(()) => {}
                Err(e) => {
                    tracing::error!(command = %line, error = %e, "Command exec failed. Using default command");
                    st.flash_mut().err(e);
                }
            }
        }
        match self.run(st, CTX_CMD, true) {
            Ok(()) if !st.stack.is_empty() => {}
            res => {
                if let Err(e) = res {
                    tracing::error!(error = %e, "Default command failed");
                }
                let ns = self.session.active_namespace();
                let spec = Spec::new(k9s_kube::Gvr::new(known::POD), "Pod", true, &ns);
                st.stack.clear();
                st.push_view(Box::new(Browser::new(spec, Rc::clone(&self.env))));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Duration;

    use k8s_openapi::apimachinery::pkg::apis::meta::v1::{APIResource, APIResourceList};
    use k9s_config::alias::Aliases;
    use k9s_tui::views::{DataSource, Fetch, Query};
    use k9s_tui::{FlashLevel, Key, Msg, update};

    use super::*;
    use crate::meta::Metas;

    /// Une session en mémoire : deux contextes (`prod` courant, `dev`), plus `down` qui ne
    /// répond pas. L'état de chaque contexte quitté est gardé, comme le fait la config.
    #[derive(Default)]
    struct FakeSession {
        read_only: bool,
        ns: String,
        view: String,
        saved: RefCell<u32>,
        write: bool,
        context: String,
        favorites: Vec<String>,
        /// `(namespace, vue, favoris)` des contextes quittés.
        others: std::collections::HashMap<String, (String, String, Vec<String>)>,
        /// Les changements de contexte : `(nom, namespace de la ligne)`.
        switches: Vec<(String, Option<String>)>,
        commands: Commands,
    }

    impl Session for FakeSession {
        fn read_only(&mut self) -> bool {
            self.read_only
        }
        fn active_namespace(&mut self) -> String {
            self.ns.clone()
        }
        fn set_active_namespace(&mut self, ns: &str) -> Result<(), String> {
            let ns = if ns.is_empty() { "all" } else { ns };
            ns.clone_into(&mut self.ns);
            self.favorites.retain(|f| f != ns);
            self.favorites.insert(0, ns.to_owned());
            Ok(())
        }
        fn active_view(&mut self) -> String {
            std::mem::take(&mut self.view)
        }
        fn set_active_view(&mut self, line: &str) {
            line.clone_into(&mut self.view);
        }
        fn save(&mut self) -> Result<bool, String> {
            *self.saved.borrow_mut() += 1;
            Ok(self.write)
        }
        fn active_context(&mut self) -> String {
            self.context.clone()
        }
        fn favorites(&mut self) -> Vec<String> {
            self.favorites.clone()
        }
        fn contexts(&mut self) -> Result<Vec<ContextInfo>, String> {
            Ok(["prod", "dev", "down"]
                .into_iter()
                .map(|n| ContextInfo {
                    name: n.to_owned(),
                    cluster: format!("{n}-cluster"),
                    user: format!("{n}-user"),
                    namespace: String::new(),
                    current: n == self.context,
                })
                .collect())
        }
        fn can_list_all_namespaces(&mut self) -> bool {
            self.context != "dev"
        }
        fn namespaces(&mut self) -> std::collections::BTreeSet<String> {
            [format!("{}-ns", self.context)].into()
        }
        fn is_valid_namespace(&mut self, _ns: &str) -> bool {
            true
        }
        fn connected(&mut self) -> bool {
            self.context != "down"
        }
        fn switch_context(&mut self, name: &str, ns: Option<&str>) -> Result<(), String> {
            if !["prod", "dev", "down"].contains(&name) {
                return Err(format!("context {name:?} does not exist"));
            }
            self.switches.push((name.to_owned(), ns.map(str::to_owned)));
            let old = (
                std::mem::take(&mut self.ns),
                std::mem::take(&mut self.view),
                std::mem::take(&mut self.favorites),
            );
            let old_name = std::mem::replace(&mut self.context, name.to_owned());
            self.others.insert(old_name, old);
            let (ns_, view, favs) = self.others.remove(name).unwrap_or_else(|| {
                (
                    "default".to_owned(),
                    "pods".to_owned(),
                    vec!["default".to_owned()],
                )
            });
            self.ns = ns.map_or(ns_, str::to_owned);
            self.view = view;
            self.favorites = favs;
            Ok(())
        }
        fn commands(&mut self) -> Commands {
            self.commands.clone()
        }
        fn theme(&mut self) -> k9s_tui::Theme {
            k9s_tui::Theme::stock()
        }
        fn cluster_meta(&mut self) -> k9s_tui::ClusterMeta {
            k9s_tui::ClusterMeta {
                context: self.context.clone(),
                ..k9s_tui::ClusterMeta::default()
            }
        }
    }

    struct NoData;

    impl DataSource for NoData {
        fn fetch(&self, _q: &Query) -> Fetch {
            Fetch::Pending
        }
    }

    fn controller(view: &str) -> Controller<FakeSession> {
        let res = |name: &str, kind: &str, namespaced: bool| APIResource {
            name: name.to_owned(),
            kind: kind.to_owned(),
            namespaced,
            ..APIResource::default()
        };
        let metas = Metas::load(&[
            APIResourceList {
                group_version: "v1".to_owned(),
                resources: vec![
                    res("pods", "Pod", true),
                    res("nodes", "Node", false),
                    res("namespaces", "Namespace", false),
                ],
            },
            APIResourceList {
                group_version: "apps/v1".to_owned(),
                resources: vec![res("deployments", "Deployment", true)],
            },
        ]);
        let mut aliases = Aliases::new();
        aliases.load_default_aliases();
        aliases.define(known::DP, &["dp"]);
        metas.define_aliases(&mut aliases);
        let source: Rc<dyn DataSource> = Rc::new(NoData);
        let commands = Commands { aliases, metas };
        Controller {
            commands: commands.clone(),
            session: FakeSession {
                ns: "default".to_owned(),
                view: view.to_owned(),
                context: "prod".to_owned(),
                favorites: vec!["default".to_owned()],
                commands,
                ..FakeSession::default()
            },
            env: Rc::new(BrowserEnv {
                source,
                refresh: Duration::from_secs(2),
                gpu_vendors: Vec::new(),
                clock: Rc::new(jiff::Timestamp::now),
                namespaces: RefCell::default(),
                read_only: std::cell::Cell::new(false),
            }),
            logs: None,
            details: None,
            deleter: None,
        }
    }

    fn crumbs(st: &AppState) -> Vec<String> {
        st.stack.crumbs().into_iter().map(str::to_owned).collect()
    }

    /// Une ligne tapée dans la barre `:`, jusqu'au contrôleur.
    fn type_cmd(c: &mut Controller<FakeSession>, st: &mut AppState, line: &str) {
        let mut cmds = update(st, Msg::Key(Key::Char(':')));
        for ch in line.chars() {
            cmds.extend(update(st, Msg::Key(Key::Char(ch))));
        }
        cmds.extend(update(st, Msg::Key(Key::Enter)));
        for cmd in cmds {
            c.on_cmd(st, cmd);
        }
    }

    fn key(c: &mut Controller<FakeSession>, st: &mut AppState, k: Key) {
        for cmd in update(st, Msg::Key(k)) {
            c.on_cmd(st, cmd);
        }
    }

    #[test]
    fn vue_de_depart() {
        let mut c = controller("dp kube-system");
        let mut st = AppState::default();
        c.start(&mut st, true);
        assert_eq!(crumbs(&st), ["Deployment"]);
        assert_eq!(c.session.ns, "kube-system");
        assert_eq!(st.cmd_history.list(), ["apps/v1/deployments kube-system"]);

        let mut c = controller("nope");
        let mut st = AppState::default();
        c.start(&mut st, true);
        assert_eq!(
            crumbs(&st),
            [k9s_tui::views::CONTEXTS_NAME],
            "vue inconnue : la vue des contextes (`defaultCmd(true)`)"
        );
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Err, "`nope` command not found"))
        );

        let mut c = controller("");
        let mut st = AppState::default();
        c.start(&mut st, true);
        assert_eq!(
            crumbs(&st),
            [k9s_tui::views::CONTEXTS_NAME],
            "vue active vide : la vue des contextes"
        );

        let mut c = controller("dp");
        let mut st = AppState::default();
        c.start(&mut st, false);
        assert_eq!(
            crumbs(&st),
            [k9s_tui::views::CONTEXTS_NAME],
            "sans connexion : la vue des contextes"
        );
    }

    #[test]
    fn commandes_et_historique() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        type_cmd(&mut c, &mut st, "dp");
        assert_eq!(crumbs(&st), ["Deployment"], "la pile est vidée");
        assert_eq!(c.session.view, "apps/v1/deployments default");
        type_cmd(&mut c, &mut st, "nodes");
        assert_eq!(crumbs(&st), ["Node"], "{:?}", st.flash().message());
        assert_eq!(
            c.session.ns, "default",
            "ressource sans namespace : ns actif inchangé"
        );

        // `[` revient en arrière sans empiler dans l'historique.
        key(&mut c, &mut st, Key::Char('['));
        assert_eq!(crumbs(&st), ["Deployment"]);
        key(&mut c, &mut st, Key::Char(']'));
        assert_eq!(crumbs(&st), ["Node"]);
        assert_eq!(st.cmd_history.list().len(), 3);

        type_cmd(&mut c, &mut st, "nope");
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Err, "`nope` command not found"))
        );
        assert_eq!(crumbs(&st), ["Node"], "erreur : la vue reste");
    }

    #[test]
    fn aide_et_alias() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        type_cmd(&mut c, &mut st, "help");
        assert_eq!(st.stack.top().map(View::name), Some(HELP_NAME));
        type_cmd(&mut c, &mut st, "help");
        assert_eq!(crumbs(&st), ["Pod"], "`:help` ferme l'aide ouverte");

        key(&mut c, &mut st, Key::Ctrl('a'));
        assert_eq!(crumbs(&st), ["Pod", k9s_tui::ALIASES_NAME]);
        key(&mut c, &mut st, Key::Ctrl('a'));
        assert_eq!(crumbs(&st), ["Pod"], "Ctrl-A referme la vue des alias");

        type_cmd(&mut c, &mut st, "aliases /deploy");
        let top = st.stack.top().expect("vue");
        assert!(top.title().contains("</deploy>"), "{}", top.title());
        // Entrée sur une ligne des alias ouvre la ressource.
        key(&mut c, &mut st, Key::Enter);
        assert_eq!(crumbs(&st), ["Deployment"]);
    }

    #[test]
    fn sauvegarde_coupee() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.on_cmd(&mut st, Cmd::Persist);
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Warn, SAVE_DISABLED))
        );
        c.session.write = true;
        c.on_cmd(&mut st, Cmd::Persist);
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Info, "current context config saved"))
        );
        assert_eq!(*c.session.saved.borrow(), 2);
    }

    /// Le sommet de la pile, vu comme un navigateur.
    fn top(st: &AppState) -> String {
        st.stack.top().map(View::title).unwrap_or_default()
    }

    #[test]
    fn changement_de_namespace() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        assert!(c.env.namespaces.borrow().can_list_all);

        type_cmd(&mut c, &mut st, "ns kube-system");
        assert_eq!(crumbs(&st), ["Pod"], "`:ns x` montre les pods de x");
        assert!(top(&st).contains("pods(kube-system)"), "{}", top(&st));
        assert_eq!(c.session.ns, "kube-system");
        assert_eq!(c.session.view, "v1/pods kube-system");
        let ns = c.env.namespaces.borrow().clone();
        assert_eq!(ns.active, "kube-system", "publié pour les vues");
        assert_eq!(ns.favorites, ["kube-system", "default"]);

        type_cmd(&mut c, &mut st, "ns all");
        assert!(top(&st).contains("pods(all)"), "{}", top(&st));
        assert_eq!(c.session.ns, "all");

        // Les favoris sont sur les touches du navigateur au tick suivant : 0 = all,
        // 1 = kube-system, 2 = default.
        update(&mut st, Msg::Tick(std::time::Instant::now()));
        key(&mut c, &mut st, Key::Char('1'));
        assert_eq!(c.session.ns, "kube-system", "touche 1 : favori kube-system");
        assert!(top(&st).contains("pods(kube-system)"), "{}", top(&st));
        assert_eq!(crumbs(&st), ["Pod"], "même vue");
        assert_eq!(
            st.flash().message(),
            Some((
                FlashLevel::Info,
                "Viewing v1/pods in namespace `kube-system`..."
            ))
        );
    }

    #[test]
    fn vue_des_namespaces() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        type_cmd(&mut c, &mut st, "namespaces");
        assert_eq!(crumbs(&st), ["Namespace"]);
        // Entrée sur un namespace : ses pods, empilés sur la vue des namespaces.
        c.on_cmd(&mut st, Cmd::Push("v1/pods team".to_owned()));
        assert_eq!(crumbs(&st), ["Namespace", "Pod"]);
        assert_eq!(c.session.ns, "team");
        assert_eq!(
            c.session.view, "v1/namespaces",
            "pile non vidée : vue active inchangée"
        );
        assert_eq!(
            st.cmd_history.list().last().map(String::as_str),
            Some("v1/pods team")
        );
        // `u` : le namespace devient l'actif, sans changer de vue.
        c.on_cmd(&mut st, Cmd::UseNamespace("kube-system".to_owned()));
        assert_eq!(c.session.ns, "kube-system");
        assert_eq!(c.env.namespaces.borrow().active, "kube-system");
        assert_eq!(crumbs(&st), ["Namespace", "Pod"]);
    }

    #[test]
    fn vue_des_contextes_et_entree() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        type_cmd(&mut c, &mut st, "ns team");
        type_cmd(&mut c, &mut st, "ctx");
        assert_eq!(crumbs(&st), [k9s_tui::views::CONTEXTS_NAME]);
        assert_eq!(c.session.view, "ctx", "vue active : ctx (comme Go)");
        assert!(top(&st).contains("contexts(all)[3]"), "{}", top(&st));

        // Lignes triées par nom : dev, down, prod(*). Entrée sur dev.
        key(&mut c, &mut st, Key::Enter);
        assert_eq!(c.session.switches, [("dev".to_owned(), None)]);
        assert_eq!(c.session.context, "dev");
        assert_eq!(
            st.cluster().map(|(m, _)| m.context.clone()).as_deref(),
            Some("dev"),
            "en-tête mis à jour"
        );
        assert_eq!(crumbs(&st), ["Pod"], "vue active du nouveau contexte");
        assert!(top(&st).contains("pods(default)"), "{}", top(&st));
        assert!(
            st.cmd_history.list().is_empty(),
            "`useCtx` vide l'historique"
        );
        assert_eq!(st.completion.namespaces, ["dev-ns".to_owned()].into());
        assert!(!c.env.namespaces.borrow().can_list_all, "droits relus");
        assert_eq!(
            st.flash().message(),
            Some((
                FlashLevel::Info,
                "Switching context to \"dev\"::\"default\""
            ))
        );

        // Retour sur prod : son namespace et sa vue sont repris.
        type_cmd(&mut c, &mut st, "ctx prod");
        assert_eq!(c.session.context, "prod");
        assert_eq!(c.session.ns, "team");
        assert!(top(&st).contains("pods(team)"), "{}", top(&st));
        assert_eq!(
            c.session.view, "v1/pods team",
            "la vue `ctx` du contexte quitté devient les pods"
        );
        assert_eq!(
            st.cmd_history.list(),
            ["v1/pods team"],
            "`:ctx x` garde l'historique et y ajoute la vue ouverte"
        );
    }

    #[test]
    fn contexte_inconnu_ou_injoignable() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        type_cmd(&mut c, &mut st, "ctx nope");
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Err, "context \"nope\" does not exist"))
        );
        assert_eq!(c.session.context, "prod");
        assert_eq!(crumbs(&st), ["Pod"], "la vue reste");

        type_cmd(&mut c, &mut st, "ctx down");
        assert_eq!(c.session.context, "down");
        assert_eq!(crumbs(&st), [k9s_tui::views::CONTEXTS_NAME]);
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Err, "k8s connection failed for context: down"))
        );
    }

    #[test]
    fn commande_avec_arobase_contexte() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        type_cmd(&mut c, &mut st, "dp kube-system @dev");
        assert_eq!(
            c.session.switches,
            [("dev".to_owned(), Some("kube-system".to_owned()))]
        );
        assert_eq!(c.session.context, "dev");
        assert_eq!(crumbs(&st), ["Deployment"]);
        assert!(
            top(&st).contains("deployments(kube-system)"),
            "{}",
            top(&st)
        );
        assert_eq!(
            c.session.view, "apps/v1/deployments kube-system",
            "vue active sans le `@contexte`"
        );
        assert_eq!(
            st.cmd_history.list().last().map(String::as_str),
            Some("apps/v1/deployments @dev kube-system")
        );
        assert_eq!(
            st.cluster().map(|(m, _)| m.context.clone()).as_deref(),
            Some("dev")
        );

        // Même contexte : pas de nouveau changement.
        type_cmd(&mut c, &mut st, "pods @dev");
        assert_eq!(c.session.switches.len(), 1);
        assert_eq!(crumbs(&st), ["Pod"]);
        // Commande inconnue : rien ne change.
        type_cmd(&mut c, &mut st, "nope @prod");
        assert_eq!(c.session.switches.len(), 1);
        assert_eq!(c.session.context, "dev");
    }

    /// Note les suppressions demandées.
    #[derive(Default)]
    struct Deletes(RefCell<Vec<k9s_tui::views::DeleteRequest>>);

    impl crate::details::Deleter for Deletes {
        fn delete(&self, req: &k9s_tui::views::DeleteRequest) {
            self.0.borrow_mut().push(req.clone());
        }
    }

    /// Répond un texte fixe.
    struct Fixed;

    impl k9s_tui::views::DetailSource for Fixed {
        fn fetch(&self, _req: &k9s_tui::views::DetailRequest) -> k9s_tui::views::Pending {
            k9s_tui::views::Pending::ready(Ok("Name: api\n".to_owned()))
        }
    }

    #[test]
    fn details_et_suppression_par_le_controleur() {
        use k9s_tui::views::{DeleteRequest, DetailKind, DetailRequest};

        let mut c = controller("v1/pods");
        let deletes = Rc::new(Deletes::default());
        c.deleter = Some(deletes.clone());
        let mut st = AppState::default();
        c.start(&mut st, true);
        let req = DetailRequest {
            kind: DetailKind::Describe,
            gvr: k9s_kube::Gvr::new(known::POD),
            path: "default/api".to_owned(),
            kind_name: "Pod".to_owned(),
            managed: false,
        };
        c.on_cmd(&mut st, Cmd::Details(Box::new(req.clone())));
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Err, "details are not available"))
        );
        c.details = Some(Rc::new(Fixed));
        c.on_cmd(&mut st, Cmd::Details(Box::new(req)));
        assert_eq!(crumbs(&st), ["Pod", "Describe"]);

        let del = DeleteRequest {
            gvr: k9s_kube::Gvr::new(known::POD),
            paths: vec!["default/api".to_owned()],
            propagation: None,
            grace: Some(0),
            kill: false,
        };
        c.on_cmd(&mut st, Cmd::Delete(Box::new(del.clone())));
        assert_eq!(deletes.0.borrow().as_slice(), std::slice::from_ref(&del));

        // Lecture seule : rien ne part, l'en-tête et les navigateurs suivent.
        c.session.read_only = true;
        c.on_cmd(&mut st, Cmd::Delete(Box::new(del)));
        assert_eq!(deletes.0.borrow().len(), 1);
        assert!(st.ui.read_only && c.env.read_only.get());
    }
}
