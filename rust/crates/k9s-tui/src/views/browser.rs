//! Le navigateur générique d'une ressource (`internal/view/browser.go`, `view/table.go`,
//! `model/table.go`) : lit sa [`DataSource`] au rythme du rafraîchissement, rend les lignes
//! (pods et deployments en typé, le reste par la Table côté serveur), et réagit aux touches.
//!
//! Portés : tri (Shift-N/A/S/P/O, Shift-Gauche/Droite), colonnes larges (Ctrl-W), fautes
//! (Ctrl-Z), rechargement (Ctrl-R), filtre `/` (regex, `!`, `-f`, `-l`), Échap/`q`, Entrée
//! ([`enter`] : conteneurs d'un pod, pods d'un workload, d'un service ou d'un nœud, jobs d'un
//! cronjob, ressources d'une CRD, describe ailleurs), Entrée dans la vue des alias, `w`
//! (namespace de la ligne), favoris `0`-`9`, vues des namespaces et des contextes ([`nsctx`]).
//!
//! La vue des conteneurs d'un pod (`view/container.go`) est un navigateur de `containers` : ses
//! lignes viennent du pod, relu dans le cache des pods à chaque rafraîchissement. Entrée, `l` et
//! `p` y ouvrent les logs du conteneur. Shell (`s`), attach (`a`) et port-forward (`f`, `F`) :
//! phase 3.
//!
//! YAML (`y`), describe (`d`), suppression (Ctrl-D, avec le dialogue de k9s) et Ctrl-K sur les
//! pods (`killCmd`). En lecture seule, les actions dangereuses disparaissent (`ClearDanger`).
//!
//! Marques (`select_table.go:131-215`) : Espace, Ctrl-Espace, Ctrl-\\ ; Ctrl-D et Ctrl-K
//! agissent sur les objets marqués, ou sur celui du curseur s'il n'y en a pas.
//!
//! Logs (`l`, `p`, `LogsExtender`) : pods, deployments, statefulsets, daemonsets, jobs et
//! services (les pods du sélecteur), conteneurs. Avec une visionneuse externe dans
//! `k9s-rs.yaml` ([`viewer`], ADR-039), `l` l'ouvre dans un panneau terminal et Shift-L ouvre
//! la vue native.
//!
//! Edit (`e`, `editCmd`) : `kubectl edit`, lancé au premier plan par le contrôleur.
//!
//! Copie (`c` : noms, `n` : namespaces) des objets marqués ou du curseur, par le contrôleur.
//!
//! Sauts ([`jump`]) : Shift-J vers le propriétaire, sauts personnalisés de `jumps.yaml` avant
//! Entrée ; la vue d'un propriétaire ne montre que lui (`SetInstance`).
//!
//! Non portés (tickets suivants) : sauvegarde (Ctrl-S), plugins et hotkeys.

mod enter;
mod jump;
mod nsctx;
mod viewer;

pub use jump::{Jump, OwnerJump, apply_template, target_namespace};
pub use nsctx::{CONTEXTS_NAME, context_header};
pub use viewer::{ExternalViewer, LogViewers, log_scope};

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use k9s_cmd::labels::Selector;
use k9s_config::jumps::CustomJumps;
use k9s_kube::{
    CLUSTER_SCOPE, Gvr, NOT_NAMESPACED, cleanse_namespace, is_all_namespaces, is_cluster_scoped,
    is_cluster_wide, known, namespaced, print_namespace,
};
use k9s_render::{
    ContainerRenderer, DeploymentRenderer, Header, PodContainers, PodRenderer, PodWithMetrics, Row,
    TableRenderer, extract_label_selector, is_label_selector,
};
use kube::core::DynamicObject;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::details::{DetailKind, DetailRequest};
use super::dialog::{DeleteDialog, DeleteRequest, delete_message};
use super::ns::NsState;
use super::source::{DataSource, Fetch, Fetched, Payload, Query};
use super::table::{Colorer, TableView, Title, title_filter};
use crate::action::{ActionOpts, KeyAction, KeyActions, MenuHint};
use crate::app::{ALIASES_NAME, Cmd};
use crate::flash::FlashLevel;
use crate::key::Key;
use crate::theme::Theme;
use crate::view::{Effect, KeyOutcome, View};
use enter::Enter;

