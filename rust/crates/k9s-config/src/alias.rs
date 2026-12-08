//! Alias de commandes (`alias.go`) : alias intégrés, `aliases.yaml` global et par contexte.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;

use crate::paths::{DEFAULT_DIR_MOD, Locations, ensure_dir_path, write_file};
use crate::schema::{SchemaKind, Validator};
use crate::yaml::{self, Decoder, GoDecode, GoEncode, Node, Out, YamlError};

/// Erreurs de chargement des alias.
#[derive(Debug, thiserror::Error)]
pub enum AliasError {
    /// Fichier illisible.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// YAML illisible.
    #[error(transparent)]
    Yaml(#[from] YamlError),
}

/// Alias → GVR (ou autre alias), sous forme de chaîne (`config.Aliases`).
///
/// En Go, la valeur est un `*client.GVR` internalisé ; `NewGVR(s).String()` rend `s`, donc la
/// chaîne suffit ici. L'appelant décide si c'est une ressource k8s (voir [`Self::resolve`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Aliases {
    /// Clé `aliases`.
    pub alias: BTreeMap<String, String>,
}

/// Valeur d'un alias : `GVR.UnmarshalYAML` prend `n.Value` sans contrôle de type (texte d'un
/// scalaire, chaîne vide pour un mapping ou une séquence).
///
/// En Go, une valeur `null` laisse un pointeur nil dans la map et `LoadFile` panique ensuite ;
/// ici elle devient la chaîne vide.
fn gvr_text(n: &Node) -> String {
    match n {
        Node::Scalar(s) if !n.is_null() => s.value.clone(),
        _ => String::new(),
    }
}

impl GoDecode for Aliases {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        let Some(items) = d.mapping(n, "Aliases") else {
            return false;
        };
        let mut done = false;
        for (k, v) in items {
            if d.failed() {
                return false;
            }
            if d.key(k).as_deref() != Some("aliases") {
                continue;
            }
            if done {
                d.duplicate_field("aliases", "Aliases");
                continue;
            }
            done = true;
            if v.is_null() {
                self.alias.clear();
                continue;
            }
            let Some(entries) = d.mapping(v, "config.Alias") else {
                continue;
            };
            for (ek, ev) in entries {
                if let Some(key) = d.key(ek) {
                    self.alias.insert(key, gvr_text(ev));
                }
            }
        }
        true
    }
}

impl GoEncode for Aliases {
    fn go_encode(&self) -> Out {
        Out::Map(vec![("aliases".into(), self.alias.go_encode())])
    }

    fn is_zero(&self) -> bool {
        self.alias.is_empty()
    }
}

/// Alias intégrés (`loadDefaultAliases`) : GVR suivi de ses alias.
const DEFAULT_ALIASES: &[(&str, &[&str])] = &[
    ("help", &["h", "?"]),
    ("quit", &["q", "q!", "qa", "Q"]),
    ("aliases", &["alias", "a"]),
    ("helm", &["charts", "chart", "hm"]),
    ("dirs", &["dir", "d"]),
    ("contexts", &["context", "ctx"]),
    ("users", &["user", "usr"]),
    ("groups", &["group", "grp"]),
    ("portforwards", &["portforward", "pf"]),
    ("benchmarks", &["benchmark", "bench"]),
    ("screendumps", &["screendump", "sd"]),
    ("pulses", &["pulse", "pu", "hz"]),
    ("xrays", &["xray", "x"]),
    ("workloads", &["workload", "wk"]),
];

impl Aliases {
    /// `NewAliases`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `AliasesFor` : les alias qui pointent vers `gvr`.
    #[must_use]
    pub fn aliases_for(&self, gvr: &str) -> BTreeSet<String> {
        self.alias
            .iter()
            .filter(|(_, g)| *g == gvr)
            .map(|(a, _)| a.clone())
            .collect()
    }

    /// `ShortNames` : GVR → alias (dans l'ordre des alias).
    #[must_use]
    pub fn short_names(&self) -> BTreeMap<String, Vec<String>> {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (a, g) in &self.alias {
            m.entry(g.clone()).or_default().push(a.clone());
        }
        m
    }

    /// `Clear`.
    pub fn clear(&mut self) {
        self.alias.clear();
    }

    /// `Get`.
    #[must_use]
    pub fn get(&self, alias: &str) -> Option<&str> {
        self.alias.get(alias).map(String::as_str)
    }

    /// `Define` : ajoute les alias absents (jamais l'alias vide).
    pub fn define(&mut self, gvr: &str, aliases: &[&str]) {
        for a in aliases {
            if !a.is_empty() && !self.alias.contains_key(*a) {
                self.alias.insert((*a).to_owned(), gvr.to_owned());
            }
        }
    }

