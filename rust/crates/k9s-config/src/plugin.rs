//! Plugins (`plugin.go`) : `plugins.yaml` global et par contexte, et dossiers XDG
//! `k9s/plugins` (un fichier par plugin ou plusieurs).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;

use crate::go_yaml_struct;
use crate::gopath::{base, ext, join};
use crate::paths::Locations;
use crate::schema::{SchemaKind, ValidationError, Validator};
use crate::yaml::{self, YamlError};

/// Erreur de chargement d'un fichier de plugins (message Go dans `Display`).
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// Fichier illisible.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Aucun des trois schémas n'accepte le fichier.
    #[error("plugin validation failed for {path}: {err}")]
    Schema {
        /// Fichier.
        path: String,
        /// Erreurs du schéma.
        err: ValidationError,
    },
    /// YAML illisible.
    #[error("plugin unmarshal failed for {path}: {err}")]
    Yaml {
        /// Fichier.
        path: String,
        /// Erreur YAML.
        err: YamlError,
    },
    /// Entrées du plugin incohérentes.
    #[error("{}", invalid_message(.name.as_deref(), .path, .reason))]
    Invalid {
        /// Nom du plugin (absent pour un fichier à un seul plugin).
        name: Option<String>,
        /// Fichier.
        path: String,
        /// Raison.
        reason: String,
    },
    /// Plusieurs erreurs (`errors.Join`).
    #[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))]
    Joined(Vec<Self>),
}

fn invalid_message(name: Option<&str>, path: &str, reason: &str) -> String {
    match name {
        Some(n) => format!("plugin {n:?} validation failed for {path}: {reason}"),
        None => format!("plugin validation failed for {path}: {reason}"),
    }
}

/// Une entrée demandée à l'utilisateur avant de lancer un plugin (`config.PluginInput`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginInput {
    /// Nom (variable d'environnement).
    pub name: String,
    /// Libellé.
    pub label: String,
    /// Type : `string`, `number`, `bool` ou `dropdown`.
    pub type_: String,
    /// Obligatoire.
    pub required: bool,
    /// Valeur par défaut.
    pub default: String,
    /// Choix d'une liste déroulante.
    pub options: Vec<String>,
}
go_yaml_struct!(PluginInput {
    name => "name",
    label => "label",
    type_ => "type",
    required => "required",
    default => "default",
    options => "options",
});

/// Un plugin (`config.Plugin`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plugin {
    /// Vues où le plugin est actif.
    pub scopes: Vec<String>,
    /// Arguments.
    pub args: Vec<String>,
    /// Touche.
    pub short_cut: String,
    /// Remplace un raccourci existant.
    pub override_: bool,
    /// Commandes chaînées.
    pub pipes: Vec<String>,
    /// Description.
    pub description: String,
    /// Commande.
    pub command: String,
    /// Confirmation avant lancement.
    pub confirm: Option<bool>,
    /// Lancement en arrière-plan.
    pub background: bool,
    /// Plugin dangereux (masqué en lecture seule).
    pub dangerous: bool,
    /// Remplace la sortie.
    pub overwrite_output: bool,
    /// Entrées demandées.
    pub inputs: Vec<PluginInput>,
}
go_yaml_struct!(Plugin {
    scopes => "scopes",
    args => "args",
    short_cut => "shortCut",
    override_ => "override",
    pipes => "pipes",
    description => "description",
    command => "command",
    confirm => "confirm",
    background => "background",
    dangerous => "dangerous",
    overwrite_output => "overwriteOutput",
    inputs => "inputs",
});

impl std::fmt::Display for Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {}({})",
            self.short_cut,
            self.command,
            self.args.join(" ")
        )
    }
}

impl Plugin {
    /// `ShouldConfirm` : `confirm` s'il est renseigné, sinon vrai si le plugin a des entrées.
    #[must_use]
    pub fn should_confirm(&self) -> bool {
        self.confirm.unwrap_or(!self.inputs.is_empty())
    }