/// Ce que partagent tous les navigateurs d'une session.
pub struct BrowserEnv {
    /// La source de données.
    pub source: Rc<dyn DataSource>,
    /// Période de rafraîchissement (`RefreshDuration`).
    pub refresh: Duration,
    /// Ressources GPU connues, pour le rendu des pods.
    pub gpu_vendors: Vec<String>,
    /// L'heure murale, pour les âges (injectée en test).
    pub clock: Rc<dyn Fn() -> Timestamp>,
    /// Namespace actif et favoris, tenus à jour par le contrôleur ([`NsState`]).
    pub namespaces: RefCell<NsState>,
    /// Lecture seule (`Config.IsReadOnly`), tenue à jour par le contrôleur.
    pub read_only: Cell<bool>,
}

impl std::fmt::Debug for BrowserEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserEnv")
            .field("refresh", &self.refresh)
            .finish_non_exhaustive()
    }
}

/// Ce qu'une commande demande d'afficher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// La ressource.
    pub gvr: Gvr,
    /// `meta.Kind` : nom de la vue dans le fil d'Ariane.
    pub kind: String,
    /// Ressource namespacée.
    pub namespaced: bool,
    /// Namespace demandé (`all` ou vide pour tous).
    pub ns: String,
    /// Texte initial du filtre `/`.
    pub filter: String,
    /// Sélecteur de labels initial.
    pub labels: Option<Selector>,
    /// Objet parent (`KeyPath`) : le deployment de ses pods, le pod de ses conteneurs, le
    /// cronjob de ses jobs, le nœud de ses pods.
    pub path: Option<String>,
    /// Sélecteur de champs (`KeyFields`) : `spec.nodeName=<nœud>` pour les pods d'un nœud.
    pub fields: Option<String>,
    /// Verbes de la discovery (`meta.Verbs`) ; `None` : inconnus, tout est permis.
    pub verbs: Option<Vec<String>>,
    /// Pseudo-ressource de k9s (`IsK9sMeta`) : ni YAML ni describe.
    pub k9s_meta: bool,
    /// `SetInstance` : la seule ligne montrée (`ns/nom`), le propriétaire d'un Shift-J.
    pub instance: Option<String>,
}

impl Spec {
    /// Une ressource dans un namespace, sans filtre.
    #[must_use]
    pub fn new(gvr: Gvr, kind: &str, namespaced: bool, ns: &str) -> Self {
        Self {
            gvr,
            kind: kind.to_owned(),
            namespaced,
            ns: ns.to_owned(),
            filter: String::new(),
            labels: None,
            path: None,
            fields: None,
            verbs: None,
            k9s_meta: false,
            instance: None,
        }
    }
}

/// Les actions clavier du navigateur.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Act {
    Reset,
    Enter,
    Refresh,
    Help,
    ToggleFaults,
    ToggleWide,
    Sort(&'static str),
    SortSelected,
    Warp,
    /// `u` sur un namespace (`useNsCmd`).
    UseNs,
    /// Touche `0`-`9` d'un namespace favori (`switchNamespaceCmd`).
    FavNs(String),
    /// `l` / `p` : logs, précédents si vrai (`LogsExtender`) ; Shift-L avec une visionneuse.
    Logs(bool),
    /// `l` avec une visionneuse de logs externe (ADR-039).
    ExternalLogs,
    /// `y` (`viewCmd`), `d` (`describeCmd`).
    Details(DetailKind),
    /// Ctrl-D (`deleteCmd`).
    Delete,
    /// `e` (`editCmd`).
    Edit,
    /// `c` (`cpCmd`) : les noms ; `n` (`cpNsCmd`) : les namespaces.
    Copy(bool),
    /// Ctrl-K sur un pod (`killCmd`).
    Kill,
    /// Espace (`markCmd`).
    Mark,
    /// Ctrl-Espace (`markSpanCmd`).
    MarkRange,
    /// Ctrl-\\ (`clearMarksCmd`).
    ClearMarks,
    /// Shift-J (`ownerCmd`).
    JumpOwner,
}

/// D'où viennent les lignes.
enum Origin {
    /// De la source, à chaque rafraîchissement.
    Live,
    /// Lignes fixes (vue des alias).
    Static,
}

/// Le navigateur.
pub struct Browser {
    spec: Spec,
    env: Rc<BrowserEnv>,
    origin: Origin,
    table: TableView,
    actions: KeyActions<Act>,
    enter: Enter,
    next_refresh: Option<Instant>,
    pending: bool,
    first_view: bool,
    drawn: bool,
    objects: Vec<Arc<DynamicObject>>,
    pod_renderer: PodRenderer,
    co_renderer: ContainerRenderer,
    table_renderer: TableRenderer,
    /// Lecture d'objet en attente ([`DataSource::get`]) : Entrée, saut ou Shift-J.
    pending_enter: Option<(jump::Need, String)>,
    /// Les sauts personnalisés (`CustomJumps`), donnés par le contrôleur, hérités des vues
    /// filles.
    jumps: Rc<CustomJumps>,
    /// Le dernier [`NsState`] appliqué (touches des favoris, marques des namespaces).
    ns_seen: Option<NsState>,
    /// La lecture seule appliquée aux actions (`refreshActions`).
    ro_seen: Option<bool>,
    /// Les visionneuses de logs externes (`k9s-rs.yaml`), données par le contrôleur.
    viewers: Rc<viewer::LogViewers>,
}

