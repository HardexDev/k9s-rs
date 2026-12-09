//! Visionneuse de logs externe (ADR-039, écart voulu) côté contrôleur : lecture de
//! `k9s-rs.yaml`, résolution des commandes dans le `PATH` de la session, variables du cluster
//! (`k8sEnv`), puis lancement du panneau terminal sur `Cmd::ExternalLogs`.
//!
//! L'enfant reçoit l'environnement de la session ([`Env`], jamais celui du processus en test)
//! plus `TERM=xterm-256color`, et tourne dans le dossier courant de k9s-rs, comme un plugin.

use k9s_config::k9s_rs::{K9sRs, SCOPES};
use k9s_config::paths::Env;
use k9s_render::NA_VALUE;
use k9s_tui::AppState;
use k9s_tui::views::{ExternalViewer, LogViewers, TermCommand, TermView};

use crate::app::{Controller, Session};
use crate::exec::look_path;

/// Le terminal émulé par le panneau.
pub const TERM: &str = "xterm-256color";

/// `k8sEnv` (`helpers.go:75`) : une valeur absente vaut `n/a`, les groupes sont joints par `,`.
#[must_use]
pub fn k8s_env(
    context: String,
    cluster: Option<String>,
    user: Option<String>,
    groups: Option<Vec<String>>,
    kubeconfig: String,
) -> k9s_cmd::Env {
    let na = || NA_VALUE.to_owned();
    let groups = groups.map_or_else(na, |g| g.join(","));
    k9s_cmd::Env(
        [
            ("CONTEXT", context),
            ("CLUSTER", cluster.unwrap_or_else(na)),
            ("USER", user.unwrap_or_else(na)),
            ("GROUPS", groups),
            ("KUBECONFIG", kubeconfig),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    )
}

/// Les visionneuses par portée, repli `all` appliqué, chaque commande cherchée dans `path_var`.
#[must_use]
pub fn log_viewers(cfg: &K9sRs, path_var: &str, env: k9s_cmd::Env) -> LogViewers {
    let scopes = SCOPES
        .iter()
        .filter(|s| **s != k9s_config::k9s_rs::ALL)
        .filter_map(|s| {
            let v = cfg.log_viewer(s)?;
            let program = look_path(&v.command, path_var)
                .ok_or_else(|| format!("log viewer {:?} not found in PATH", v.command));
            Some((
                (*s).to_owned(),
                ExternalViewer {
                    command: v.command.clone(),
                    args: v.args.clone(),
                    program,
                },
            ))
        })
        .collect();
    LogViewers { scopes, env }
}

/// L'environnement de l'enfant : celui de la session, `TERM` remplacé.
#[must_use]
pub fn child_env(env: &Env) -> Vec<(String, String)> {
    let mut vv: Vec<(String, String)> = env
        .vars()
        .into_iter()
        .filter(|(k, _)| k != "TERM")
        .collect();
    vv.push(("TERM".to_owned(), TERM.to_owned()));
    vv
}

impl<S: Session> Controller<S> {
    /// Les visionneuses du moment, pour un navigateur ; config invalide : aucune (l'erreur est
    /// signalée au démarrage).
    pub(crate) fn log_viewers(&mut self) -> LogViewers {
        let cfg = match self.session.k9s_rs() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(error = %e, "k9s-rs.yaml load failed");
                return LogViewers::default();
            }
        };
        if cfg.log_viewer.is_empty() {
            return LogViewers::default();
        }
        let env = self.session.env();
        log_viewers(&cfg, env.get("PATH"), self.session.k8s_env())
    }

    /// `Cmd::ExternalLogs` : l'environnement de la session, puis le panneau terminal.
    pub(crate) fn open_external_logs(&mut self, st: &mut AppState, mut cmd: TermCommand) {
        cmd.env = child_env(&self.session.env());
        if cmd.cwd.is_none() {
            cmd.cwd = std::env::current_dir()
                .ok()
                .map(|d| d.display().to_string());
        }
        let wake = self.logs.as_ref().and_then(|l| l.waker());
        match TermView::spawn(&cmd, wake) {
            Ok(v) => st.push_view(Box::new(v)),
            Err(e) => {
                tracing::error!(viewer = %cmd.viewer, error = %e, "Log viewer launch failed");
                st.flash_mut().err(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_du_cluster() {
        let e = k8s_env(
            "prod".into(),
            None,
            Some("jane".into()),
            None,
            String::new(),
        );
        let get = |k: &str| e.0.get(k).cloned().unwrap_or_default();
        assert_eq!(
            (get("CONTEXT"), get("CLUSTER"), get("USER"), get("GROUPS")),
            ("prod".into(), "n/a".into(), "jane".into(), "n/a".into())
        );
        let e = k8s_env(
            "c".into(),
            Some("k".into()),
            None,
            Some(vec!["a".into(), "b".into()]),
            "/kc".into(),
        );
        assert_eq!(e.0.get("GROUPS").map(String::as_str), Some("a,b"));
        assert_eq!(e.0.get("KUBECONFIG").map(String::as_str), Some("/kc"));
    }

    #[test]
    fn environnement_de_l_enfant() {
        let env = Env::new([("PATH", "/bin"), ("TERM", "dumb"), ("HOME", "/h")], "me");
        assert_eq!(
            child_env(&env),
            [
                ("HOME".to_owned(), "/h".to_owned()),
                ("PATH".to_owned(), "/bin".to_owned()),
                ("TERM".to_owned(), TERM.to_owned()),
            ]
        );
    }
}