    /// `Validate` : noms d'entrées uniques et valeurs par défaut cohérentes avec leur type.
    ///
    /// # Errors
    /// Le message Go.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        for i in &self.inputs {
            if !seen.insert(i.name.as_str()) {
                return Err(format!("duplicate input name {:?}", i.name));
            }
            if i.default.is_empty() {
                continue;
            }
            match i.type_.as_str() {
                "dropdown" if !i.options.contains(&i.default) => {
                    return Err(format!(
                        "default value {:?} for input {:?} is not a valid option",
                        i.default, i.name
                    ));
                }
                "bool" if i.default != "true" && i.default != "false" => {
                    return Err(format!(
                        "default value {:?} for bool input {:?} must be \"true\" or \"false\"",
                        i.default, i.name
                    ));
                }
                "number" if !is_go_float(&i.default) => {
                    return Err(format!(
                        "default value {:?} for number input {:?} is not a valid number",
                        i.default, i.name
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// `strconv.ParseFloat(s, 64)` réussit (les dépassements renvoient aussi une erreur en Go).
fn is_go_float(s: &str) -> bool {
    if !underscore_ok(s) {
        return false;
    }
    let s = s.replace('_', "");
    let t = s.strip_prefix(['+', '-']).unwrap_or(&s);
    let lower = t.to_ascii_lowercase();
    if matches!(lower.as_str(), "inf" | "infinity" | "nan") {
        return true;
    }
    if let Some(hex) = lower.strip_prefix("0x") {
        // Flottant hexadécimal Go : mantisse hexadécimale et exposant `p` obligatoire.
        let Some((mant, exp)) = hex.split_once('p') else {
            return false;
        };
        let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        let digits = mant.replace('.', "");
        return mant.matches('.').count() <= 1
            && !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_hexdigit())
            && !exp.is_empty()
            && exp.chars().all(|c| c.is_ascii_digit());
    }
    if !t
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
    {
        return false;
    }
    t.parse::<f64>().is_ok_and(f64::is_finite)
}

/// `strconv.underscoreOK` : un `_` seulement entre deux chiffres, ou après un préfixe de base.
fn underscore_ok(s: &str) -> bool {
    let b = s.strip_prefix(['+', '-']).unwrap_or(s).as_bytes();
    let mut saw = b'^';
    let mut i = 0;
    let mut hex = false;
    if b.len() >= 2 && b[0] == b'0' && matches!(b[1].to_ascii_lowercase(), b'b' | b'o' | b'x') {
        i = 2;
        saw = b'0';
        hex = b[1].eq_ignore_ascii_case(&b'x');
    }
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() || (hex && c.is_ascii_hexdigit()) {
            saw = b'0';
        } else if c == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
        } else {
            if saw == b'_' {
                return false;
            }
            saw = b'!';
        }
        i += 1;
    }
    saw != b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_floats() {
        for ok in [
            "1", "1e3", "1_000", "0x1p-2", ".5", "1.", "-Inf", "nan", "1e-400",
        ] {
            assert!(is_go_float(ok), "{ok}");
        }
        for ko in ["", "abc", "1__0", "_1", "1_", "0x1", "1e400", "1e", "0b1"] {
            assert!(!is_go_float(ko), "{ko}");
        }
    }
}

/// Les plugins (`config.Plugins`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plugins {
    /// Clé `plugins` : nom → plugin.
    pub plugins: BTreeMap<String, Plugin>,
}
go_yaml_struct!(Plugins { plugins => "plugins" });

const K9S_PLUGINS_DIR: &str = "k9s/plugins";

fn is_yaml_file(name: &str) -> bool {
    let e = ext(name);
    e == ".yml" || e == ".yaml"
}

fn join_errors(mut errs: Vec<PluginError>) -> Result<(), PluginError> {
    match errs.len() {
        0 => Ok(()),
        1 => Err(errs.remove(0)),
        _ => Err(PluginError::Joined(errs)),
    }
}

impl Plugins {
    /// `NewPlugins`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `Load` : `plugins.yaml` global, celui du contexte (`path`), puis, si `load_extra`, les
    /// dossiers `k9s/plugins` de `XDG_DATA_DIRS`, `XDG_DATA_HOME` et `XDG_CONFIG_HOME`.
    /// Un fichier en erreur n'arrête pas les suivants.
    ///
    /// # Errors
    /// Toutes les erreurs rencontrées, jointes.
    pub fn load(
        &mut self,
        path: &str,
        load_extra: bool,
        locations: &Locations,
        validator: &Validator,
    ) -> Result<(), PluginError> {
        let mut errs = Vec::new();
        for p in [locations.plugins_file.as_str(), path] {
            if let Err(e) = self.load_file(p, validator) {
                errs.push(e);
            }
        }
        if load_extra {
            let x = &locations.xdg;
            let dirs = x.data_dirs.iter().chain([&x.data_home, &x.config_home]);
            for d in dirs {
                self.load_dir(&join(&[d, K9S_PLUGINS_DIR]), validator, &mut errs);
            }
        }
        join_errors(errs)
    }