impl std::fmt::Debug for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser")
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

fn shared(desc: &str, a: Act) -> KeyAction<Act> {
    KeyAction::shared(desc, a, false)
}

fn hidden(desc: &str, a: Act) -> KeyAction<Act> {
    KeyAction::new(desc, a, false)
}

/// Les actions d'un navigateur (`Table.bindKeys`, `Browser.bindKeys`, `refreshActions`).
fn browser_actions(namespaced: bool, path: bool) -> KeyActions<Act> {
    let mut aa: KeyActions<Act> = [
        (Key::Char('?'), KeyAction::new("Help", Act::Help, true)),
        (Key::Ctrl('z'), hidden("Toggle Faults", Act::ToggleFaults)),
        (Key::Ctrl('w'), hidden("Toggle Wide", Act::ToggleWide)),
        (Key::Char('N'), hidden("Sort Name", Act::Sort("NAME"))),
        (Key::Char('A'), hidden("Sort Age", Act::Sort("AGE"))),
        (Key::Char('S'), hidden("Sort Status", Act::Sort("STATUS"))),
        (
            Key::Char('O'),
            hidden("Sort Selected Column", Act::SortSelected),
        ),
        (Key::Char(' '), shared("Mark", Act::Mark)),
        (Key::Ctrl(' '), shared("Mark Range", Act::MarkRange)),
        (Key::Ctrl('\\'), shared("Marks Clear", Act::ClearMarks)),
        (Key::Esc, shared("Filter Reset", Act::Reset)),
        (Key::Char('q'), shared("Filter Reset", Act::Reset)),
        (Key::Enter, hidden("View", Act::Enter)),
        (Key::Char('c'), hidden("Copy", Act::Copy(false))),
        (Key::Ctrl('r'), hidden("Refresh", Act::Refresh)),
    ]
    .into_iter()
    .collect();
    if namespaced && !path {
        aa.add(
            Key::Char('n'),
            KeyAction::new("Copy Namespace", Act::Copy(true), false),
        );
        aa.add(
            Key::Char('w'),
            KeyAction::new("Warp To Namespace", Act::Warp, true),
        );
    }
    aa
}

/// `metav1.LabelSelectorAsSelector` : le sélecteur d'un deployment en texte apimachinery.
/// Un sélecteur vide accepte tout.
#[must_use]
pub fn label_selector_string(sel: &LabelSelector) -> String {
    let mut parts: Vec<String> = sel
        .match_labels
        .iter()
        .flatten()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    for e in sel.match_expressions.iter().flatten() {
        let vv = e.values.clone().unwrap_or_default().join(",");
        parts.push(match e.operator.as_str() {
            "In" => format!("{} in ({vv})", e.key),
            "NotIn" => format!("{} notin ({vv})", e.key),
            "Exists" => e.key.clone(),
            _ => format!("!{}", e.key),
        });
    }
    parts.join(",")
}

impl Browser {
    /// `NewBrowser` + `Init` : le namespace est nettoyé (`all` devient vide), et vaut `-` pour
    /// une ressource sans namespace.
    #[must_use]
    pub fn new(spec: Spec, env: Rc<BrowserEnv>) -> Self {
        let mut ns = cleanse_namespace(&spec.ns).to_owned();
        if !spec.namespaced {
            CLUSTER_SCOPE.clone_into(&mut ns);
        }
        let colorer = if spec.gvr.is(known::POD) {
            Colorer::Pod
        } else if spec.gvr.is(known::CO) {
            Colorer::Container
        } else {
            Colorer::Default
        };
        let enter = Enter::for_gvr(&spec.gvr);
        let mut table = TableView::new(spec.gvr.clone(), &ns, colorer);
        if spec.gvr.is(known::CO) {
            table.set_sort_col("IDX", true);
        }
        table.set_has_metrics(env.source.has_metrics());
        table.set_filter(&spec.filter);
        let pod_renderer = PodRenderer::new(env.gpu_vendors.clone());
        let co_renderer = ContainerRenderer::new(env.gpu_vendors.clone());
        let mut actions = browser_actions(spec.namespaced, spec.path.is_some());
        if jump::has_owner_jump(&spec.gvr, spec.k9s_meta) {
            actions.add(
                Key::Char('J'),
                KeyAction::new("Jump Owner", Act::JumpOwner, true),
            );
        }
        let mut b = Self {
            spec,
            env,
            origin: Origin::Live,
            table,
            actions,
            enter,
            next_refresh: None,
            pending: false,
            first_view: true,
            drawn: false,
            objects: Vec::new(),
            pod_renderer,
            co_renderer,
            table_renderer: TableRenderer::new(),
            pending_enter: None,
            jumps: Rc::default(),
            ns_seen: None,
            ro_seen: None,
            viewers: Rc::default(),
        };
        b.bind_logs();
        b.sync_actions();
        b.update_ns_sort_key();
        if b.spec.gvr.is(known::NS) {
            b.init_ns_view();
        }
        b
    }

