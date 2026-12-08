//! Les arguments d'une ligne de commande : port de `internal/view/cmd/args.go`.
//!
//! Go les range dans une `map[string]string` ; ici un champ par clé connue, dans l'ordre
//! alphabétique des clés de Go, qui est l'ordre d'affichage.

use crate::{interpreter::Kind, text::go_lower};

pub(crate) const FILTER_FLAG: &str = "/";
pub(crate) const FUZZY_FLAG: &str = "-f";
pub(crate) const LABEL_FLAG: &str = "-l";
pub(crate) const CONTEXT_FLAG: &str = "@";
/// Ce qui fait d'un mot un sélecteur de labels.
pub(crate) const LABEL_FLAGS: [&str; 5] = ["=", "==", "!=", " in ", " notin "];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Args {
    pub context: Option<String>,
    pub filter: Option<String>,
    pub fuzzy: Option<String>,
    pub labels: Option<String>,
    pub ns: Option<String>,
    pub topic: Option<String>,
}

impl Args {
    /// `newArgs` : `kind` est celui de la commande, qui décide du sens des mots nus.
    pub fn parse(kind: Kind, words: &[String]) -> Self {
        let mut a = Self::default();
        let mut i = 0;
        while i < words.len() {
            let w = words[i].trim();
            if let Some(rest) = w.strip_prefix(FUZZY_FLAG) {
                if rest.is_empty() {
                    i += 1;
                    if let Some(next) = words.get(i) {
                        a.fuzzy = Some(go_lower(next.trim()));
                    }
                } else {
                    a.fuzzy = Some(go_lower(rest));
                }
            } else if let Some(rest) = w.strip_prefix(FILTER_FLAG) {
                if kind == Kind::Dir {
                    a.topic.get_or_insert_with(|| w.to_owned());
                } else {
                    a.filter = Some(go_lower(rest));
                }
            } else if let Some(rest) = w.strip_prefix(CONTEXT_FLAG) {
                a.context = Some(rest.to_owned());
            } else if w == LABEL_FLAG {
                // `-l` seul : le sélecteur qui suit est reconnu comme label. Un sélecteur entre
                // quotes est déplacé en fin de ligne : ne pas prendre le mot suivant.
            } else if w.starts_with(LABEL_FLAG) && is_label_arg(w) {
                a.labels = Some(w[LABEL_FLAG.len()..].to_owned());
            } else if is_label_arg(w) {
                a.labels = Some(w.to_owned());
            } else {
                match kind {
                    Kind::Context => a.context = Some(w.to_owned()),
                    Kind::Dir => {
                        a.topic.get_or_insert_with(|| w.to_owned());
                    }
                    Kind::Xray if a.topic.is_some() => a.ns = Some(go_lower(w)),
                    Kind::Xray => a.topic = Some(go_lower(w)),
                    _ => a.ns = Some(go_lower(w)),
                }
            }
            i += 1;
        }
        a
    }

    /// `Merge` : chaque argument présent dans `o` remplace le nôtre.
    pub fn merge(&mut self, o: &Self) {
        self.combine(o, |_| true);
    }

    /// `Amend` : seuls les arguments non vides de `o` remplacent les nôtres.
    pub fn amend(&mut self, o: &Self) {
        self.combine(o, |v| !v.is_empty());
    }

    fn combine(&mut self, o: &Self, keep: impl Fn(&str) -> bool) {
        let pairs = [
            (&mut self.context, &o.context),
            (&mut self.filter, &o.filter),
            (&mut self.fuzzy, &o.fuzzy),
            (&mut self.labels, &o.labels),
            (&mut self.ns, &o.ns),
            (&mut self.topic, &o.topic),
        ];
        for (mine, theirs) in pairs {
            if let Some(v) = theirs.as_deref().filter(|v| keep(v)) {
                *mine = Some(v.to_owned());
            }
        }
    }
}

/// `args.String()` : les valeurs décorées, triées par clé, jointes par une espace (une valeur
/// vide laisse donc une double espace, comme en Go).
impl std::fmt::Display for Args {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let decorated = [
            self.context.as_ref().map(|v| format!("{CONTEXT_FLAG}{v}")),
            self.filter.as_ref().map(|v| format!("{FILTER_FLAG}{v}")),
            self.fuzzy.as_ref().map(|v| format!("{FUZZY_FLAG} {v}")),
            self.labels.as_ref().map(|v| format!("'{v}'")),
            self.ns.clone(),
            self.topic.clone(),
        ];
        let parts: Vec<String> = decorated.into_iter().flatten().collect();
        f.write_str(&parts.join(" "))
    }
}

pub(crate) fn is_label_arg(arg: &str) -> bool {
    LABEL_FLAGS.iter().any(|f| arg.contains(f))
}
