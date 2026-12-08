//! L'interpréteur de la barre `:` : port de `internal/view/cmd/interpreter.go`.

use std::sync::LazyLock;

use regex::Regex;

use crate::{
    args::{Args, CONTEXT_FLAG},
    labels::{Selector, SelectorError},
    text::go_lower,
};

/// `^can\s+([ugs]):\s*([\w-:]+)\s*$`, avec les classes ASCII de Go écrites en clair.
static RBAC_RX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^can[\t\n\x0C\r ]+([ugs]):[\t\n\x0C\r ]*([0-9A-Za-z_\-:]+)[\t\n\x0C\r ]*$")
        .expect("regex constante")
});

/// Les familles de commandes que l'interpréteur reconnaît. Go en fait des ensembles disjoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Cow,
    Rbac,
    Context,
    Namespace,
    Dir,
    Bail,
    Help,
    Alias,
    Xray,
    Other,
}

impl Kind {
    fn of(cmd: &str) -> Self {
        match cmd {
            "cow" => Self::Cow,
            "can" => Self::Rbac,
            "ctx" | "context" | "contexts" => Self::Context,
            "ns" | "namespace" | "namespaces" => Self::Namespace,
            "dir" | "dirs" | "d" | "ls" => Self::Dir,
            "q" | "q!" | "qa" | "Q" | "quit" | "exit" => Self::Bail,
            "?" | "h" | "help" => Self::Help,
            "a" | "alias" | "aliases" => Self::Alias,
            "x" | "xr" | "xray" => Self::Xray,
            _ => Self::Other,
        }
    }
}

/// Une ligne saisie dans la barre `:`, découpée en commande et arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interpreter {
    line: String,
    cmd: String,
    aliases: Vec<String>,
    args: Args,
}

impl Interpreter {
    pub fn new(line: &str) -> Self {
        Self::with_aliases(line, Vec::new())
    }

    pub fn with_aliases(line: &str, aliases: Vec<String>) -> Self {
        let mut c = Self {
            line: line.to_owned(),
            cmd: String::new(),
            aliases,
            args: Args::default(),
        };
        c.grok();
        c
    }

    /// Découpe `line`. Une ligne vide laisse la commande et les arguments précédents en place.
    fn grok(&mut self) {
        let Some(first) = self.line.split_whitespace().next() else {
            return;
        };
        self.cmd = go_lower(first);

        let mut rest = self.line.replacen(first, "", 1).trim().to_owned();
        let mut labels = String::new();
        if rest.contains('\'') {
            match quote_indices(&rest) {
                Some((start, end)) => {
                    labels = rest[start + 1..end].to_owned();
                    rest = rest
                        .replacen(&format!("'{labels}'"), "", 1)
                        .trim()
                        .to_owned();
                }
                None => {
                    tracing::error!(line = %self.line, "Unmatched single quote in command line");
                    rest.clear();
                }
            }
        }
        let mut words: Vec<String> = rest.split_whitespace().map(str::to_owned).collect();
        if !labels.is_empty() {
            words.push(labels);
        }
        self.args = Args::parse(self.kind(), &words);
    }

    fn kind(&self) -> Kind {
        Kind::of(&self.cmd)
    }

    /// Remplace le namespace de la ligne par `ns`, ou l'ajoute.
    pub fn switch_ns(&mut self, ns: &str) {
        if let Some(old) = self.ns_arg() {
            let line = self.line.replacen(&format!(" {old}"), &format!(" {ns}"), 1);
            self.reset(line.trim(), "");
            return;
        }
        if !ns.is_empty() {
            let line = format!("{} {ns}", self.line.trim());
            self.reset(&line, "");
        }
    }

    pub fn clear_ns(&mut self) {
        self.switch_ns("");
    }

    /// Prend la commande de `p` et lui ajoute ses arguments, sans relire la ligne.
    pub fn merge(&mut self, p: &Self) {
        self.cmd.clone_from(&p.cmd);
        self.args.merge(&p.args);
        self.line = format!("{} {}", self.cmd, self.args);
    }

    /// Comme `merge`, mais seuls les arguments non vides de `p` comptent et la ligne ne change pas.
    pub fn amend(&mut self, p: &Self) {
        self.cmd.clone_from(&p.cmd);
        self.args.amend(&p.args);
    }