    /// Les sauts personnalisés de la vue (`RefreshCustomJumps`).
    #[must_use]
    pub fn with_jumps(mut self, jumps: Rc<CustomJumps>) -> Self {
        self.jumps = jumps;
        self
    }

    /// Une vue fille : même environnement, mêmes sauts, mêmes visionneuses.
    fn child(&self, spec: Spec) -> Self {
        Self::new(spec, Rc::clone(&self.env))
            .with_jumps(Rc::clone(&self.jumps))
            .with_log_viewers(Rc::clone(&self.viewers))
    }

    /// La vue des alias (`view.Alias`) : une ligne par ressource, ses alias triés.
    #[must_use]
    pub fn aliases(header: Header, rows: Vec<Row>, filter: &str, env: Rc<BrowserEnv>) -> Self {
        let mut spec = Spec::new(Gvr::new(known::ALI), ALIASES_NAME, false, NOT_NAMESPACED);
        filter.clone_into(&mut spec.filter);
        spec.k9s_meta = true;
        let mut b = Self::new(spec, env);
        b.origin = Origin::Static;
        b.enter = Enter::Goto;
        b.table.data_mut().set_header(NOT_NAMESPACED, header);
        b.table.data_mut().update(rows);
        b.table.refresh();
        b.table.select_first();
        b.actions.delete(&[
            Key::Char('A'),
            Key::Char('N'),
            Key::Char('S'),
            Key::Ctrl('s'),
            Key::Ctrl(' '),
            Key::Char(' '),
            Key::Ctrl('w'),
            Key::Ctrl('l'),
            Key::Char('w'),
        ]);
        b.actions.bulk([
            (Key::Enter, KeyAction::new("Goto", Act::Enter, true)),
            (
                Key::Char('R'),
                hidden("Sort Resource", Act::Sort("RESOURCE")),
            ),
            (Key::Char('C'), hidden("Sort Command", Act::Sort("COMMAND"))),
            (
                Key::Char('A'),
                hidden("Sort ApiGroup", Act::Sort("API-GROUP")),
            ),
        ]);
        b.drawn = true;
        b
    }

    /// Ce que la vue affiche.
    #[must_use]
    pub const fn spec(&self) -> &Spec {
        &self.spec
    }

    /// Le tableau.
    #[must_use]
    pub const fn table(&self) -> &TableView {
        &self.table
    }

    /// La requête courante (`model.Table.list`). La vue des conteneurs lit les pods du
    /// namespace de son pod, sans sélecteur (`Container.List` les ignore).
    #[must_use]
    pub fn query(&self) -> Query {
        let mut ns = cleanse_namespace(self.table.namespace()).to_owned();
        if is_cluster_scoped(&ns) {
            ns.clear();
        }
        if self.spec.gvr.is(known::CO) {
            return Query {
                gvr: Gvr::new(known::POD),
                ns,
                labels: None,
                fields: None,
            };
        }
        Query {
            gvr: self.spec.gvr.clone(),
            ns,
            labels: self.spec.labels.clone(),
            fields: self.spec.fields.clone(),
        }
    }

    /// Le titre (`styleTitle`).
    #[must_use]
    pub fn title_parts(&self) -> Title {
        let mut ns = self.table.namespace().to_owned();
        if is_cluster_wide(&ns) || ns == NOT_NAMESPACED {
            "all".clone_into(&mut ns);
        }
        if let Some(path) = &self.spec.path {
            let (cns, n) = namespaced(path);
            ns = if cns == CLUSTER_SCOPE {
                n.to_owned()
            } else {
                path.clone()
            };
        }
        let labels = self.spec.labels.as_ref().map(ToString::to_string);
        Title {
            resource: self.spec.gvr.r().to_owned(),
            ns: (ns != CLUSTER_SCOPE).then_some(ns),
            count: self.table.row_count(),
            filter: title_filter(self.table.filter(), labels.as_deref()),
        }
    }

