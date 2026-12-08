//! Validation des fichiers de config par les 10 schémas JSON de k9s (`internal/config/json`),
//! repris tels quels (ADR-004).
//!
//! Comme en Go, le YAML est d'abord décodé dans une valeur non typée (règles de yaml.v3), puis
//! validé. Les messages viennent de la crate `jsonschema` et diffèrent de ceux de gojsonschema
//! (ADR-018) ; le chemin de chaque erreur est comparable.

use std::fmt;

use serde_json::Value;
use thiserror::Error;

use crate::yaml::{self, YamlError};

/// Les schémas de k9s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SchemaKind {
    /// `plugins.json` : fichier avec une clé `plugins`.
    Plugins,
    /// `plugin.json` : un seul plugin.
    Plugin,
    /// `plugin-multi.json` : plusieurs plugins à la racine.
    PluginMulti,
    /// `aliases.json`.
    Aliases,
    /// `views.json`.
    Views,
    /// `hotkeys.json`.
    Hotkeys,
    /// `k9s.json` : config principale.
    K9s,
    /// `context.json` : config d'un contexte.
    Context,
    /// `skin.json`.
    Skin,
    /// `jumps.json`.
    Jumps,
}

impl SchemaKind {
    /// Tous les schémas.
    pub const ALL: [Self; 10] = [
        Self::Plugins,
        Self::Plugin,
        Self::PluginMulti,
        Self::Aliases,
        Self::Views,
        Self::Hotkeys,
        Self::K9s,
        Self::Context,
        Self::Skin,
        Self::Jumps,
    ];

    /// Nom du fichier de schéma (la clé utilisée en Go).
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Plugins => "plugins.json",
            Self::Plugin => "plugin.json",
            Self::PluginMulti => "plugin-multi.json",
            Self::Aliases => "aliases.json",
            Self::Views => "views.json",
            Self::Hotkeys => "hotkeys.json",
            Self::K9s => "k9s.json",
            Self::Context => "context.json",
            Self::Skin => "skin.json",
            Self::Jumps => "jumps.json",
        }
    }

    /// Texte du schéma embarqué.
    #[must_use]
    pub const fn source(self) -> &'static str {
        match self {
            Self::Plugins => include_str!("../schemas/plugins.json"),
            Self::Plugin => include_str!("../schemas/plugin.json"),
            Self::PluginMulti => include_str!("../schemas/plugin-multi.json"),
            Self::Aliases => include_str!("../schemas/aliases.json"),
            Self::Views => include_str!("../schemas/views.json"),
            Self::Hotkeys => include_str!("../schemas/hotkeys.json"),
            Self::K9s => include_str!("../schemas/k9s.json"),
            Self::Context => include_str!("../schemas/context.json"),
            Self::Skin => include_str!("../schemas/skin.json"),
            Self::Jumps => include_str!("../schemas/jumps.json"),
        }
    }
}

/// Une erreur de schéma : chemin dans le document et message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaIssue {
    /// Segments du chemin de la valeur fautive (vide pour la racine).
    pub path: Vec<String>,
    /// Message de la crate `jsonschema`.
    pub message: String,
}

/// Échec de validation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    /// Le document ne se décode pas (YAML invalide, ou valeur que `encoding/json` refuse).
    #[error(transparent)]
    Yaml(#[from] YamlError),
    /// Le document viole le schéma.
    #[error("{}", issues_text(.0))]
    Schema(Vec<SchemaIssue>),
    /// Validations successives échouées (`ValidatePlugins`).
    #[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))]
    Joined(Vec<Self>),
}

fn issues_text(ii: &[SchemaIssue]) -> String {
    ii.iter()
        .map(|i| i.message.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Erreur de construction du validateur (schéma embarqué invalide).
#[derive(Debug, Clone, Error)]
#[error("schema {file} : {message}")]
pub struct SchemaInitError {
    file: &'static str,
    message: String,
}

/// Validateur des 10 schémas (`json.Validator`).
pub struct Validator {
    validators: Vec<(SchemaKind, jsonschema::Validator)>,
}

impl fmt::Debug for Validator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Validator").finish_non_exhaustive()
    }
}

impl Validator {
    /// Compile les schémas embarqués.
    ///
    /// # Errors
    /// Un schéma embarqué invalide (ne doit pas arriver).
    pub fn new() -> Result<Self, SchemaInitError> {
        let mut validators = Vec::with_capacity(SchemaKind::ALL.len());
        for k in SchemaKind::ALL {
            let err = |message: String| SchemaInitError {
                file: k.file_name(),
                message,
            };
            let schema: Value = serde_json::from_str(k.source()).map_err(|e| err(e.to_string()))?;
            let v = jsonschema::draft7::new(&schema).map_err(|e| err(e.to_string()))?;
            validators.push((k, v));
        }
        Ok(Self { validators })
    }

    /// `Validate` : décode le YAML puis le valide.
    ///
    /// # Errors
    /// [`ValidationError`] si le document ne se décode pas ou viole le schéma.
    pub fn validate(&self, kind: SchemaKind, bb: &[u8]) -> Result<(), ValidationError> {
        let v = yaml::to_json(bb)?;
        self.validate_value(kind, &v)
    }

    /// `ValidateObj` : valide une valeur déjà décodée.
    ///
    /// # Errors
    /// [`ValidationError::Schema`] si la valeur viole le schéma.
    pub fn validate_value(&self, kind: SchemaKind, v: &Value) -> Result<(), ValidationError> {
        let Some((_, validator)) = self.validators.iter().find(|(k, _)| *k == kind) else {
            return Ok(());
        };
        let mut issues: Vec<SchemaIssue> = validator
            .iter_errors(v)
            .map(|e| SchemaIssue {
                path: e.instance_path().iter().map(|s| s.to_string()).collect(),
                message: e.to_string(),
            })
            .collect();
        if issues.is_empty() {
            return Ok(());
        }
        issues.sort_by(|a, b| a.message.cmp(&b.message));
        Err(ValidationError::Schema(issues))
    }

    /// `ValidatePlugins` : essaie `plugins.json`, `plugin.json` puis `plugin-multi.json` et
    /// renvoie le premier schéma qui passe.
    ///
    /// # Errors
    /// Les trois échecs joints.
    pub fn validate_plugins(&self, bb: &[u8]) -> Result<SchemaKind, ValidationError> {
        let mut errs = Vec::new();
        for k in [
            SchemaKind::Plugins,
            SchemaKind::Plugin,
            SchemaKind::PluginMulti,
        ] {
            match self.validate(k, bb) {
                Ok(()) => return Ok(k),
                Err(e) => errs.push(e),
            }
        }
        Err(ValidationError::Joined(errs))
    }
}

impl ValidationError {
    /// Chemins des erreurs de schéma (pour les comparer aux goldens) ; vide pour une erreur YAML.
    #[must_use]
    pub fn paths(&self) -> Vec<Vec<String>> {
        match self {
            Self::Yaml(_) => Vec::new(),
            Self::Schema(ii) => ii.iter().map(|i| i.path.clone()).collect(),
            Self::Joined(ee) => ee.iter().flat_map(Self::paths).collect(),
        }
    }
}