    fn declare(&mut self, gvr: &str, aliases: &[&str]) {
        self.alias.insert(gvr.to_owned(), gvr.to_owned());
        for a in aliases {
            self.alias.insert((*a).to_owned(), gvr.to_owned());
        }
    }

    /// `loadDefaultAliases`.
    pub fn load_default_aliases(&mut self) {
        for (gvr, aa) in DEFAULT_ALIASES {
            self.declare(gvr, aa);
        }
    }

    /// `Load` : alias intégrés, `aliases.yaml` global (créé depuis le modèle s'il manque), puis
    /// le fichier `path` du contexte.
    ///
    /// # Errors
    /// Fichier illisible ou YAML invalide.
    pub fn load(
        &mut self,
        path: &str,
        locations: &Locations,
        validator: &Validator,
    ) -> Result<(), AliasError> {
        self.load_default_aliases();
        let global = locations.ensure_aliases_cfg_file().unwrap_or_else(|e| {
            tracing::error!(error = %e, "Unable to gen config aliases");
            String::new()
        });
        self.load_file(&global, validator)?;
        self.load_file(path, validator)
    }

    /// `LoadFile` : décode le fichier par-dessus les alias existants. Le schéma n'est qu'un
    /// avertissement.
    ///
    /// # Errors
    /// Fichier illisible ou YAML invalide (les alias peuvent alors être décodés en partie).
    pub fn load_file(&mut self, path: &str, validator: &Validator) -> Result<(), AliasError> {
        let bb = match fs::read(path) {
            Ok(bb) => bb,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if let Err(e) = validator.validate(SchemaKind::Aliases, &bb) {
            tracing::warn!(error = %e, "Aliases validation failed");
        }
        yaml::unmarshal(&bb, self)?;
        Ok(())
    }

    /// `Resolve` : résout la commande de `p`, récursivement à travers les alias, et réécrit la
    /// ligne de `p` avec le GVR trouvé. `is_k8s_res` est `GVR.IsK8sRes` (dans `k9s-kube`).
    ///
    /// Une boucle d'alias (`a: b`, `b: a`) fait tourner le Go sans fin ; ici la résolution
    /// s'arrête au premier alias déjà vu et renvoie `None`.
    pub fn resolve(
        &self,
        p: &mut k9s_cmd::Interpreter,
        is_k8s_res: impl Fn(&str) -> bool,
    ) -> Option<String> {
        let mut gvr = self.get(p.cmd())?.to_owned();
        if is_k8s_res(&gvr) {
            let line = p.line().replacen(p.cmd(), &gvr, 1);
            let alias = p.cmd().to_owned();
            p.reset(&line, &alias);
            return Some(gvr);
        }
        let mut seen = BTreeSet::new();
        while !is_k8s_res(&gvr) {
            if !seen.insert(gvr.clone()) {
                return None;
            }
            let mut ap = k9s_cmd::Interpreter::new(&gvr);
            gvr = self.get(ap.cmd())?.to_owned();
            ap.merge(p);
            let line = ap.line().replacen(ap.cmd(), &gvr, 1);
            let alias = ap.cmd().to_owned();
            p.reset(&line, &alias);
        }
        Some(gvr)
    }

    /// `Save` : écrit `aliases.yaml` global.
    ///
    /// # Errors
    /// Erreur d'écriture.
    pub fn save(&self, locations: &Locations) -> io::Result<()> {
        self.save_to(&locations.aliases_file)
    }

    /// `saveAliases`.
    ///
    /// # Errors
    /// Erreur d'écriture.
    pub fn save_to(&self, path: &str) -> io::Result<()> {
        ensure_dir_path(path, DEFAULT_DIR_MOD)?;
        write_file(path, yaml::marshal(self).as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn define_keeps_existing() {
        let mut a = Aliases::new();
        a.define("v1/pods", &["po", "pod", ""]);
        a.define("v1/services", &["po", "svc"]);
        assert_eq!(a.get("po"), Some("v1/pods"));
        assert_eq!(a.get("svc"), Some("v1/services"));
        assert_eq!(a.get(""), None);
        assert_eq!(
            a.aliases_for("v1/pods").into_iter().collect::<Vec<_>>(),
            ["po", "pod"]
        );
    }

    #[test]
    fn alias_cycle_stops() {
        let mut a = Aliases::new();
        a.define("b", &["a"]);
        a.define("a", &["b"]);
        let mut p = k9s_cmd::Interpreter::new("a");
        assert_eq!(a.resolve(&mut p, |s| s.contains('/')), None);
    }

    #[test]
    fn odd_values_are_raw_text() {
        let mut a = Aliases::new();
        yaml::unmarshal(b"aliases:\n  n: 1\n  m: {a: b}\n  s: [x]\n", &mut a).unwrap_or_default();
        assert_eq!(a.get("n"), Some("1"));
        assert_eq!(a.get("m"), Some(""));
        assert_eq!(a.get("s"), Some(""));
    }
}