    /// `doUpdate` : Shift-P trie par namespace seulement en vue « tous les namespaces ».
    fn update_ns_sort_key(&mut self) {
        if is_all_namespaces(self.table.namespace()) {
            self.actions.add(
                Key::Char('P'),
                hidden("Sort Namespace", Act::Sort("NAMESPACE")),
            );
        } else {
            self.actions.delete(&[Key::Char('P')]);
        }
    }

    /// `refresh` : relit les données au prochain tick.
    fn restart(&mut self) {
        self.next_refresh = None;
    }

    /// Applique une réponse de la source (`reconcile`, puis `TableDataChanged` ou
    /// `TableNoData`) et renvoie les flashs à afficher.
    fn apply(&mut self, f: Fetched) -> Vec<Effect> {
        let mut fx = Vec::new();
        let gvr = self.spec.gvr.clone();
        let now = (self.env.clock)();
        let res = match f.payload {
            Payload::Objects(mut oo) => {
                if let Some(path) = &self.spec.instance {
                    let (ns, name) = namespaced(path);
                    oo.retain(|o| {
                        o.metadata.name.as_deref() == Some(name)
                            && o.metadata.namespace.as_deref().unwrap_or_default()
                                == ns.trim_start_matches('-')
                    });
                }
                self.objects = oo;
                if gvr.is(known::POD) {
                    let inputs = self
                        .objects
                        .iter()
                        .map(|o| PodWithMetrics { raw: o, mx: None });
                    self.table
                        .data_mut()
                        .render(&self.pod_renderer, inputs, now)
                } else if gvr.is(known::DP) {
                    let inputs = self.objects.iter().map(AsRef::as_ref);
                    self.table
                        .data_mut()
                        .render(&DeploymentRenderer, inputs, now)
                } else if gvr.is(known::CO) {
                    match self.render_containers(now, f.synced) {
                        Ok(r) => r,
                        Err(e) => return vec![Effect::Flash(FlashLevel::Err, e)],
                    }
                } else if let Some(n) = k9s_render::NativeRenderer::for_gvr(&gvr) {
                    let inputs = self.objects.iter().map(AsRef::as_ref);
                    self.table.data_mut().render(&n, inputs, now)
                } else {
                    Err(k9s_render::Error::NoData(gvr.to_string()))
                }
            }
            Payload::Table(mut t) => {
                if gvr.is(known::JOB)
                    && let Some(path) = &self.spec.path
                {
                    retain_owned(&mut t, namespaced(path).1);
                }
                if let Some(path) = &self.spec.instance {
                    retain_instance(&mut t, path);
                }
                self.table.data_mut().render_table(
                    &mut self.table_renderer,
                    &t,
                    self.spec.namespaced,
                )
            }
        };
        if let Err(e) = res {
            fx.push(Effect::Flash(FlashLevel::Err, e.to_string()));
        }
        self.table.set_has_metrics(self.env.source.has_metrics());
        self.table.refresh();
        self.update_ns_sort_key();

        let ns = print_namespace(self.table.namespace()).to_owned();
        if let (Some(e), true) = (&f.error, f.synced) {
            fx.push(Effect::Flash(
                FlashLevel::Err,
                format!("Watcher failed for {gvr} -- {e}"),
            ));
        }
        if self.table.data().is_empty() {
            if self.first_view || self.table.data().header_count() == 0 {
                self.first_view = false;
                if let (Some(e), false) = (&f.error, f.synced) {
                    fx.push(Effect::Flash(
                        FlashLevel::Warn,
                        format!("Unable to sync {gvr}: {e}"),
                    ));
                }
                return fx;
            }
            if !f.synced {
                fx.push(match &f.error {
                    Some(e) => {
                        Effect::Flash(FlashLevel::Warn, format!("Unable to sync {gvr}: {e}"))
                    }
                    None => Effect::Flash(
                        FlashLevel::Info,
                        format!("Synchronizing {gvr} in {ns:?} namespace..."),
                    ),
                });
                return fx;
            }
            if !self.drawn {
                fx.push(Effect::Flash(
                    FlashLevel::Warn,
                    format!("No resources found for {gvr} in {ns:?} namespace"),
                ));
            }
        } else if !self.drawn {
            let msg = if is_cluster_scoped(self.table.namespace()) {
                format!("Viewing {gvr}...")
            } else {
                format!("Viewing {gvr} in namespace {ns}")
            };
            fx.push(Effect::Flash(FlashLevel::Info, msg));
        }
        self.drawn = true;
        fx
    }

