//! Substitution des variables dans les arguments des plugins : port de `internal/view/env.go`.

use std::{collections::BTreeMap, sync::LazyLock};

use regex::Regex;

/// `$XXX`, `$!XXX`, `${XXX}` ou `${!XXX}`. Le `\w` de Go est ASCII : on l'écrit en clair.
static ENV_RX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\$(!?)([0-9A-Za-z_\-]+))|(\$\{(!?)([0-9A-Za-z_\-%/: ]+)\})")
        .expect("regex constante")
});

/// Les variables disponibles pour un plugin, clés en majuscules (`NAMESPACE`, `COL-NAME`…).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Env(pub BTreeMap<String, String>);

impl Env {
    /// Remplace chaque variable connue par sa valeur ; une variable inconnue reste telle quelle.
    /// Avec `!`, une valeur booléenne est inversée.
    pub fn substitute(&self, arg: &str) -> String {
        let mut matches: Vec<(&str, &str, bool)> = ENV_RX
            .captures_iter(arg)
            .filter_map(|c| {
                let whole = c.get(0)?.as_str();
                let (bang, key) = if c.get(1).is_some() { (2, 3) } else { (5, 6) };
                Some((
                    whole,
                    c.get(key)?.as_str(),
                    c.get(bang).is_some_and(|m| m.as_str() == "!"),
                ))
            })
            .collect();
        // Les plus longues d'abord, pour que `$A` ne mange pas le début de `$AA`. Go trie avec
        // `sort.Slice` (non stable) mais par insertion, donc stable, jusqu'à 12 variables.
        matches.sort_by_key(|m| std::cmp::Reverse(m.0.len()));

        let mut out = arg.to_owned();
        for (whole, key, inverse) in matches {
            let Some(v) = self.0.get(&key.to_ascii_uppercase()) else {
                continue;
            };
            out = out.replace(whole, &normalize_bool(v, inverse));
        }
        out
    }
}

/// Go : si la valeur n'est pas un nombre (`strconv.ParseFloat`) mais un booléen
/// (`strconv.ParseBool`), elle est réécrite `true`/`false`, inversée avec `!`. Parmi les
/// booléens de `ParseBool`, seuls `1` et `0` sont des nombres : ils restent tels quels.
fn normalize_bool(v: &str, inverse: bool) -> String {
    let b = match v {
        "t" | "T" | "TRUE" | "true" | "True" => true,
        "f" | "F" | "FALSE" | "false" | "False" => false,
        _ => return v.to_owned(),
    };
    (b != inverse).to_string()
}