    /// `load` : un fichier, sous l'une des trois formes acceptées par les schémas.
    ///
    /// # Errors
    /// Fichier illisible, refusé par les schémas, YAML invalide ou plugin invalide.
    pub fn load_file(&mut self, path: &str, validator: &Validator) -> Result<(), PluginError> {
        let bb = match fs::read(path) {
            Ok(bb) => bb,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        self.load_bytes(path, &bb, validator)
    }

    /// [`Self::load_file`] sur un contenu déjà lu. `path` donne le nom d'un plugin seul.
    ///
    /// # Errors
    /// Voir [`Self::load_file`].
    pub fn load_bytes(
        &mut self,
        path: &str,
        bb: &[u8],
        validator: &Validator,
    ) -> Result<(), PluginError> {
        let kind = validator.validate_plugins(bb).map_err(|err| {
            tracing::warn!(path, error = %err, "Plugin schema validation failed");
            PluginError::Schema {
                path: path.to_owned(),
                err,
            }
        })?;
        let yaml_err = |err| PluginError::Yaml {
            path: path.to_owned(),
            err,
        };
        match kind {
            SchemaKind::Plugin => {
                let mut o = Plugin::default();
                yaml::unmarshal(bb, &mut o).map_err(yaml_err)?;
                o.validate().map_err(|reason| PluginError::Invalid {
                    name: None,
                    path: path.to_owned(),
                    reason,
                })?;
                let b = base(path);
                let name = b.strip_suffix(ext(path).as_str()).unwrap_or(&b).to_owned();
                self.plugins.insert(name, o);
            }
            SchemaKind::Plugins | SchemaKind::PluginMulti => {
                let oo = if kind == SchemaKind::Plugins {
                    let mut oo = Self::default();
                    yaml::unmarshal(bb, &mut oo).map_err(yaml_err)?;
                    oo.plugins
                } else {
                    let mut oo: BTreeMap<String, Plugin> = BTreeMap::new();
                    yaml::unmarshal(bb, &mut oo).map_err(yaml_err)?;
                    oo
                };
                // L'ordre d'une map Go est aléatoire : avec un plugin invalide, les plugins
                // ajoutés avant l'erreur varient d'un lancement à l'autre. Ici, ordre des noms.
                for (k, plug) in oo {
                    plug.validate().map_err(|reason| PluginError::Invalid {
                        name: Some(k.clone()),
                        path: path.to_owned(),
                        reason,
                    })?;
                    self.plugins.insert(k, plug);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `loadDir` : parcourt le dossier (liens suivis, ordre alphabétique) et charge chaque
    /// fichier `.yml` ou `.yaml`.
    fn load_dir(&mut self, dir: &str, validator: &Validator, errs: &mut Vec<PluginError>) {
        if matches!(fs::metadata(dir), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return;
        }
        let walk = walkdir::WalkDir::new(dir)
            .follow_links(true)
            .sort_by_file_name();
        for entry in walk {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!(error = %e, "Error walking plugins dir - skipping node");
                    continue;
                }
            };
            let name = entry.file_name().to_string_lossy();
            if entry.file_type().is_dir() || !is_yaml_file(&name) {
                continue;
            }
            let path = entry.path().to_string_lossy().into_owned();
            if let Err(e) = self.load_file(&path, validator) {
                errs.push(e);
            }
        }
    }
}
