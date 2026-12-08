//! Les commandes lancées au premier plan à la place de la TUI (`internal/view/exec.go`) :
//! `kubectl edit` (`editRes`, `browser.go:558`, puis `runK`, `exec.go:58`).
//!
//! Rien ne s'exécute ici : on construit une [`ChildCommand`] que la boucle lance par
//! `Cmd::Handover` (ADR-015). L'environnement et le `PATH` viennent de la session
//! ([`k9s_config::paths::Env`]), jamais du processus en test.
//!
//! Écarts avec le Go :
//! - pas de `CanI(patch)` avant l'edit (`current user can't edit resource`) : la vérification
//!   serait un appel bloquant dans `update` (ADR-023) ; `kubectl edit` refuse lui-même ;
//! - les flags de kubectl sont ceux du describe (ADR-029) : `--as-group` répété, `--cluster`,
//!   `--user`… en plus, jamais `--token`.

use k9s_config::paths::Env;
use k9s_kube::{ConfigFlags, Gvr};
use k9s_tui::ChildCommand;

use crate::details::kubectl_args;

/// Préfixe du flash d'échec de l'edit (`editRes`).
pub const EDIT_FAILED: &str = "Edit command failed";

/// `editRes` + `runK` : `kubectl edit <res.v.g>/<nom> [-n ns]` avec les flags de la session,
/// l'écran effacé avant (`clear: true`). Si `K9S_EDITOR` désigne un exécutable, kubectl le
/// reçoit en `KUBE_EDITOR` (`execute`, `exec.go:207`), premier mot résolu dans le `PATH` et
/// chaque mot cité.
#[must_use]
pub fn edit_command(
    flags: &ConfigFlags,
    context: &str,
    gvr: &Gvr,
    path: &str,
    env: &Env,
) -> ChildCommand {
    let mut c = ChildCommand::new("kubectl", kubectl_args("edit", flags, context, gvr, path));
    c.clear = true;
    c.failure = Some(EDIT_FAILED.to_owned());
    if let Some(editor) = kube_editor(env) {
        c.env.push(("KUBE_EDITOR".to_owned(), editor));
    }
    c
}