    /// Relit une nouvelle ligne ; `alias`, s'il diffère de la commande, rejoint les alias.
    pub fn reset(&mut self, line: &str, alias: &str) -> &mut Self {
        line.clone_into(&mut self.line);
        self.grok();
        if !alias.is_empty() && alias != self.cmd && !self.aliases.iter().any(|a| a == alias) {
            self.aliases.push(alias.to_owned());
        }
        self
    }

    pub fn cmd(&self) -> &str {
        &self.cmd
    }

    pub fn aliases(&self) -> &[String] {
        &self.aliases
    }

    /// La ligne sans la première occurrence de la commande.
    pub fn args(&self) -> String {
        self.line.replacen(&self.cmd, "", 1).trim().to_owned()
    }

    pub fn line(&self) -> &str {
        self.line.trim()
    }

    pub fn is_blank(&self) -> bool {
        self.line.is_empty()
    }

    pub fn has_ns(&self) -> bool {
        self.ns_arg().is_some()
    }

    pub fn is_cow_cmd(&self) -> bool {
        self.kind() == Kind::Cow
    }
    pub fn is_help_cmd(&self) -> bool {
        self.kind() == Kind::Help
    }
    pub fn is_bail_cmd(&self) -> bool {
        self.kind() == Kind::Bail
    }
    pub fn is_alias_cmd(&self) -> bool {
        self.kind() == Kind::Alias
    }
    pub fn is_xray_cmd(&self) -> bool {
        self.kind() == Kind::Xray
    }
    pub fn is_context_cmd(&self) -> bool {
        self.kind() == Kind::Context
    }
    pub fn is_namespace_cmd(&self) -> bool {
        self.kind() == Kind::Namespace
    }
    pub fn is_dir_cmd(&self) -> bool {
        self.kind() == Kind::Dir
    }
    pub fn is_rbac_cmd(&self) -> bool {
        self.kind() == Kind::Rbac
    }

    /// Le contexte visé : pour `ctx`, ou dès que la ligne contient `@`. Peut être vide.
    pub fn context_arg(&self) -> Option<&str> {
        (self.is_context_cmd() || self.line.contains(CONTEXT_FLAG))
            .then(|| self.args.context.as_deref().unwrap_or(""))
    }

    /// Go : `ResetContextArg` supprime la clé `@` au lieu de `context`, et ne fait donc rien.
    /// Conservé tel quel (ADR-003) ; voir `internal/view/app.go`, `switchContext`.
    pub fn reset_context_arg(&mut self) {}

    pub fn dir_arg(&self) -> Option<&str> {
        if !self.is_dir_cmd() {
            return None;
        }
        non_empty(&self.args.topic)
    }

    /// Le message de `cow`.
    pub fn cow_arg(&self) -> Option<&str> {
        if !self.is_cow_cmd() {
            return None;
        }
        non_empty(&self.args.ns)
    }

    /// `can u:alice` : le sujet (`u`, `g` ou `s`) et son nom.
    pub fn rbac_args(&self) -> Option<(&str, &str)> {
        if !self.is_rbac_cmd() {
            return None;
        }
        let c = RBAC_RX.captures(&self.line)?;
        Some((c.get(1)?.as_str(), c.get(2)?.as_str()))
    }

    /// `xray <ressource> [ns]`.
    pub fn xray_args(&self) -> Option<(&str, &str)> {
        if !self.is_xray_cmd() {
            return None;
        }
        Some((
            self.args.topic.as_deref()?,
            self.args.ns.as_deref().unwrap_or(""),
        ))
    }

    pub fn filter_arg(&self) -> Option<&str> {
        non_empty(&self.args.filter)
    }

    pub fn fuzzy_arg(&self) -> Option<&str> {
        non_empty(&self.args.fuzzy)
    }

    pub fn ns_arg(&self) -> Option<&str> {
        non_empty(&self.args.ns)
    }

    pub fn has_context(&self) -> Option<&str> {
        non_empty(&self.args.context)
    }

    /// Le sélecteur de labels ; sans sélecteur, un sélecteur vide qui accepte tout.
    pub fn labels_selector(&self) -> Result<Selector, SelectorError> {
        Selector::parse(self.args.labels.as_deref().unwrap_or(""))
    }
}

fn non_empty(v: &Option<String>) -> Option<&str> {
    v.as_deref().filter(|v| !v.is_empty())
}

/// Les positions (en octets) des deux premières quotes simples.
fn quote_indices(s: &str) -> Option<(usize, usize)> {
    let mut it = s.match_indices('\'').map(|(i, _)| i);
    Some((it.next()?, it.next()?))
}
