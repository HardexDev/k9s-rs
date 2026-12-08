//! Les fonctions de chaînes de Go dont Rust diffère.

/// `strings.ToLower` : rune par rune, sans les règles contextuelles de Rust (sigma final) et sans
/// les minuscules à plusieurs caractères (`İ` donne `i`, pas `i̇`).
pub(crate) fn go_lower(s: &str) -> String {
    s.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::go_lower;

    #[test]
    fn lowercases_rune_by_rune() {
        assert_eq!(go_lower("ÉTÉ"), "été");
        assert_eq!(go_lower("İ"), "i");
        assert_eq!(go_lower("ΟΔΟΣ"), "οδοσ");
    }
}
