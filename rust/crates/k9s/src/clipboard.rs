//! Le presse-papier (`view/clipboard.go`, `atotto/clipboard` v0.1.4 `clipboard_unix.go`) par
//! un outil en ligne de commande (ADR-036) : `wl-copy` sous Wayland, sinon `xclip`, `xsel`,
//! `termux-clipboard-set`, puis `clip.exe`. Le texte part sur l'entrée standard de l'outil.
//!
//! L'outil est choisi d'après l'environnement de la session ([`Env`] : `WAYLAND_DISPLAY`,
//! `PATH`), jamais celui du processus en test.
//!
//! Écart : pas d'OSC52 (`K9S_CLIPBOARD=osc52`, repli du mode `auto`), prévu en phase 4 ; sans
//! outil, l'erreur d'atotto s'affiche.

use std::io::Write;
use std::process::{Command, Stdio};

use k9s_config::paths::Env;

use crate::exec::look_path;

/// `missingCommands` d'atotto.
pub const MISSING: &str = "No clipboard utilities available. Please install xsel, xclip, wl-clipboard or Termux:API add-on for termux-clipboard-get/set.";

/// `init` d'atotto : la commande de copie, ou [`MISSING`]. Une commande n'est retenue que si
/// elle est dans le `PATH` (avec sa commande de collage pour `wl-copy`, termux et `clip.exe`).
///
/// # Errors
/// Aucun outil trouvé.
pub fn copy_command(env: &Env) -> Result<Vec<String>, String> {
    let path = env.get("PATH");
    let found = |bins: &[&str]| bins.iter().all(|b| look_path(b, path).is_some());
    let candidates: [(&[&str], &[&str]); 5] = [
        (&["wl-copy", "wl-paste"], &["wl-copy"]),
        (&["xclip"], &["xclip", "-in", "-selection", "clipboard"]),
        (&["xsel"], &["xsel", "--input", "--clipboard"]),
        (
            &["termux-clipboard-set", "termux-clipboard-get"],
            &["termux-clipboard-set"],
        ),
        (&["clip.exe", "powershell.exe"], &["clip.exe"]),
    ];
    let wayland = !env.get("WAYLAND_DISPLAY").is_empty();
    candidates
        .iter()
        .skip(usize::from(!wayland))
        .find(|(need, _)| found(need))
        .map(|(_, args)| args.iter().map(|a| (*a).to_owned()).collect())
        .ok_or_else(|| MISSING.to_owned())
}

/// `clipboardWrite` en mode natif : rien pour un texte vide, sinon l'outil reçoit le texte sur
/// son entrée standard et on attend sa fin.
///
/// # Errors
/// Aucun outil, lancement ou sortie en erreur.
pub fn write(env: &Env, text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    let args = copy_command(env)?;
    let (bin, rest) = args.split_first().ok_or_else(|| MISSING.to_owned())?;
    let bin = look_path(bin, env.get("PATH")).unwrap_or_else(|| bin.clone());
    let mut child = Command::new(bin)
        .args(rest)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(match status.code() {
            Some(c) => format!("exit status {c}"),
            None => status.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::*;

    /// Un exécutable `name` dans `dir` qui note ses arguments et son entrée.
    fn tool(dir: &Path, name: &str) {
        let p = dir.join(name);
        let script = format!(
            "#!/bin/sh\necho \"$@\" > \"{d}/{name}.args\"\ncat > \"{d}/{name}.in\"\n",
            d = dir.display()
        );
        std::fs::write(&p, script).expect("script");
        let mut perm = std::fs::metadata(&p).expect("meta").permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&p, perm).expect("chmod");
    }

    fn env(dir: &Path, wayland: bool) -> Env {
        let w = if wayland { "wayland-0" } else { "" };
        Env::new(
            [
                ("PATH", dir.display().to_string()),
                ("WAYLAND_DISPLAY", w.to_owned()),
            ],
            "me",
        )
    }

    #[test]
    fn choix_de_l_outil() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        assert_eq!(copy_command(&env(d, false)), Err(MISSING.to_owned()));
        tool(d, "xsel");
        assert_eq!(
            copy_command(&env(d, false)),
            Ok(vec!["xsel".into(), "--input".into(), "--clipboard".into()])
        );
        tool(d, "xclip");
        assert_eq!(
            copy_command(&env(d, true)).map(|a| a[0].clone()),
            Ok("xclip".to_owned()),
            "Wayland sans wl-copy : xclip"
        );
        tool(d, "wl-copy");
        assert_eq!(
            copy_command(&env(d, true)).map(|a| a[0].clone()),
            Ok("xclip".to_owned()),
            "wl-copy sans wl-paste : ignoré"
        );
        tool(d, "wl-paste");
        assert_eq!(copy_command(&env(d, true)), Ok(vec!["wl-copy".into()]));
        assert_eq!(
            copy_command(&env(d, false)).map(|a| a[0].clone()),
            Ok("xclip".to_owned()),
            "hors Wayland : xclip"
        );
    }

    #[test]
    fn texte_sur_l_entree_de_l_outil() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        tool(d, "xclip");
        write(&env(d, false), "a\nb").expect("copié");
        let read = |f: &str| std::fs::read_to_string(d.join(f)).expect("lu");
        assert_eq!(read("xclip.in"), "a\nb");
        assert_eq!(read("xclip.args"), "-in -selection clipboard\n");
        assert_eq!(write(&env(d, false), ""), Ok(()), "texte vide : rien");

        let empty = tempfile::tempdir().expect("tmp");
        assert_eq!(
            write(&env(empty.path(), false), "x"),
            Err(MISSING.to_owned())
        );
    }
}
