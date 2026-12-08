//! Namespaces et contextes dans le navigateur : vue des contextes (`view/context.go`,
//! `render/context.go`), vue des namespaces (`view/ns.go`) et touches `0`-`9` des favoris
//! (`Browser.namespaceActions`, `switchNamespaceCmd`).
//!
//! Le navigateur ne change ni de contexte ni de namespace actif lui-même : il le demande au
//! contrôleur par [`Cmd::UseContext`], [`Cmd::UseNamespace`] ou [`Cmd::Push`], et relit
//! l'état des namespaces ([`NsState`]) à chaque tick.

use std::rc::Rc;

use k9s_kube::{
    CLUSTER_SCOPE, Gvr, cleanse_namespace, is_cluster_scoped, known, namespaced, print_namespace,
};
use k9s_render::{Header, HeaderColumn, Row};

use super::{Act, Browser, BrowserEnv, Enter, Origin, Spec};
use crate::action::{KeyAction, favorite_namespace_keys};
use crate::app::Cmd;
use crate::flash::FlashLevel;
use crate::key::Key;
use crate::view::Effect;
use crate::views::table::{Colorer, TableView};

/// Nom de la vue des contextes dans la pile (`Kind` de `contexts`).
pub const CONTEXTS_NAME: &str = "Contexts";

/// `render.Context.Header`.
#[must_use]
pub fn context_header() -> Header {
    Header(
        ["NAME", "CLUSTER", "AUTHINFO", "NAMESPACE"]
            .into_iter()
            .map(HeaderColumn::new)
            .collect(),
    )
}

/// Les touches des favoris : `0` à `9`.
fn digit_keys() -> Vec<Key> {
    ('0'..='9').map(Key::Char).collect()
}

impl Browser {
    /// La vue des contextes (`NewContext`) : une ligne par contexte du kubeconfig (`render.Context`,
    /// `(*)` sur le contexte courant), Entrée change de contexte (`useCtx`). Renommer et
    /// supprimer un contexte (`r`, Ctrl-D) ne sont pas portés : ils écrivent le kubeconfig.
    #[must_use]
    pub fn contexts(rows: Vec<Row>, env: Rc<BrowserEnv>) -> Self {
        let mut spec = Spec::new(Gvr::new(known::CT), CONTEXTS_NAME, false, "");
        spec.k9s_meta = true;
        let mut b = Self::new(spec, env);
        b.origin = Origin::Static;
        b.enter = Enter::UseContext;
        b.table = TableView::new(Gvr::new(known::CT), CLUSTER_SCOPE, Colorer::Context);
        b.table
            .data_mut()
            .set_header(CLUSTER_SCOPE, context_header());
        b.table.data_mut().update(rows);
        b.table.refresh();
        b.table.select_first();
        // `Context.bindKeys` : ni Shift-A, ni marques.
        b.actions
            .delete(&[Key::Char('A'), Key::Ctrl(' '), Key::Char(' ')]);
        b.drawn = true;
        b
    }

    /// `NewNamespace` : Entrée ouvre les pods du namespace, `u` le rend actif, et les lignes
    /// sont décorées (favoris, actif, ligne `all`).
    pub(super) fn init_ns_view(&mut self) {
        self.enter = Enter::SwitchNs;
        self.actions
            .add(Key::Char('u'), KeyAction::new("Use", Act::UseNs, true));
    }

    /// Relit l'état des namespaces : touches des favoris (`refreshActions`) et marques de la vue
    /// des namespaces. Ne fait rien s'il n'a pas changé.
    pub(super) fn sync_ns(&mut self) {
        if matches!(self.origin, Origin::Static) {
            return;
        }
        let cur = self.env.namespaces.borrow().clone();
        if self.ns_seen.as_ref() == Some(&cur) {
            return;
        }
        if self.spec.namespaced && self.spec.path.is_none() {
            self.actions.delete(&digit_keys());
            for (k, ns) in favorite_namespace_keys(cur.can_list_all, &cur.favorites) {
                let a = KeyAction::new(ns.clone(), Act::FavNs(ns), true);
                self.actions.add(k, a);
            }
        }
        if self.spec.gvr.is(known::NS) {
            self.table.set_ns_marks(Some(cur.clone()));
        }
        self.ns_seen = Some(cur);
    }

    /// `Namespace.switchNs` : les pods du namespace, empilés sur la vue des namespaces ; le
    /// namespace devient l'actif au passage (`run` → `switchNS`).
    pub(super) fn switch_ns(path: &str) -> Vec<Effect> {
        let (_, ns) = namespaced(path);
        vec![Effect::Cmd(Cmd::Push(format!("{} {ns}", known::POD)))]
    }

    /// `useNsCmd` : le namespace de la ligne devient l'actif, sauf s'il l'est déjà.
    pub(super) fn use_ns(&self) -> Vec<Effect> {
        let Some(path) = self.table.selected_item() else {
            return Vec::new();
        };
        let (_, ns) = namespaced(path);
        if cleanse_namespace(&self.env.namespaces.borrow().active) == ns {
            return Vec::new();
        }
        vec![Effect::Cmd(Cmd::UseNamespace(ns.to_owned()))]
    }

    /// `switchNamespaceCmd` : la vue passe dans le namespace favori, qui devient l'actif. Le
    /// `CanI` de Go n'est pas refait ici : un refus remonte par l'erreur du watch (ADR-022).
    pub(super) fn fav_ns(&mut self, ns: &str) -> Vec<Effect> {
        let clean = cleanse_namespace(ns).to_owned();
        if self.table.namespace() != clean {
            // `setNamespace` : les marques ne survivent pas au changement de namespace.
            self.table.clear_marks();
            ns.clone_into(&mut self.spec.ns);
            self.table.data_mut().reset(&clean);
            self.objects.clear();
            self.first_view = true;
            self.table.refresh();
            self.update_ns_sort_key();
            self.restart();
        }
        self.table.select_first();
        let gvr = &self.spec.gvr;
        let msg = if is_cluster_scoped(ns) {
            format!("Viewing {gvr}...")
        } else {
            format!("Viewing {gvr} in namespace `{}`...", print_namespace(ns))
        };
        vec![
            Effect::Flash(FlashLevel::Info, msg),
            Effect::Cmd(Cmd::UseNamespace(ns.to_owned())),
        ]
    }
}
