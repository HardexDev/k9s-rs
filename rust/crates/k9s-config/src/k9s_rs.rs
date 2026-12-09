//! La config propre à k9s-rs : `k9s-rs.yaml`, dans le dossier de config de k9s (ADR-039).
//!
//! Écart voulu avec le Go, qui ne lit pas ce fichier : le schéma de `config.yaml` refuse les
//! clés inconnues, une clé ajoutée là ferait râler le k9s Go à chaque démarrage. Le fichier est
//! en lecture seule pour k9s-rs.
//!
//! ```yaml
//! logViewer:
//!   pods:
//!     command: stern
//!     args: ["--context", "$CONTEXT", "-n", "$NAMESPACE", "^$NAME$"]
//!   all:
//!     command: sh
//!     args: ["-c", "kubectl logs --context $CONTEXT -n $NAMESPACE $NAME | lnav"]
//! ```
//!
//! Fichier absent : aucune visionneuse, aucun message. Clé inconnue, valeur du mauvais type ou
//! YAML invalide : erreur, et aucune visionneuse.

use std::collections::BTreeMap;
use std::fs;
use std::io;

use serde_json::Value;

use crate::yaml::{self, YamlError};

/// Nom du fichier, dans le dossier de config de k9s.
pub const FILE_NAME: &str = "k9s-rs.yaml";

/// Portée de repli de `logViewer`.
pub const ALL: &str = "all";

/// Les portées de `logViewer`, repli `all` compris.
pub const SCOPES: [&str; 8] = [
    "pods",
    "containers",
    "deployments",
    "statefulsets",
    "daemonsets",
    "jobs",
    "services",
    ALL,
];

/// Erreur de lecture de `k9s-rs.yaml`.
#[derive(Debug, thiserror::Error)]
pub enum K9sRsError {
    /// Fichier illisible (autre que absent).
    #[error("{FILE_NAME}: {0}")]
    Io(#[from] io::Error),
    /// YAML invalide.
    #[error("{FILE_NAME}: {0}")]
    Yaml(#[from] YamlError),
    /// Clé inconnue ou valeur du mauvais type.
    #[error("{FILE_NAME}: {0}")]
    Invalid(String),
}

/// Une commande externe : le programme et ses arguments, variables non substituées.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewerCmd {
    /// Le programme, cherché dans le `PATH` de la session s'il n'a pas de `/`.
    pub command: String,
    /// Les arguments (`$NAMESPACE`, `$NAME`, `$COL-…` substitués au lancement).
    pub args: Vec<String>,
}

/// Le contenu de `k9s-rs.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct K9sRs {
    /// `logViewer` : portée → visionneuse de logs externe.
    pub log_viewer: BTreeMap<String, ViewerCmd>,
}

impl K9sRs {
    /// Lit `path` ; absent : config vide.
    ///
    /// # Errors
    /// Fichier illisible, YAML invalide, clé inconnue.
    pub fn load(path: &str) -> Result<Self, K9sRsError> {
        match fs::read(path) {
            Ok(bb) => Self::parse(&bb),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Décode le texte du fichier ; vide ou `null` : config vide.
    ///
    /// # Errors
    /// YAML invalide, clé inconnue, valeur du mauvais type.
    pub fn parse(bb: &[u8]) -> Result<Self, K9sRsError> {
        let root = yaml::to_json(bb)?;
        let mut out = Self::default();
        let Some(root) = object(&root, "the document")? else {
            return Ok(out);
        };
        for (k, v) in root {
            if k != "logViewer" {
                return Err(unknown(k, "at the top level"));
            }
            let Some(scopes) = object(v, "logViewer")? else {
                continue;
            };
            for (scope, entry) in scopes {
                if !SCOPES.contains(&scope.as_str()) {
                    return Err(unknown(scope, "in logViewer"));
                }
                let at = format!("logViewer.{scope}");
                if let Some(cmd) = viewer(entry, &at)? {
                    out.log_viewer.insert(scope.clone(), cmd);
                }
            }
        }
        Ok(out)
    }

    /// La visionneuse de `scope` (`pods`, `containers`…), sinon celle de `all`.
    #[must_use]
    pub fn log_viewer(&self, scope: &str) -> Option<&ViewerCmd> {
        self.log_viewer
            .get(scope)
            .or_else(|| self.log_viewer.get(ALL))
    }
}

fn unknown(key: &str, place: &str) -> K9sRsError {
    let valid = if place == "in logViewer" {
        SCOPES.join(", ")
    } else {
        "logViewer".to_owned()
    };
    K9sRsError::Invalid(format!("unknown key {key:?} {place} (valid: {valid})"))
}

/// Un objet, ou `None` pour `null`.
fn object<'a>(
    v: &'a Value,
    at: &str,
) -> Result<Option<&'a serde_json::Map<String, Value>>, K9sRsError> {
    match v {
        Value::Null => Ok(None),
        Value::Object(m) => Ok(Some(m)),
        _ => Err(K9sRsError::Invalid(format!("{at} must be a mapping"))),
    }
}