    /// `Container.List` : les lignes des conteneurs du pod `spec.path`, pris dans `objects`. Pod
    /// absent d'un cache pas encore synchronisé : rien à rendre, on attend le tick suivant.
    fn render_containers(
        &mut self,
        now: Timestamp,
        synced: bool,
    ) -> Result<k9s_render::Result<()>, String> {
        let path = self.spec.path.clone().unwrap_or_default();
        let Some(pod) = self.cached(&path) else {
            if !synced {
                return Ok(Ok(()));
            }
            let name = namespaced(&path).1;
            return Err(format!(
                "failed to locate pod {path:?}: pods {name:?} not found"
            ));
        };
        let pc = PodContainers::from_pod(&pod).map_err(|e| e.to_string())?;
        Ok(self
            .table
            .data_mut()
            .render(&self.co_renderer, pc.rows(None), now))
    }

    /// `LogsExtender.logsCmd` : les logs de l'objet sélectionné (pod, pods d'un deployment, ou
    /// conteneur du pod de la vue).
    fn logs(&mut self, prev: bool) -> Vec<Effect> {
        let Some(sel) = self.table.selected_item() else {
            return Vec::new();
        };
        let co = self.spec.gvr.is(known::CO);
        if !co && !self.spec.gvr.is(known::POD) {
            let path = sel.to_owned();
            self.pending_enter = None;
            return self.workload_logs(&path, prev);
        }
        let path = if co {
            self.spec.path.as_deref().unwrap_or_default()
        } else {
            sel
        };
        let Some(o) = self.cached(path) else {
            let (r, name) = if co {
                (known::POD, namespaced(path).1)
            } else {
                (self.spec.gvr.r(), namespaced(path).1)
            };
            return vec![Effect::Flash(
                FlashLevel::Err,
                format!("{} {name:?} not found", Gvr::new(r).r()),
            )];
        };
        let req = if co {
            super::logs::LogRequest::for_container(path, &o, sel, prev)
        } else {
            super::logs::LogRequest::for_pod(path, &o, prev)
        };
        vec![Effect::Cmd(Cmd::Logs(Box::new(req)))]
    }

    /// `l` / `p` sur un deployment, statefulset, daemonset, job ou service : l'objet entier
    /// (cache du rendu typé ou source, reprise au tick), puis les pods de son sélecteur.
    pub(super) fn workload_logs(&mut self, path: &str, prev: bool) -> Vec<Effect> {
        let o = match self.object(jump::Need::Logs(prev), path) {
            Ok(o) => o,
            Err(e) if e.is_empty() => return Vec::new(),
            Err(e) => return vec![Effect::Flash(FlashLevel::Err, e)],
        };
        match super::logs::LogRequest::for_workload(&self.spec.gvr, path, &o, prev) {
            Ok(r) => vec![Effect::Cmd(Cmd::Logs(Box::new(r)))],
            Err(e) => vec![Effect::Flash(FlashLevel::Err, e)],
        }
    }

    /// `refreshActions` : YAML et describe hors pseudo-ressources de k9s ; suppression si les
    /// verbes le permettent et Ctrl-K sur les pods, sauf en lecture seule où toute action
    /// dangereuse disparaît. Ne fait rien si la lecture seule n'a pas changé.
    pub(super) fn sync_actions(&mut self) {
        let ro = self.env.read_only.get();
        if self.ro_seen == Some(ro) {
            return;
        }
        self.ro_seen = Some(ro);
        if !self.spec.k9s_meta {
            self.actions.bulk([
                (
                    Key::Char('y'),
                    KeyAction::new("YAML", Act::Details(DetailKind::Yaml), true),
                ),
                (
                    Key::Char('d'),
                    KeyAction::new("Describe", Act::Details(DetailKind::Describe), true),
                ),
            ]);
        }
        if ro {
            self.actions.clear_danger();
            return;
        }
        let danger = |d: &str, a| {
            let opts = ActionOpts {
                visible: true,
                dangerous: true,
                ..ActionOpts::default()
            };
            KeyAction::with_opts(d, a, opts)
        };
        // `browser.go:667` : `e` si les verbes permettent `patch` ou `update`.
        if !self.spec.k9s_meta && k9s_kube::can(self.spec.verbs.as_deref(), "edit") {
            self.actions.add(Key::Char('e'), danger("Edit", Act::Edit));
        }
        if !self.spec.k9s_meta && k9s_kube::can(self.spec.verbs.as_deref(), "delete") {
            self.actions
                .add(Key::Ctrl('d'), danger("Delete", Act::Delete));
        }
        if self.spec.gvr.is(known::POD) {
            self.actions.add(Key::Ctrl('k'), danger("Kill", Act::Kill));
        }
    }

