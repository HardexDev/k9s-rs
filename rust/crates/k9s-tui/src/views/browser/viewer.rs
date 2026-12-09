//! Visionneuse de logs externe sur `l` (ADR-039, écart voulu) : si `k9s-rs.yaml` en déclare une
//! pour la portée de la vue (ou `all`), `l` l'ouvre dans un panneau terminal et Shift-L ouvre la
//! vue native ; `p` reste natif. Sans config, rien ne change.
//!
//! Les arguments sont substitués comme ceux des plugins du Go (`defaultEnv`, `k8sEnv` de
//! `view/helpers.go`, `Container.k9sEnv`) : `$NAMESPACE`, `$NAME`, `$COL-<colonne>` de la ligne
//! sélectionnée, `$POD` sur les conteneurs, plus `$CONTEXT`, `$CLUSTER`, `$USER`, `$GROUPS` et
//! `$KUBECONFIG` fournis par le contrôleur.

use std::collections::BTreeMap;
use std::rc::Rc;

use k9s_cmd::Env;
use k9s_kube::{Gvr, known, namespaced};

use super::{Act, Browser};
use crate::action::KeyAction;
use crate::app::Cmd;
use crate::flash::FlashLevel;
use crate::key::Key;
use crate::view::Effect;
use crate::views::term::TermCommand;

/// Les ressources qui ont `l` et `p`, et leur portée dans `logViewer`.
const SCOPES: [(&str, &str); 7] = [
    (known::POD, "pods"),
    (known::CO, "containers"),
    (known::DP, "deployments"),
    (known::STS, "statefulsets"),
    (known::DS, "daemonsets"),
    (known::JOB, "jobs"),
    (known::SVC, "services"),
];

/// La portée `logViewer` d'une ressource qui a des logs, sinon `None`.
#[must_use]
pub fn log_scope(gvr: &Gvr) -> Option<&'static str> {
    SCOPES.iter().find(|(g, _)| gvr.is(g)).map(|(_, s)| *s)
}

/// La visionneuse d'une portée, telle que le contrôleur l'a résolue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalViewer {
    /// La commande telle qu'écrite (`stern`) : menu, titre et messages.
    pub command: String,
    /// Les arguments, variables non substituées.
    pub args: Vec<String>,
    /// Le programme trouvé dans le `PATH` de la session, ou le message d'erreur à afficher.
    pub program: Result<String, String>,
}

/// Les visionneuses de la session, par portée (repli `all` déjà appliqué), et les variables
/// du cluster (`k8sEnv`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogViewers {
    /// Portée (`pods`, `containers`…) → visionneuse.
    pub scopes: BTreeMap<String, ExternalViewer>,
    /// `$CONTEXT`, `$CLUSTER`, `$USER`, `$GROUPS`, `$KUBECONFIG`.
    pub env: Env,
}

impl LogViewers {
    /// La visionneuse de la ressource `gvr`.
    #[must_use]
    pub fn for_gvr(&self, gvr: &Gvr) -> Option<&ExternalViewer> {
        self.scopes.get(log_scope(gvr)?)
    }
}

impl Browser {
    /// Les visionneuses externes de la session (données par le contrôleur, héritées des vues
    /// filles) : `l` et Shift-L en dépendent.
    #[must_use]
    pub fn with_log_viewers(mut self, viewers: Rc<LogViewers>) -> Self {
        self.viewers = viewers;
        self.bind_logs();
        self
    }

    /// `l` et `p` (`LogsExtender`) ; avec une visionneuse externe, `l` l'ouvre et Shift-L
    /// garde la vue native.
    pub(super) fn bind_logs(&mut self) {
        if log_scope(&self.spec.gvr).is_none() {
            return;
        }
        let l = match self.viewers.for_gvr(&self.spec.gvr) {
            Some(v) => {
                self.actions.add(
                    Key::Char('L'),
                    KeyAction::new("Logs", Act::Logs(false), true),
                );
                KeyAction::new(format!("Logs <{}>", v.command), Act::ExternalLogs, true)
            }
            None => {
                self.actions.delete(&[Key::Char('L')]);
                KeyAction::new("Logs", Act::Logs(false), true)
            }
        };
        self.actions.bulk([
            (Key::Char('l'), l),
            (
                Key::Char('p'),
                KeyAction::new("Logs Previous", Act::Logs(true), true),
            ),
        ]);
    }

    /// `defaultEnv` (`helpers.go:110`) de la ligne `path`, plus `Container.k9sEnv`
    /// (`container.go:97`) : sur un conteneur, `$NAME` est le conteneur, `$NAMESPACE` et `$POD`
    /// viennent du pod de la vue.
    fn plugin_env(&self, path: &str) -> Env {
        let mut env = self.viewers.env.clone();
        let (ns, name) = namespaced(path);
        env.0.insert("NAMESPACE".to_owned(), ns.to_owned());
        env.0.insert("NAME".to_owned(), name.to_owned());
        let data = self.table.data();
        if let Some(re) = data.find_row(path) {
            let header = data.header();
            for col in header.column_names(true) {
                if let Some(v) = header
                    .index_of(&col, true)
                    .and_then(|i| re.row.fields.get(i))
                {
                    env.0.insert(format!("COL-{col}"), v.clone());
                }
            }
        }
        if self.spec.gvr.is(known::CO) {
            let (ns, pod) = namespaced(self.spec.path.as_deref().unwrap_or_default());
            env.0.insert("NAMESPACE".to_owned(), ns.to_owned());
            env.0.insert("POD".to_owned(), pod.to_owned());
        }
        env
    }

    /// `l` avec une visionneuse : la commande substituée pour la ligne sélectionnée.
    /// Programme introuvable : flash d'erreur, puis la vue native.
    pub(super) fn external_logs(&mut self) -> Vec<Effect> {
        let viewers = Rc::clone(&self.viewers);
        let Some(v) = viewers.for_gvr(&self.spec.gvr) else {
            return self.logs(false);
        };
        let program = match &v.program {
            Ok(p) => p.clone(),
            Err(e) => {
                let mut fx = vec![Effect::Flash(FlashLevel::Err, e.clone())];
                fx.extend(self.logs(false));
                return fx;
            }
        };
        let Some(sel) = self.table.selected_item().map(str::to_owned) else {
            return Vec::new();
        };
        let env = self.plugin_env(&sel);
        let target = match &self.spec.path {
            Some(pod) if self.spec.gvr.is(known::CO) => format!("{pod} ({sel})"),
            _ => sel,
        };
        let cmd = TermCommand {
            program,
            args: v.args.iter().map(|a| env.substitute(a)).collect(),
            viewer: v.command.clone(),
            target,
            ..TermCommand::default()
        };
        vec![Effect::Cmd(Cmd::ExternalLogs(Box::new(cmd)))]
    }
}