/// Une entrée `command` + `args` ; `null` : pas de visionneuse pour cette portée.
fn viewer(v: &Value, at: &str) -> Result<Option<ViewerCmd>, K9sRsError> {
    let Some(m) = object(v, at)? else {
        return Ok(None);
    };
    let mut cmd = ViewerCmd::default();
    for (k, v) in m {
        match k.as_str() {
            "command" => match v {
                Value::String(s) if !s.trim().is_empty() => s.clone_into(&mut cmd.command),
                _ => {
                    return Err(K9sRsError::Invalid(format!(
                        "{at}.command must be a non-empty string"
                    )));
                }
            },
            "args" => cmd.args = args(v, at)?,
            _ => {
                return Err(K9sRsError::Invalid(format!(
                    "unknown key {k:?} in {at} (valid: command, args)"
                )));
            }
        }
    }
    if cmd.command.is_empty() {
        return Err(K9sRsError::Invalid(format!("{at}.command is required")));
    }
    Ok(Some(cmd))
}

/// `args` : une liste de scalaires (un nombre ou un booléen est pris pour son texte).
fn args(v: &Value, at: &str) -> Result<Vec<String>, K9sRsError> {
    let bad = || K9sRsError::Invalid(format!("{at}.args must be a list of strings"));
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(aa) => aa
            .iter()
            .map(|a| match a {
                Value::String(s) => Ok(s.clone()),
                Value::Number(n) => Ok(n.to_string()),
                Value::Bool(b) => Ok(b.to_string()),
                _ => Err(bad()),
            })
            .collect(),
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(c: &str, aa: &[&str]) -> ViewerCmd {
        ViewerCmd {
            command: c.to_owned(),
            args: aa.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    #[test]
    fn fichier_absent_ou_vide() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join(FILE_NAME).display().to_string();
        assert_eq!(K9sRs::load(&path).expect("absent"), K9sRs::default());
        std::fs::write(&path, "").expect("écrit");
        assert_eq!(K9sRs::load(&path).expect("vide"), K9sRs::default());
        std::fs::write(&path, "logViewer:\n").expect("écrit");
        assert_eq!(K9sRs::load(&path).expect("null"), K9sRs::default());
    }

    #[test]
    fn fichier_valide_et_repli_all() {
        let bb = br#"
logViewer:
  pods:
    command: stern
    args: ["-n", "$NAMESPACE", "^$NAME$", --tail, 100]
  containers:
    command: stern
  all:
    command: sh
    args:
      - -c
      - kubectl logs $NAME | lnav
"#;
        let c = K9sRs::parse(bb).expect("valide");
        assert_eq!(
            c.log_viewer("pods"),
            Some(&cmd(
                "stern",
                &["-n", "$NAMESPACE", "^$NAME$", "--tail", "100"]
            ))
        );
        assert_eq!(c.log_viewer("containers"), Some(&cmd("stern", &[])));
        let all = cmd("sh", &["-c", "kubectl logs $NAME | lnav"]);
        assert_eq!(c.log_viewer("deployments"), Some(&all), "repli sur all");
        assert_eq!(c.log_viewer("services"), Some(&all));

        let c = K9sRs::parse(b"logViewer:\n  pods:\n    command: stern\n").expect("valide");
        assert_eq!(c.log_viewer("deployments"), None, "sans all, pas de repli");
    }

    #[test]
    fn cle_inconnue_ou_mauvais_type() {
        let err = |s: &str| K9sRs::parse(s.as_bytes()).expect_err(s).to_string();
        assert_eq!(
            err("logViewr:\n  pods:\n    command: stern\n"),
            "k9s-rs.yaml: unknown key \"logViewr\" at the top level (valid: logViewer)"
        );
        assert!(
            err("logViewer:\n  pod:\n    command: stern\n")
                .starts_with("k9s-rs.yaml: unknown key \"pod\" in logViewer (valid: pods, "),
        );
        assert_eq!(
            err("logViewer:\n  pods:\n    cmd: stern\n"),
            "k9s-rs.yaml: unknown key \"cmd\" in logViewer.pods (valid: command, args)"
        );
        assert_eq!(
            err("logViewer:\n  pods:\n    args: [a]\n"),
            "k9s-rs.yaml: logViewer.pods.command is required"
        );
        assert_eq!(
            err("logViewer:\n  pods:\n    command: stern\n    args: -n\n"),
            "k9s-rs.yaml: logViewer.pods.args must be a list of strings"
        );
        assert_eq!(
            err("logViewer: [stern]\n"),
            "k9s-rs.yaml: logViewer must be a mapping"
        );
        assert!(err("logViewer:\n  pods: [\n").starts_with("k9s-rs.yaml: yaml: "));
    }
}
