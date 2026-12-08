//! Colonnes et tri personnalisés par vue (`views.go`, `views.yaml`).

use std::collections::BTreeMap;
use std::fs;
use std::io;

use crate::go_yaml_struct;
use crate::kube;
use crate::schema::{SchemaKind, Validator};
use crate::yaml::{self, YamlError};

/// Erreurs de chargement des vues.
#[derive(Debug, thiserror::Error)]
pub enum ViewError {
    /// Fichier illisible.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// YAML illisible : rien n'est remplacé.
    #[error(transparent)]
    Yaml(#[from] YamlError),
}

/// Réglages d'une vue (`config.ViewSetting`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewSetting {
    /// Colonnes affichées.
    pub columns: Vec<String>,
    /// Tri : `colonne:asc|desc`.
    pub sort_column: String,
}
go_yaml_struct!(ViewSetting { columns => "columns", sort_column => "sortColumn" });

impl ViewSetting {
    /// `HasCols`.
    #[must_use]
    pub fn has_cols(&self) -> bool {
        !self.columns.is_empty()
    }

    /// `IsBlank`.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.columns.is_empty() && self.sort_column.is_empty()
    }

    /// `SortCol` : nom de la colonne et sens croissant.
    ///
    /// # Errors
    /// Pas de tri, ou tri sans `:`.
    pub fn sort_col(&self) -> Result<(&str, bool), String> {
        if self.sort_column.is_empty() {
            return Err("no sort column specified".into());
        }
        let mut tt = self.sort_column.split(':');
        match (tt.next(), tt.next()) {
            (Some(name), Some(dir)) => Ok((name, dir == "asc")),
            _ => Err(format!(
                "invalid sort column spec: {:?}. must be col-name:asc|desc",
                self.sort_column
            )),
        }
    }
}

/// Les réglages de vues (`config.CustomView`).
///
/// Les écouteurs du Go (`AddListener`, `fireConfigChanged`) sont remplacés par
/// [`Self::view_setting_for`] : l'appelant demande le réglage de sa vue après chaque chargement.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomView {
    /// Clé `views` : commande, GVR ou `gvr@regex-ns` → réglage.
    pub views: BTreeMap<String, ViewSetting>,
}
go_yaml_struct!(CustomView { views => "views" });

impl CustomView {
    /// `NewCustomView`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `Reset`.
    pub fn reset(&mut self) {
        self.views.clear();
    }

    /// `Load` : remplace les réglages par ceux du fichier.
    ///
    /// # Errors
    /// Fichier illisible ou YAML invalide.
    pub fn load(&mut self, path: &str, validator: &Validator) -> Result<(), ViewError> {
        let bb = match fs::read(path) {
            Ok(bb) => bb,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if let Err(e) = validator.validate(SchemaKind::Views, &bb) {
            tracing::warn!(path, error = %e, "Validation failed. Please update your config and restart!");
        }
        let mut cv = Self::default();
        yaml::unmarshal(&bb, &mut cv)?;
        self.views = cv.views;
        Ok(())
    }

    /// Choix de l'écouteur notifié par `fireConfigChanged` : parmi les commandes écoutées
    /// (`(commande, namespace)`), celles sans `/` d'abord puis par ordre alphabétique, la première
    /// qui a un réglage. Sinon la dernière, avec `None`.
    #[must_use]
    pub fn fire_target<'a>(
        &self,
        listeners: &'a [(String, String)],
    ) -> Option<(&'a str, Option<ViewSetting>)> {
        let mut cmds: Vec<&(String, String)> = listeners.iter().collect();
        cmds.sort_by(|(a, _), (b, _)| {
            (a.contains('/'), a.as_str()).cmp(&(b.contains('/'), b.as_str()))
        });
        let mut victim = None;
        for (cmd, ns) in cmds {
            if let Some(vs) = self.view_setting_for(cmd, ns) {
                return (!cmd.is_empty()).then_some((cmd.as_str(), Some(vs)));
            }
            victim = Some((cmd.as_str(), None));
        }
        victim.filter(|(c, _)| !c.is_empty())
    }

    /// `getVS` : réglage d'une vue pour un GVR (ou une commande) et un namespace.
    #[must_use]
    pub fn view_setting_for(&self, gvr: &str, ns: &str) -> Option<ViewSetting> {
        let ns = if kube::is_all_namespaces(ns) {
            kube::NAMESPACE_ALL
        } else {
            ns
        };
        let k = gvr;
        for key in self.views.keys().rev() {
            if !key.starts_with(gvr) && !gvr.starts_with(key.as_str()) {
                continue;
            }
            if key.contains('@') {
                let tt: Vec<&str> = key.split('@').collect();
                if tt.len() != 2 {
                    continue;
                }
                let mut nsk = gvr.to_owned();
                if !ns.is_empty() {
                    nsk.push('@');
                    nsk.push_str(ns);
                }
                if regex::Regex::new(tt[1]).is_ok_and(|rx| rx.is_match(&nsk)) {
                    return self.views.get(key).cloned();
                }
                continue;
            }
            if k.starts_with(key.as_str()) {
                let kk: Vec<&str> = k.split_whitespace().collect();
                if kk.len() == 2 {
                    if let Some(v) = self.views.get(&format!("{}@{}", kk[0], kk[1])) {
                        return Some(v.clone());
                    }
                    if key == kk[0] {
                        return self.views.get(key).cloned();
                    }
                }
                return self.views.get(key).cloned();
            }
            if key == k {
                return self.views.get(key).cloned();
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_col() {
        let vs = |s: &str| ViewSetting {
            sort_column: s.into(),
            ..ViewSetting::default()
        };
        assert_eq!(vs("AGE:asc").sort_col(), Ok(("AGE", true)));
        assert_eq!(vs("AGE:desc").sort_col(), Ok(("AGE", false)));
        assert_eq!(vs("AGE:x:y").sort_col(), Ok(("AGE", false)));
        assert!(vs("AGE").sort_col().is_err());
        assert!(vs("").sort_col().is_err());
        assert!(vs("").is_blank());
    }

    #[test]
    fn regex_and_exact_lookup() {
        let mut cv = CustomView::new();
        for (k, c) in [("v1/pods@kube-.*", "A"), ("v1/pods", "B")] {
            cv.views.insert(
                k.into(),
                ViewSetting {
                    columns: vec![c.into()],
                    ..ViewSetting::default()
                },
            );
        }
        let col = |g: &str, ns: &str| cv.view_setting_for(g, ns).map(|v| v.columns[0].clone());
        assert_eq!(col("v1/pods", "kube-system").as_deref(), Some("A"));
        assert_eq!(col("v1/pods", "default").as_deref(), Some("B"));
        assert_eq!(col("v1/services", ""), None);
    }
}
