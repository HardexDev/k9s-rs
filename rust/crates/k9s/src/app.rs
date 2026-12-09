//! Le contrôleur : exécute les commandes que l'état de l'application renvoie à la boucle
//! (`gotoResource`, `Command.exec`, `saveCmd`), change de contexte et de namespace
//! (`useContext`, `switchContext`, `switchNS`), et choisit la vue de départ (`defaultCmd`).

use std::rc::Rc;

use k9s_cmd::Interpreter;
use k9s_kube::known;
use k9s_render::Row;
use k9s_tui::views::{Browser, BrowserEnv, ErrorDialog, Help, Jump, NsState, OwnerJump, Spec};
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
            Cmd::Push(l) => self.report(st, &l, |me, st| me.run_in(st, &l, false, true, None)),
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
            Cmd::Edit(gvr, path) => self.edit(st, &gvr, &path),
            Cmd::Copy(text, done) => match self.session.copy(&text) {
                Ok(()) => st.flash_mut().info(done),
                Err(e) => st.flash_mut().err(e),
            },
            Cmd::Jump(j) => self.jump(st, *j),
            Cmd::JumpOwner(o) => self.jump_owner(st, &o),
            Cmd::ExternalLogs(c) => self.open_external_logs(st, *c),
            Cmd::Quit | Cmd::Handover(_) => {}
        }
        self.sync_read_only(st);
    }

    /// `editRes` (`browser.go:558`) : `kubectl edit` au premier plan, jamais en lecture seule.
    fn edit(&mut self, st: &mut AppState, gvr: &k9s_kube::Gvr, path: &str) {
        if self.session.read_only() {
            st.flash_mut().err("edit is disabled in read-only mode");
            return;
        }
        let (flags, ctx) = self.session.kubectl_target();
        let env = self.session.env();
        let child = crate::exec::edit_command(&flags, &ctx, gvr, path, &env);
        st.post(Cmd::Handover(child));
    }

    /// Un navigateur avec les sauts personnalisés du moment (`RefreshCustomJumps` de
    /// `Table.Init`) et les visionneuses de logs externes de `k9s-rs.yaml` (ADR-039).
    fn browser(&mut self, spec: Spec) -> Browser {
        let viewers = Rc::new(self.log_viewers());
        Browser::new(spec, Rc::clone(&self.env))
            .with_jumps(Rc::new(self.session.custom_jumps()))
            .with_log_viewers(viewers)
    }

    /// `customJump` (`custom_jump.go`), la cible calculée par le navigateur : le namespace
    /// cible devient l'actif (sauf tous et hors namespace), puis la vue est empilée (`inject`).
    fn jump(&mut self, st: &mut AppState, j: Jump) {
        let gvr = j.gvr.to_string();
        let Some(meta) = self.commands.metas.get(&gvr).cloned() else {
            st.flash_mut().err(format!(
                "Custom jump failed: failed to inject target view: no resource meta defined for\n {gvr:?}"
            ));
            return;
        };
        if !j.ns.is_empty()
            && j.ns != k9s_kube::CLUSTER_SCOPE
            && let Err(e) = self.session.set_active_namespace(&j.ns)
        {
            tracing::error!(error = %e, "Unable to set active namespace during custom jump");
        }
        let ns = self.session.active_namespace();
        let spec = Spec {
            labels: j.labels,
            fields: j.fields,
            verbs: meta.verbs.clone(),
            k9s_meta: meta.is_k9s(),
            ..Spec::new(j.gvr, &meta.kind, meta.namespaced, &ns)
        };
        let b = self.browser(spec);
        st.push_view(Box::new(b));
        self.sync_ns();
    }

    /// `jumpOwner` (`owner_extender.go:101`) : le GVR du propriétaire (`GVK2GVR`), puis
    /// `gotoResource(gvr, fqn, false, true)` sur cet objet seul.
    fn jump_owner(&mut self, st: &mut AppState, o: &OwnerJump) {
        let (group, version) = o
            .api_version
            .split_once('/')
            .unwrap_or(("", o.api_version.as_str()));
        let found = self.commands.metas.gvrs().find_map(|g| {
            let meta = self.commands.metas.get(g)?;
            let gvr = k9s_kube::Gvr::new(g);
            (gvr.g() == group && gvr.v() == version && meta.kind == o.kind)
                .then(|| (g.to_owned(), meta.namespaced))
        });
        let Some((gvr, namespaced)) = found else {
            let e = format!("unsupported GVK: {}/{}", o.api_version, o.kind);
            tracing::warn!(error = %e, "Unable to jump to owner of resource");
            if !o.quiet {
                st.flash_mut().warn(format!("Unable to jump owner: {e}"));
            }
            return;
        };
        let ns = if namespaced {
            o.ns.as_str()
        } else {
            k9s_kube::CLUSTER_SCOPE
        };
        let fqn = if ns.is_empty() {
            o.name.clone()
        } else {
            format!("{ns}/{}", o.name)
        };
        self.report(st, &gvr, |me, st| {
            me.run_in(st, &gvr, false, true, Some(fqn))
        });
    }

    /// `Config.IsReadOnly` peut changer avec le contexte : en-tête et navigateurs suivent.
    pub fn sync_read_only(&mut self, st: &mut AppState) {
        let ro = self.session.read_only();
        st.ui.read_only = ro;
        self.env.read_only.set(ro);
    }

    /// `gotoResource` (`app.go:790`) : une erreur ouvre la boîte d'erreur (`ShowError`).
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
            st.open_dialog(Box::new(ErrorDialog::new(&e)));
        }
    }

    /// `Command.run` puis `exec`, en vidant la pile.
    ///
    /// # Errors
    /// Le message à afficher.
    pub fn run(&mut self, st: &mut AppState, line: &str, push: bool) -> Result<(), String> {
        self.run_in(st, line, true, push, None)
    }

    /// `Command.run` : `clear` vide la pile et retient la vue active (`clearStack`) ;
    /// `instance` ne montre que cet objet (`SetInstance`).
    fn run_in(
        &mut self,
        st: &mut AppState,
        line: &str,
        clear: bool,
        push: bool,
        instance: Option<String>,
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
            Action::UseContext(name) => {
                // `specialCmd` : l'erreur de `contextCmd` part en flash.
                if let Err(e) = self.switch_context(st, &name, None) {
                    st.flash_mut().err(e);
                }
            }
            Action::Cow(msg) => st.open_dialog(Box::new(ErrorDialog::new(&msg))),
            Action::Flash(msg) => st.flash_mut().err(msg),
            Action::Browse(b) => {
                // `@contexte` : changement de contexte d'abord, puis la ligne est relue dans le
                // nouveau contexte (alias et namespace actif ont changé).
                if let Some(ctx) = b.context.as_deref()
                    && ctx != self.session.active_context()
                {
                    self.switch_context(st, ctx, b.ns_arg.as_deref())?;
                    return self.run_in(st, line, clear, push, instance);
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
                let spec = Spec { instance, ..b.spec };
                let v = self.browser(spec);
                st.push_view(Box::new(v));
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
        self.start_view(st, connected);
        // `k9s-rs.yaml` invalide : pas de visionneuse externe, et l'erreur en flash (ADR-039).
        if let Err(e) = self.session.k9s_rs() {
            tracing::error!(error = %e, "k9s-rs.yaml load failed");
            st.flash_mut().err(e);
        }
    }

    fn start_view(&mut self, st: &mut AppState, connected: bool) {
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
                let v = self.browser(spec);
                st.push_view(Box::new(v));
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
        /// Le presse-papier : ce qui y a été copié.
        clipboard: Vec<String>,
        /// Le texte de `k9s-rs.yaml` ; `None` : fichier absent.
        k9s_rs: Option<String>,
        /// L'environnement de la session.
        vars: Vec<(String, String)>,
    }

    impl Session for FakeSession {
        fn k9s_rs(&mut self) -> Result<k9s_config::k9s_rs::K9sRs, String> {
            self.k9s_rs.as_ref().map_or_else(
                || Ok(k9s_config::k9s_rs::K9sRs::default()),
                |t| k9s_config::k9s_rs::K9sRs::parse(t.as_bytes()).map_err(|e| e.to_string()),
            )
        }
        fn env(&mut self) -> std::sync::Arc<k9s_config::paths::Env> {
            std::sync::Arc::new(k9s_config::paths::Env::new(self.vars.clone(), "me"))
        }
        fn copy(&mut self, text: &str) -> Result<(), String> {
            if text == "boom" {
                return Err(crate::clipboard::MISSING.to_owned());
            }
            self.clipboard.push(text.to_owned());
            Ok(())
        }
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
            dialog(&st),
            Some(("<error>", "< Ruroh? `nope` command not found >"))
        );
        assert_eq!(crumbs(&st), ["Node"], "erreur : la vue reste");
        key(&mut c, &mut st, Key::Enter);
        assert!(st.dialog().is_none(), "Dismiss");
    }

    /// Titre et première ligne de la boîte ouverte.
    fn dialog(st: &AppState) -> Option<(&str, &str)> {
        st.dialog()
            .map(|d| (d.title(), d.message().lines().next().unwrap_or_default()))
    }

    #[test]
    fn erreurs_de_commande_en_boite_ou_en_flash() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        type_cmd(&mut c, &mut st, "cow moo");
        assert_eq!(dialog(&st), Some(("<error>", "< Ruroh? moo >")));
        key(&mut c, &mut st, Key::Esc);
        assert!(st.dialog().is_none());

        type_cmd(&mut c, &mut st, "cow");
        assert!(st.dialog().is_none());
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Err, "Invalid command. Use `cow xxx`"))
        );
        type_cmd(&mut c, &mut st, "xray po");
        assert!(st.dialog().is_none(), "commande spéciale : flash");
        // Entrée sur un namespace inconnu de la vue (`gotoResource`) : la boîte.
        c.on_cmd(&mut st, Cmd::Push("nope".to_owned()));
        assert_eq!(
            dialog(&st),
            Some(("<error>", "< Ruroh? `nope` command not found >"))
        );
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

    #[test]
    fn edit_rend_la_main_a_kubectl() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        let pods = k9s_kube::Gvr::new(known::POD);
        c.on_cmd(&mut st, Cmd::Edit(pods.clone(), "default/api".to_owned()));
        let posted = st.take_posted();
        let [Cmd::Handover(child)] = posted.as_slice() else {
            panic!("{posted:?}")
        };
        assert_eq!(child.program, "kubectl");
        assert_eq!(
            child.args,
            ["edit", "--context", "prod", "pods/api", "-n", "default"]
        );
        assert!(
            child.env.is_empty(),
            "environnement vide : pas de KUBE_EDITOR"
        );

        c.session.read_only = true;
        c.on_cmd(&mut st, Cmd::Edit(pods, "default/api".to_owned()));
        assert!(st.take_posted().is_empty());
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Err, "edit is disabled in read-only mode"))
        );
    }

    #[test]
    fn saut_vers_le_proprietaire() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        let owner = |api: &str, kind: &str, quiet| {
            Cmd::JumpOwner(Box::new(OwnerJump {
                ns: "default".to_owned(),
                api_version: api.to_owned(),
                kind: kind.to_owned(),
                name: "web".to_owned(),
                quiet,
            }))
        };
        c.on_cmd(&mut st, owner("apps/v1", "Deployment", false));
        assert_eq!(st.stack.len(), 2, "sans vider la pile");
        let top = st.stack.top().expect("vue");
        assert!(
            top.title().contains("deployments(default)"),
            "{}",
            top.title()
        );
        assert_eq!(
            st.cmd_history.list().last().map(String::as_str),
            Some("apps/v1/deployments default"),
            "historique, namespace ajouté par `SwitchNS` comme en Go"
        );

        c.on_cmd(&mut st, owner("v1", "Node", false));
        assert_eq!(st.stack.len(), 3);
        assert_eq!(st.stack.top().expect("vue").name(), "Node");

        c.on_cmd(&mut st, owner("foo/v1", "Bar", false));
        assert_eq!(
            st.flash().message(),
            Some((
                FlashLevel::Warn,
                "Unable to jump owner: unsupported GVK: foo/v1/Bar"
            ))
        );
        st.flash_mut().clear();
        c.on_cmd(&mut st, owner("foo/v1", "Bar", true));
        assert_eq!(
            st.flash().message(),
            None,
            "choix de la liste : erreur perdue"
        );
        assert_eq!(st.stack.len(), 3);
    }

    #[test]
    fn saut_personnalise_par_le_controleur() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        let jump = |gvr: &str, ns: &str| {
            Cmd::Jump(Box::new(Jump {
                gvr: k9s_kube::Gvr::new(gvr),
                ns: ns.to_owned(),
                labels: k9s_cmd::labels::Selector::parse("app=web").ok(),
                fields: Some("spec.nodeName=n1".to_owned()),
            }))
        };
        c.on_cmd(&mut st, jump("apps/v1/deployments", "team"));
        assert_eq!(c.session.ns, "team", "le namespace cible devient l'actif");
        assert_eq!(st.stack.len(), 2);
        let title = st.stack.top().expect("vue").title();
        assert!(title.contains("deployments(team)"), "{title}");
        assert!(title.contains("app=web"), "{title}");

        c.on_cmd(&mut st, jump("v1/pods", ""));
        assert_eq!(c.session.ns, "team", "tous : namespace actif inchangé");
        assert_eq!(st.stack.len(), 3);

        c.on_cmd(&mut st, jump("v1/nope", "x"));
        assert_eq!(
            st.flash().message(),
            Some((
                FlashLevel::Err,
                "Custom jump failed: failed to inject target view: no resource meta defined for\n \"v1/nope\""
            ))
        );
        assert_eq!(st.stack.len(), 3);
    }

    #[test]
    fn copie_par_le_controleur() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.on_cmd(&mut st, Cmd::Copy("a\nb".to_owned(), "2 copied".to_owned()));
        assert_eq!(c.session.clipboard, ["a\nb"]);
        assert_eq!(st.flash().message(), Some((FlashLevel::Info, "2 copied")));
        c.on_cmd(&mut st, Cmd::Copy("boom".to_owned(), "copied".to_owned()));
        assert_eq!(
            st.flash().message(),
            Some((FlashLevel::Err, crate::clipboard::MISSING))
        );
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

    /// Un dossier temporaire avec un exécutable `fakestern` : affiche `$TERM`, `$FOO` et ses
    /// arguments, attend une ligne, puis sort en 3.
    fn viewer_bin() -> (tempfile::TempDir, String) {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tmp");
        let bin = dir.path().join("fakestern");
        std::fs::write(
            &bin,
            "#!/bin/sh\nprintf '%s %s %s\\r\\n' \"$TERM\" \"$FOO\" \"$*\"\nread x\nexit 3\n",
        )
        .expect("script");
        let mut perm = std::fs::metadata(&bin).expect("meta").permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&bin, perm).expect("chmod");
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        (dir, path)
    }

    fn hints(st: &AppState) -> Vec<(String, String)> {
        st.stack
            .top()
            .map(View::hints)
            .unwrap_or_default()
            .into_iter()
            .map(|h| (h.mnemonic, h.description))
            .collect()
    }

    #[test]
    fn visionneuse_externe_par_le_controleur() {
        let (_dir, path) = viewer_bin();
        let mut c = controller("v1/pods");
        c.session.vars = vec![
            ("PATH".to_owned(), path),
            ("FOO".to_owned(), "bar".to_owned()),
            ("TERM".to_owned(), "dumb".to_owned()),
            ("HOME".to_owned(), "/".to_owned()),
        ];
        c.session.k9s_rs = Some(
            "logViewer:\n  all:\n    command: fakestern\n    args: [$CONTEXT, $NAME]\n  pods:\n    command: nope\n"
                .to_owned(),
        );
        let mut st = AppState::default();
        c.start(&mut st, true);
        assert!(
            st.flash()
                .message()
                .is_none_or(|(l, _)| l != FlashLevel::Err),
            "config valide : pas d'erreur {:?}",
            st.flash().message()
        );
        let hh = hints(&st);
        assert!(
            hh.contains(&("l".to_owned(), "Logs <nope>".to_owned())),
            "{hh:?}"
        );
        assert!(
            hh.contains(&("Shift-L".to_owned(), "Logs".to_owned())),
            "{hh:?}"
        );

        let vv = c.log_viewers();
        assert_eq!(
            vv.scopes.get("pods").map(|v| v.program.clone()),
            Some(Err("log viewer \"nope\" not found in PATH".to_owned())),
            "introuvable : le navigateur affichera l'erreur puis la vue native"
        );
        let dp = vv.scopes.get("deployments").expect("repli all");
        assert!(
            dp.program.as_ref().is_ok_and(|p| p.ends_with("/fakestern")),
            "{dp:?}"
        );
        assert_eq!(vv.env.0.get("CONTEXT").map(String::as_str), Some("prod"));

        let cmd = k9s_tui::views::TermCommand {
            program: dp.program.clone().expect("trouvé"),
            args: vec!["prod".to_owned(), "web".to_owned()],
            viewer: "fakestern".to_owned(),
            target: "default/web".to_owned(),
            ..k9s_tui::views::TermCommand::default()
        };
        c.on_cmd(&mut st, Cmd::ExternalLogs(Box::new(cmd)));
        assert_eq!(crumbs(&st), ["Pod", k9s_tui::views::TERM_NAME]);
        assert_eq!(top(&st), "logs <fakestern> default/web");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let screen = |st: &AppState| {
            let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 60, 5));
            st.stack
                .top()
                .expect("vue")
                .render(buf.area, &mut buf, &k9s_tui::Theme::stock());
            (0..5)
                .flat_map(|y| (0..60).map(move |x| (x, y)))
                .map(|p| buf[p].symbol().to_owned())
                .collect::<String>()
        };
        while !screen(&st).contains("xterm-256color bar prod web")
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            screen(&st).contains("xterm-256color bar prod web"),
            "TERM remplacé, env de la session : {}",
            screen(&st)
        );
        key(&mut c, &mut st, Key::Enter);
        while st.stack.len() > 1 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            update(&mut st, Msg::Tick(std::time::Instant::now()));
        }
        assert_eq!(crumbs(&st), ["Pod"], "dépilée à la fin de l'outil");
        assert_eq!(
            st.flash().message(),
            Some((
                FlashLevel::Err,
                "Log viewer fakestern failed: exit status 3"
            ))
        );
    }

    #[test]
    fn visionneuse_absente_ou_config_invalide() {
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        assert!(
            !hints(&st).iter().any(|(k, _)| k == "Shift-L"),
            "sans fichier : rien"
        );

        let mut c = controller("v1/pods");
        c.session.k9s_rs = Some("logViewer:\n  pod:\n    command: stern\n".to_owned());
        let mut st = AppState::default();
        c.start(&mut st, true);
        let hh = hints(&st);
        assert!(hh.contains(&("l".to_owned(), "Logs".to_owned())), "{hh:?}");
        assert!(!hh.iter().any(|(k, _)| k == "Shift-L"), "{hh:?}");
        let (level, msg) = st.flash().message().expect("flash");
        assert_eq!(level, FlashLevel::Err);
        assert!(
            msg.starts_with("k9s-rs.yaml: unknown key \"pod\" in logViewer"),
            "{msg}"
        );

        // Programme introuvable au lancement : flash, pas de vue.
        let mut c = controller("v1/pods");
        let mut st = AppState::default();
        c.start(&mut st, true);
        let cmd = k9s_tui::views::TermCommand {
            program: "/nowhere/stern".to_owned(),
            viewer: "stern".to_owned(),
            ..k9s_tui::views::TermCommand::default()
        };
        c.on_cmd(&mut st, Cmd::ExternalLogs(Box::new(cmd)));
        assert_eq!(crumbs(&st), ["Pod"]);
        assert!(
            st.flash()
                .message()
                .is_some_and(|(l, m)| l == FlashLevel::Err && m.starts_with("stern: ")),
            "{:?}",
            st.flash().message()
        );
    }
}
