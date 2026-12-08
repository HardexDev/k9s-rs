//! Les classes Unicode de Go (`unicode.IsLetter`, `IsDigit`, `IsPrint`) : les catégories générales
//! de Unicode, que la bibliothèque standard de Rust n'expose pas.

use std::sync::LazyLock;

use regex::Regex;

static LETTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A\p{L}\z").expect("regex constante"));
static DIGIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A\p{Nd}\z").expect("regex constante"));
static PRINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[\p{L}\p{M}\p{N}\p{P}\p{S}]\z").expect("regex constante"));

fn matches(rx: &Regex, c: char) -> bool {
    rx.is_match(c.encode_utf8(&mut [0; 4]))
}

/// `unicode.IsLetter` : catégorie L.
pub(crate) fn is_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || (!c.is_ascii() && matches(&LETTER, c))
}

/// `unicode.IsDigit` : catégorie Nd.
pub(crate) fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || (!c.is_ascii() && matches(&DIGIT, c))
}

/// `strconv.IsPrint` : lettres, marques, nombres, ponctuation, symboles et l'espace ASCII.
pub(crate) fn is_print(c: char) -> bool {
    if c.is_ascii() {
        return (' '..='~').contains(&c);
    }
    matches(&PRINT, c)
}

/// `fmt.Sprintf("%#U", c)` : `U+0021 '!'`, sans le caractère s'il n'est pas imprimable.
pub(crate) fn sharp_u(c: char) -> String {
    let code = format!("U+{:04X}", u32::from(c));
    if is_print(c) {
        format!("{code} '{c}'")
    } else {
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_de_go() {
        assert!(is_letter('é') && is_letter('ª') && !is_letter('½') && !is_letter('Ⅻ'));
        assert!(is_digit('٣') && !is_digit('½') && !is_digit('²'));
        assert!(is_print('́') && !is_print('\u{a0}') && !is_print('\u{ad}') && !is_print('\t'));
        assert_eq!(sharp_u('!'), "U+0021 '!'");
        assert_eq!(sharp_u('\t'), "U+0009");
        assert_eq!(sharp_u('😀'), "U+1F600 '😀'");
    }
}
