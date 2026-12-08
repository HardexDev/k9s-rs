//! Sauts d'une ressource vers une autre (`jumps.go`, `jumps.yaml`).

use std::collections::BTreeMap;
use std::fs;
use std::io;

use crate::go_yaml_struct;
use crate::schema::{SchemaKind, Validator};
use crate::yaml::{self, YamlError};

/// Erreurs de chargement des sauts.
#[derive(Debug, thiserror::Error)]
pub enum JumpError {
    /// Fichier illisible.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// YAML illisible : rien n'est remplacé.
    #[error(transparent)]
    Yaml(#[from] YamlError),
    /// Règle invalide (message Go).
    #[error("{0}")]
    Rule(&'static str),
}

/// Une règle de saut (`config.JumpRule`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JumpRule {
    /// GVR cible.
    pub target_gvr: String,
    /// Sélecteur de labels.
    pub label_selector: String,
    /// Sélecteur de champs.
    pub field_selector: String,
    /// Namespace cible.
    pub target_namespace: String,
}
go_yaml_struct!(JumpRule {
    target_gvr => "targetGVR",
    label_selector => "labelSelector" [omitempty],
    field_selector => "fieldSelector" [omitempty],
    target_namespace => "targetNamespace" [omitempty],
});

impl JumpRule {
    /// `ValidateRule`.
    ///
    /// # Errors
    /// GVR cible manquant, ou aucun sélecteur.
    pub fn validate_rule(&self) -> Result<(), JumpError> {
        if self.target_gvr.is_empty() {
            return Err(JumpError::Rule("targetGVR is required"));
        }
        if self.label_selector.is_empty() && self.field_selector.is_empty() {
            return Err(JumpError::Rule(
                "at least one of labelSelector or fieldSelector must be specified",
            ));
        }
        Ok(())
    }
}

/// Les sauts (`config.CustomJumps`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomJumps {
    /// Clé `jumps` : GVR source → règle.
    pub jumps: BTreeMap<String, JumpRule>,
}

#[derive(Default)]
struct JumpsFile {
    jumps: Option<BTreeMap<String, JumpRule>>,
}
go_yaml_struct!(JumpsFile { jumps => "jumps" });

impl CustomJumps {
    /// `NewCustomJumps`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `Reset`.
    pub fn reset(&mut self) {
        self.jumps.clear();
    }

    /// `Load` : remplace les sauts si le fichier a une clé `jumps` non nulle.
    ///
    /// # Errors
    /// Fichier illisible ou YAML invalide.
    pub fn load(&mut self, path: &str, validator: &Validator) -> Result<(), JumpError> {
        let bb = match fs::read(path) {
            Ok(bb) => bb,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if let Err(e) = validator.validate(SchemaKind::Jumps, &bb) {
            tracing::warn!(path, error = %e, "Jump validation failed. Please update your config and restart!");
        }
        let mut f = JumpsFile::default();
        yaml::unmarshal(&bb, &mut f)?;
        if let Some(j) = f.jumps {
            self.jumps = j;
        }
        Ok(())
    }

    /// `GetRule`.
    #[must_use]
    pub fn get_rule(&self, gvr: &str) -> Option<&JumpRule> {
        self.jumps.get(gvr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rule() {
        let r = |t: &str, l: &str, f: &str| JumpRule {
            target_gvr: t.into(),
            label_selector: l.into(),
            field_selector: f.into(),
            ..JumpRule::default()
        };
        assert!(r("v1/pods", "a=b", "").validate_rule().is_ok());
        assert!(r("v1/pods", "", "x=y").validate_rule().is_ok());
        assert!(r("", "a=b", "").validate_rule().is_err());
        assert!(r("v1/pods", "", "").validate_rule().is_err());
    }
}