    /// `viewCmd` / `describeCmd` : la vue YAML ou describe de la ligne sélectionnée.
    fn details(&self, kind: DetailKind) -> Vec<Effect> {
        let Some(path) = self.table.selected_item() else {
            return Vec::new();
        };
        let req = DetailRequest {
            kind,
            gvr: self.spec.gvr.clone(),
            path: path.to_owned(),
            kind_name: self.spec.kind.clone(),
            managed: false,
        };
        vec![Effect::Cmd(Cmd::Details(Box::new(req)))]
    }

    /// `deleteCmd` (`browser.go:493`) : le dialogue de confirmation, sur les objets marqués ou
    /// celui du curseur ; `killCmd` (`pod.go:188`) : tout de suite, `NowGrace` (1 s).
    fn delete(&self, kill: bool) -> Vec<Effect> {
        let paths = self.table.selected_items();
        if paths.is_empty() {
            return Vec::new();
        }
        if kill {
            let req = DeleteRequest {
                gvr: self.spec.gvr.clone(),
                paths,
                propagation: None,
                grace: Some(1),
                kill: true,
            };
            return req.effects();
        }
        let msg = delete_message(&self.spec.gvr, &paths, self.table.hidden_marks(&paths));
        vec![Effect::Dialog(Box::new(DeleteDialog::with_message(
            self.spec.gvr.clone(),
            paths,
            msg,
        )))]
    }

    /// `cpCmd` / `cpNsCmd` (`view/table.go:257,284`) : les noms (ou namespaces) des objets
    /// marqués, ou de celui du curseur, un par ligne.
    fn copy(&self, ns: bool) -> Vec<Effect> {
        let paths = self.table.selected_items();
        if paths.is_empty() {
            return Vec::new();
        }
        let parts: Vec<&str> = paths
            .iter()
            .map(|p| {
                let (n, name) = namespaced(p);
                if ns { n } else { name }
            })
            .collect();
        let (one, many) = if ns {
            ("Resource namespace", "resource namespaces")
        } else {
            ("Resource name", "resource names")
        };
        let msg = match parts.len() {
            1 => format!("{one} copied to clipboard..."),
            n => format!("{n} {many} copied to clipboard..."),
        };
        vec![Effect::Cmd(Cmd::Copy(parts.join("\n"), msg))]
    }

    /// `resetCmd` : un filtre posé est d'abord effacé (et la liste relue si c'était un
    /// sélecteur) ; sans filtre, retour à la vue précédente.
    fn reset(&mut self) -> Vec<Effect> {
        if self.table.filter().is_empty() && self.spec.labels.is_none() {
            return vec![Effect::Pop];
        }
        self.table.set_filter("");
        if self.spec.labels.take().is_some() {
            self.restart();
        }
        Vec::new()
    }

    fn act(&mut self, a: Act) -> Vec<Effect> {
        match a {
            Act::Reset => return self.reset(),
            Act::Enter => return self.enter(),
            Act::Refresh => {
                self.restart();
                return vec![Effect::Flash(FlashLevel::Info, "Refreshing...".to_owned())];
            }
            Act::Help => {}
            Act::ToggleFaults => self.table.toggle_toast(),
            Act::ToggleWide => self.table.toggle_wide(),
            Act::Sort(col) => self.table.sort_by(col, true),
            Act::SortSelected => self.table.sort_selected_column(),
            Act::Warp => {
                if let Some(path) = self.table.selected_item() {
                    let (ns, _) = namespaced(path);
                    let line = format!("{} {ns}", self.spec.gvr);
                    return vec![Effect::Cmd(Cmd::Command(line))];
                }
            }
            Act::UseNs => return self.use_ns(),
            Act::FavNs(ns) => return self.fav_ns(&ns),
            Act::Logs(prev) => return self.logs(prev),
            Act::ExternalLogs => return self.external_logs(),
            Act::Details(kind) => return self.details(kind),
            Act::Delete => return self.delete(false),
            Act::Kill => return self.delete(true),
            Act::Edit => {
                if let Some(path) = self.table.selected_item() {
                    let edit = Cmd::Edit(self.spec.gvr.clone(), path.to_owned());
                    return vec![Effect::Cmd(edit)];
                }
            }
            Act::Copy(ns) => return self.copy(ns),
            Act::Mark => self.table.toggle_mark(),
            Act::MarkRange => self.table.span_mark(),
            Act::ClearMarks => self.table.clear_marks(),
            Act::JumpOwner => {
                if let Some(path) = self.table.selected_item().map(str::to_owned) {
                    self.pending_enter = None;
                    return self.jump_owner(&path);
                }
            }
        }
        Vec::new()
    }

