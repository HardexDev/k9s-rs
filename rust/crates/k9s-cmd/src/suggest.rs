//! Complétion de la barre `:` et lecture de labels `k=v` : port de `internal/view/cmd/helpers.go`.

use std::collections::{BTreeMap, BTreeSet};

use crate::{interpreter::Interpreter, text::go_lower};

/// Le pseudo-namespace « tous » (`client.NamespaceAll`).
const NAMESPACE_ALL: &str = "all";

/// `a=b,c!=d` → `{a: b, c: d}`. Les paires mal formées sont ignorées ; `None` si aucune ne reste.
pub fn to_labels(s: &str) -> Option<BTreeMap<String, String>> {
    let labels: BTreeMap<String, String> = s.split(',').filter_map(split_kv).collect();
    (!labels.is_empty()).then_some(labels)
}

/// Le premier séparateur présent (`!=`, puis `==`, puis `=`) coupe la paire, à sa première
/// occurrence. Clé ou valeur vide : paire rejetée, sans essayer les autres séparateurs.
fn split_kv(s: &str) -> Option<(String, String)> {
    let sep = ["!=", "==", "="].into_iter().find(|sep| s.contains(sep))?;
    let (k, v) = s.split_once(sep)?;
    let (k, v) = (k.trim(), v.trim());
    (!k.is_empty() && !v.is_empty()).then(|| (k.to_owned(), v.to_owned()))
}

/// Si `suggest` prolonge `command`, la fin à ajouter.
pub fn should_add_suggest<'a>(command: &str, suggest: &'a str) -> Option<&'a str> {
    if command == suggest {
        return None;
    }
    suggest.strip_prefix(command)
}

/// Les fins possibles du namespace ou du contexte en cours de saisie, triées.
pub fn suggest_sub_command(
    command: &str,
    namespaces: &BTreeSet<String>,
    contexts: &[String],
) -> Vec<String> {
    let p = Interpreter::new(command);
    let mut suggests = if p.is_cow_cmd()
        || p.is_help_cmd()
        || p.is_alias_cmd()
        || p.is_bail_cmd()
        || p.is_dir_cmd()
    {
        Vec::new()
    } else if p.is_xray_cmd() {
        match p.xray_args() {
            Some((_, ns)) if !ns.is_empty() => complete_ns(ns, namespaces),
            _ => Vec::new(),
        }
    } else if p.is_context_cmd() {
        p.context_arg()
            .map(|n| complete_ctx(command, n, contexts))
            .unwrap_or_default()
    } else if p.has_ns() {
        let by_ctx = p
            .has_context()
            .map(|n| complete_ctx(command, n, contexts))
            .unwrap_or_default();
        if by_ctx.is_empty() {
            p.ns_arg()
                .map(|ns| complete_ns(ns, namespaces))
                .unwrap_or_default()
        } else {
            by_ctx
        }
    } else {
        p.has_context()
            .map(|n| complete_ctx(command, n, contexts))
            .unwrap_or_default()
    };
    suggests.sort();
    suggests
}

fn complete_ns(s: &str, namespaces: &BTreeSet<String>) -> Vec<String> {
    let s = go_lower(s);
    std::iter::once(NAMESPACE_ALL)
        .chain(namespaces.iter().map(String::as_str))
        .filter_map(|ns| should_add_suggest(&s, ns))
        .map(str::to_owned)
        .collect()
}

/// Sans rien de saisi après la commande, la suggestion commence par une espace.
fn complete_ctx(command: &str, s: &str, contexts: &[String]) -> Vec<String> {
    let lead = if s.is_empty() && !command.ends_with(' ') {
        " "
    } else {
        ""
    };
    contexts
        .iter()
        .filter_map(|c| should_add_suggest(s, c))
        .map(|sfx| format!("{lead}{sfx}"))
        .collect()
}
