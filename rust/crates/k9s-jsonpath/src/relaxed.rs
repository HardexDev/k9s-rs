//! `RelaxedJSONPathExpression` de kubectl (`pkg/cmd/get/customcolumn.go`), appelé par
//! `render/cust_col.go` sur chaque colonne de `views.yaml`.

use crate::error::Error;

/// Accepte `a.b`, `.a.b`, `{a.b}` et `{.a.b}`, et rend `{.a.b}`. Une chaîne vide reste vide.
///
/// C'est la regex `^\{\.?([^{}]+)\}$|^\.?([^{}]+)$` de kubectl : le point de tête est retiré
/// seulement s'il reste au moins un caractère après lui.
pub fn relaxed_expression(path: &str) -> Result<String, Error> {
    if path.is_empty() {
        return Ok(String::new());
    }
    let no_brace = |s: &str| !s.is_empty() && !s.contains(['{', '}']);
    let strip_dot = |s: &str| {
        s.strip_prefix('.')
            .filter(|r| !r.is_empty())
            .unwrap_or(s)
            .to_string()
    };
    let braced = path
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .filter(|s| no_brace(s));
    let field = match braced {
        Some(inner) => strip_dot(inner),
        None if no_brace(path) => strip_dot(path),
        None => {
            return Err(Error::new(
                "unexpected path string, expected a 'name1.name2' or '.name1.name2' or '{name1.name2}' or \
                 '{.name1.name2}'",
            ));
        }
    };
    Ok(format!("{{.{field}}}"))
}