    /// Les touches de tview pour se déplacer dans le tableau.
    fn navigate(&mut self, key: Key) -> bool {
        match key {
            Key::Up | Key::Char('k') => self.table.up(1),
            Key::Down | Key::Char('j') => self.table.down(1),
            Key::PgUp | Key::Ctrl('b') => self.table.page_up(),
            Key::PgDn | Key::Ctrl('f') => self.table.page_down(),
            Key::Home | Key::Char('g') => self.table.select_first(),
            Key::End | Key::Char('G') => self.table.bottom(),
            Key::ShiftLeft => self.table.move_selected_column(false),
            Key::ShiftRight => self.table.move_selected_column(true),
            _ => return false,
        }
        true
    }
}

impl View for Browser {
    fn name(&self) -> &str {
        &self.spec.kind
    }

    fn title(&self) -> String {
        self.title_parts().text()
    }

    fn hints(&self) -> Vec<MenuHint> {
        self.actions.hints()
    }

    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let title = self.title_parts().line(theme);
        self.table.render(area, buf, theme, title);
    }

    fn handle_key(&mut self, key: Key) -> KeyOutcome {
        if matches!(key, Key::ShiftLeft | Key::ShiftRight) {
            self.navigate(key);
            return KeyOutcome::handled();
        }
        if let Some(a) = self.actions.get(key).map(|a| a.action.clone()) {
            return KeyOutcome::Handled(self.act(a));
        }
        if self.navigate(key) {
            return KeyOutcome::handled();
        }
        KeyOutcome::Ignored
    }

    fn filterable(&self) -> bool {
        true
    }

    fn selected_items(&self) -> Vec<String> {
        self.table.selected_items()
    }

    fn delete_marks(&mut self, paths: &[String]) {
        for p in paths {
            self.table.delete_mark(p);
        }
    }

    /// Le filtre change à chaque frappe ; un sélecteur de labels valide part dans la requête
    /// (`BufferCompleted` en Go ne le fait qu'à la validation).
    fn set_filter(&mut self, filter: &str) {
        self.table.set_filter(filter);
        if matches!(self.origin, Origin::Static) {
            return;
        }
        let labels = if is_label_selector(filter) {
            extract_label_selector(filter).ok()
        } else {
            None
        };
        if labels != self.spec.labels {
            self.spec.labels = labels;
            self.restart();
        }
    }

    fn start(&mut self) {
        self.sync_ns();
        self.restart();
    }

    fn tick(&mut self, now: Instant) -> Vec<Effect> {
        self.sync_ns();
        self.sync_actions();
        if matches!(self.origin, Origin::Static) {
            return Vec::new();
        }
        let entered = self.poll_enter();
        if !entered.is_empty() {
            return entered;
        }
        let due = self.pending || self.next_refresh.is_none_or(|t| now >= t);
        if !due {
            return Vec::new();
        }
        match self.env.source.fetch(&self.query()) {
            Fetch::Pending => {
                self.pending = true;
                Vec::new()
            }
            Fetch::Failed(e) => {
                self.pending = false;
                self.next_refresh = Some(now + self.env.refresh);
                vec![Effect::Flash(FlashLevel::Err, e)]
            }
            Fetch::Ready(f) => {
                self.pending = false;
                self.next_refresh = Some(now + self.env.refresh);
                self.apply(f)
            }
        }
    }
}

/// `SetInstance` : seule reste la ligne de `path` (`model.Table.list` fait un `Get`).
fn retain_instance(t: &mut k9s_kube::Table, path: &str) {
    let (ns, name) = namespaced(path);
    let ns = ns.trim_start_matches('-');
    t.rows.retain(|r| {
        r.object.as_ref().is_some_and(|o| {
            o.metadata.name.as_deref() == Some(name)
                && o.metadata.namespace.as_deref().unwrap_or_default() == ns
        })
    });
}

/// `Job.List` sous un cronjob : seuls restent les jobs dont un propriétaire s'appelle `owner`.
fn retain_owned(t: &mut k9s_kube::Table, owner: &str) {
    t.rows.retain(|r| {
        r.object
            .as_ref()
            .and_then(|o| o.metadata.owner_references.as_ref())
            .is_some_and(|oo| oo.iter().any(|o| o.name == owner))
    });
}
