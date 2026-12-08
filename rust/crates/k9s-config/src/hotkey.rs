//! Raccourcis vers des commandes (`hotkey.go`, `hotkeys.yaml`).

use std::collections::BTreeMap;
use std::fs;
use std::io;

use crate::go_yaml_struct;
use crate::schema::{SchemaKind, Validator};
use crate::yaml::{self, YamlError};

/// Erreurs de chargement des raccourcis.
#[derive(Debug, thiserror::Error)]
pub enum HotkeyError {
    /// Fichier illisible.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// YAML illisible : rien n'est fusionné.
    #[error(transparent)]
    Yaml(#[from] YamlError),
}

/// Un raccourci (`config.HotKey`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hotkey {
    /// Touche.
    pub short_cut: String,
    /// Remplace un raccourci existant.
    pub override_: bool,
    /// Description.
    pub description: String,
    /// Commande lancée.
    pub command: String,
    /// Garde l'historique de navigation.
    pub keep_history: bool,
}
go_yaml_struct!(Hotkey {
    short_cut => "shortCut",
    override_ => "override",
    description => "description",
    command => "command",
    keep_history => "keepHistory",
});

/// Les raccourcis (`config.HotKeys`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HotKeys {
    /// Clé `hotKeys`.
    pub hot_key: BTreeMap<String, Hotkey>,
}
go_yaml_struct!(HotKeys { hot_key => "hotKeys" });

impl HotKeys {
    /// `NewHotKeys`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `Load` : le fichier global puis celui du contexte, s'il existe.
    ///
    /// # Errors
    /// Fichier illisible ou YAML invalide.
    pub fn load(
        &mut self,
        global: &str,
        path: &str,
        validator: &Validator,
    ) -> Result<(), HotkeyError> {
        self.load_hotkeys(global, validator)?;
        self.load_hotkeys(path, validator)
    }

    /// `LoadHotKeys` : ajoute les raccourcis du fichier (le schéma n'est qu'un avertissement).
    ///
    /// # Errors
    /// Fichier illisible ou YAML invalide.
    pub fn load_hotkeys(&mut self, path: &str, validator: &Validator) -> Result<(), HotkeyError> {
        let bb = match fs::read(path) {
            Ok(bb) => bb,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if let Err(e) = validator.validate(SchemaKind::Hotkeys, &bb) {
            tracing::warn!(path, error = %e, "Validation failed. Please update your config and restart.");
        }
        let mut hh = Self::default();
        yaml::unmarshal(&bb, &mut hh)?;
        self.hot_key.extend(hh.hot_key);
        Ok(())
    }
}