/// `K9S_EDITOR` prêt pour `KUBE_EDITOR`, ou `None` s'il est vide, illisible ou introuvable.
fn kube_editor(env: &Env) -> Option<String> {
    let mut tokens = shlex_split(env.get("K9S_EDITOR"))?;
    let first = tokens.first_mut()?;
    *first = look_path(first, env.get("PATH"))?;
    Some(
        tokens
            .iter()
            .map(|t| shell_quote(t))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// `exec.LookPath` : un nom avec `/` est pris tel quel s'il est exécutable ; sinon le premier
/// exécutable de ce nom dans `path_var`.
#[must_use]
pub fn look_path(bin: &str, path_var: &str) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;

    let executable = |p: &std::path::Path| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if bin.contains('/') {
        return executable(std::path::Path::new(bin)).then(|| bin.to_owned());
    }
    std::env::split_paths(path_var)
        .map(|d| {
            if d.as_os_str().is_empty() {
                ".".into()
            } else {
                d
            }
        })
        .map(|d| d.join(bin))
        .find(|p| executable(p))
        .map(|p| p.display().to_string())
}

/// `shellQuote` : entre guillemets doubles (`\` et `"` échappés) dès qu'il y a une espace, une
/// tabulation, une fin de ligne, un guillemet ou une barre oblique inverse.
#[must_use]
pub fn shell_quote(s: &str) -> String {
    if !s.contains([' ', '\t', '\n', '"', '\'', '\\']) {
        return s.to_owned();
    }
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// `shlex.Split` (google/shlex) : mots séparés par des blancs, guillemets simples (littéraux) et
/// doubles (`\` n'y échappe que `\`, `"`, `$`, `` ` `` et la fin de ligne), `\` hors guillemets,
/// `#` en début de mot ouvre un commentaire. `None` : guillemet non fermé ou rien à lire.
#[must_use]
pub fn shlex_split(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut cc = s.chars();
    while let Some(c) = cc.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if let Some(w) = word.take() {
                    out.push(w);
                }
            }
            '#' if word.is_none() => break,
            '\\' => word.get_or_insert_default().push(cc.next()?),
            '\'' => {
                let w = word.get_or_insert_default();
                loop {
                    match cc.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_default();
                loop {
                    match cc.next()? {
                        '"' => break,
                        '\\' => {
                            let n = cc.next()?;
                            if !matches!(n, '\\' | '"' | '$' | '`' | '\n') {
                                w.push('\\');
                            }
                            w.push(n);
                        }
                        c => w.push(c),
                    }
                }
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    if let Some(w) = word {
        out.push(w);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(ss: &[&str]) -> Vec<String> {
        ss.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Un `PATH` à un dossier temporaire qui contient un exécutable `code`.
    fn bin_dir() -> (tempfile::TempDir, String) {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tmp");
        let code = dir.path().join("code");
        std::fs::write(&code, "#!/bin/sh\n").expect("script");
        let mut perm = std::fs::metadata(&code).expect("meta").permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&code, perm).expect("chmod");
        std::fs::write(dir.path().join("plain"), "").expect("fichier");
        let p = dir.path().display().to_string();
        (dir, p)
    }

    #[test]
    fn arguments_de_kubectl_edit() {
        let env = Env::new([("PATH", "/nowhere")], "me");
        let c = edit_command(
            &ConfigFlags::default(),
            "prod",
            &Gvr::new("apps/v1/deployments"),
            "team/web",
            &env,
        );
        assert_eq!(c.program, "kubectl");
        assert_eq!(
            c.args,
            strings(&[
                "edit",
                "--context",
                "prod",
                "deployments.v1.apps/web",
                "-n",
                "team"
            ])
        );
        assert!(c.clear && c.env.is_empty());
        assert_eq!(c.failure.as_deref(), Some(EDIT_FAILED));

        let flags = ConfigFlags {
            kubeconfig: "/tmp/kc".into(),
            impersonate: "jane".into(),
            bearer_token: "secret".into(),
            ..ConfigFlags::default()
        };
        let c = edit_command(&flags, "prod", &Gvr::new("v1/nodes"), "-/n1", &env);
        assert_eq!(
            c.args,
            strings(&[
                "edit",
                "--as",
                "jane",
                "--context",
                "prod",
                "--kubeconfig",
                "/tmp/kc",
                "nodes/n1"
            ]),
            "sans namespace, jamais de --token"
        );
    }

    #[test]
    fn editeur_de_k9s() {
        let (_dir, path) = bin_dir();
        let gvr = Gvr::new("v1/pods");
        let edit = |editor: &str| {
            let env = Env::new([("PATH", path.as_str()), ("K9S_EDITOR", editor)], "me");
            edit_command(&ConfigFlags::default(), "c", &gvr, "ns/p", &env).env
        };
        let code = format!("{path}/code");
        assert_eq!(
            edit("code -w"),
            [("KUBE_EDITOR".to_owned(), format!("{code} -w"))]
        );
        assert_eq!(
            edit("code --opt 'a b'"),
            [("KUBE_EDITOR".to_owned(), format!("{code} --opt \"a b\""))]
        );
        assert!(edit("nope -w").is_empty(), "introuvable : rien");
        assert!(edit("plain").is_empty(), "pas exécutable : rien");
        assert!(edit("").is_empty());
        assert!(edit("'code").is_empty(), "guillemet non fermé");
    }

    #[test]
    fn decoupage_et_citation() {
        assert_eq!(
            shlex_split(r#"a "b c" 'd e' f\ g "h\"i" # x"#),
            Some(strings(&["a", "b c", "d e", "f g", "h\"i"]))
        );
        assert_eq!(shlex_split(r#""a\nb""#), Some(strings(&[r"a\nb"])));
        assert_eq!(shlex_split("  "), None);
        assert_eq!(shell_quote("vim"), "vim");
        assert_eq!(shell_quote(r#"a "b"\"#), r#""a \"b\"\\""#);
    }
}
