//! Port de `resolve.go` de yaml.v3 : type implicite d'un scalaire, et formatage des flottants
//! (`strconv.FormatFloat(f, 'g', -1, bits)`).

pub(crate) const NULL_TAG: &str = "!!null";
pub(crate) const BOOL_TAG: &str = "!!bool";
pub(crate) const STR_TAG: &str = "!!str";
pub(crate) const INT_TAG: &str = "!!int";
pub(crate) const FLOAT_TAG: &str = "!!float";
pub(crate) const TIMESTAMP_TAG: &str = "!!timestamp";
pub(crate) const BINARY_TAG: &str = "!!binary";
pub(crate) const MERGE_TAG: &str = "!!merge";

/// Valeur résolue d'un scalaire.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolved {
    /// `null`, `~`, vide.
    Null,
    /// Booléen YAML 1.2.
    Bool(bool),
    /// Entier signé.
    Int(i64),
    /// Entier non signé au-delà de `i64::MAX`.
    Uint(u64),
    /// Flottant.
    Float(f64),
    /// Chaîne (y compris `<<`).
    Str(String),
    /// Date (`time.Time` en Go) ; on garde le texte.
    Timestamp(String),
}

fn resolvable(tag: &str) -> bool {
    matches!(
        tag,
        "" | STR_TAG | BOOL_TAG | INT_TAG | FLOAT_TAG | NULL_TAG | TIMESTAMP_TAG
    )
}

fn from_map(s: &str) -> Option<(&'static str, Resolved)> {
    Some(match s {
        "true" | "True" | "TRUE" => (BOOL_TAG, Resolved::Bool(true)),
        "false" | "False" | "FALSE" => (BOOL_TAG, Resolved::Bool(false)),
        "" | "~" | "null" | "Null" | "NULL" => (NULL_TAG, Resolved::Null),
        ".nan" | ".NaN" | ".NAN" => (FLOAT_TAG, Resolved::Float(f64::NAN)),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => {
            (FLOAT_TAG, Resolved::Float(f64::INFINITY))
        }
        "-.inf" | "-.Inf" | "-.INF" => (FLOAT_TAG, Resolved::Float(f64::NEG_INFINITY)),
        "<<" => (MERGE_TAG, Resolved::Str("<<".to_owned())),
        _ => return None,
    })
}

/// Équivalent de `resolve(tag, in)` de yaml.v3. Renvoie le tag court résolu et la valeur.
///
/// # Errors
/// Le message de `failf` quand un tag explicite contredit la valeur (`!!int abc`).
pub fn resolve(tag: &str, input: &str) -> Result<(String, Resolved), String> {
    let tag = super::node::short_tag(tag);
    if !resolvable(&tag) {
        return Ok((tag, Resolved::Str(input.to_owned())));
    }
    let (rtag, out) = resolve_plain(&tag, input);
    match tag.as_str() {
        t if t.is_empty() || t == rtag || t == STR_TAG || t == BINARY_TAG => Ok((rtag.into(), out)),
        FLOAT_TAG if rtag == INT_TAG => match out {
            #[allow(clippy::cast_precision_loss)]
            Resolved::Int(v) => Ok((FLOAT_TAG.into(), Resolved::Float(v as f64))),
            _ => Err(format!("cannot decode {rtag} `{input}` as a {tag}")),
        },
        _ => Err(format!("cannot decode {rtag} `{input}` as a {tag}")),
    }
}

fn resolve_plain(tag: &str, input: &str) -> (&'static str, Resolved) {
    let hint = match input.as_bytes().first() {
        None => b'N',
        Some(b'+' | b'-') => b'S',
        Some(b'0'..=b'9') => b'D',
        Some(b'y' | b'Y' | b'n' | b'N' | b't' | b'T' | b'f' | b'F' | b'o' | b'O' | b'~') => b'M',
        Some(b'.') => b'.',
        Some(_) => 0,
    };
    if hint != 0 && tag != STR_TAG && tag != BINARY_TAG {
        if let Some(r) = from_map(input) {
            return r;
        }
        match hint {
            b'.' => {
                if let Some(f) = go_parse_float(input) {
                    return (FLOAT_TAG, Resolved::Float(f));
                }
            }
            b'D' | b'S' => {
                if (tag.is_empty() || tag == TIMESTAMP_TAG) && is_timestamp(input) {
                    return (TIMESTAMP_TAG, Resolved::Timestamp(input.to_owned()));
                }
                let plain = input.replace('_', "");
                if let Some(v) = go_parse_int(&plain) {
                    return (INT_TAG, Resolved::Int(v));
                }
                if let Some(v) = go_parse_uint(&plain) {
                    return (INT_TAG, Resolved::Uint(v));
                }
                if is_yaml_style_float(&plain)
                    && let Some(f) = go_parse_float(&plain)
                {
                    return (FLOAT_TAG, Resolved::Float(f));
                }
                // Les branches 0b/0o de yaml.v3 sont couvertes par ParseInt en base 0,
                // sauf les formes négatives -0b / -0o.
                for (prefix, radix) in [("-0b", 2), ("-0o", 8)] {
                    if let Some(rest) = plain.strip_prefix(prefix)
                        && !rest.starts_with(['+', '-'])
                        && let Ok(v) = i64::from_str_radix(&format!("-{rest}"), radix)
                    {
                        return (INT_TAG, Resolved::Int(v));
                    }
                }
            }
            _ => {}
        }
    }
    (STR_TAG, Resolved::Str(input.to_owned()))
}

/// `strconv.ParseFloat(s, 64)` limité aux formes décimales ; `None` en cas de dépassement.
fn go_parse_float(s: &str) -> Option<f64> {
    if s.contains('_')
        || s.chars()
            .any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E')
    {
        return None;
    }
    let f: f64 = s.parse().ok()?;
    f.is_finite().then_some(f)
}

fn is_yaml_style_float(s: &str) -> bool {
    // ^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$
    let b = s.as_bytes();
    let mut i = 0;
    if matches!(b.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    if b.get(i) == Some(&b'.') {
        i += 1;
        if digits(&mut i) == 0 {
            return false;
        }
    } else {
        if digits(&mut i) == 0 {
            return false;
        }
        if b.get(i) == Some(&b'.') {
            i += 1;
            digits(&mut i);
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

/// Base et chiffres de `strconv.ParseInt(s, 0, …)` (sans signe).
fn split_base(s: &str) -> Option<(u32, &str)> {
    let lower = |p: &str| s.len() >= 2 && s[..2].eq_ignore_ascii_case(p);
    let (radix, digits) = if lower("0x") {
        (16, &s[2..])
    } else if lower("0o") {
        (8, &s[2..])
    } else if lower("0b") {
        (2, &s[2..])
    } else if s.len() > 1 && s.starts_with('0') {
        (8, &s[1..])
    } else {
        (10, s)
    };
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    Some((radix, digits))
}

/// `strconv.ParseInt(s, 0, 64)`.
pub(crate) fn go_parse_int(s: &str) -> Option<i64> {
    let (neg, body) = match s.as_bytes().first() {
        Some(b'+') => (false, &s[1..]),
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    let (radix, digits) = split_base(body)?;
    let mag = u64::from_str_radix(digits, radix).ok()?;
    if neg {
        if mag <= i64::MAX as u64 + 1 {
            Some((mag as i64).wrapping_neg())
        } else {
            None
        }
    } else {
        i64::try_from(mag).ok()
    }
}

/// `strconv.ParseUint(s, 0, 64)`.
fn go_parse_uint(s: &str) -> Option<u64> {
    let (radix, digits) = split_base(s)?;
    u64::from_str_radix(digits, radix).ok()
}

fn is_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    let year = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if year != 4 || b.get(4) != Some(&b'-') {
        return false;
    }
    parse_timestamp(&s[5..]).is_some()
}

/// Reconnaît `M-D`, `M-DTh:m:s[.f](Z|±hh:mm)` (T ou t) et `M-D h:m:s[.f]` (formats de yaml.v3).
fn parse_timestamp(rest: &str) -> Option<()> {
    fn num(s: &str, max_len: usize) -> Option<(u32, &str)> {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 || n > max_len {
            return None;
        }
        Some((s[..n].parse().ok()?, &s[n..]))
    }
    let (month, r) = num(rest, 2)?;
    let r = r.strip_prefix('-')?;
    let (day, r) = num(r, 2)?;
    if !(1..=12).contains(&month) || day == 0 || day > 31 {
        return None;
    }
    if r.is_empty() {
        return Some(());
    }
    let (zoned, r) = match r.as_bytes()[0] {
        b'T' | b't' => (true, &r[1..]),
        b' ' => (false, &r[1..]),
        _ => return None,
    };
    let (h, r) = num(r, 2)?;
    let r = r.strip_prefix(':')?;
    let (m, r) = num(r, 2)?;
    let r = r.strip_prefix(':')?;
    let (sec, mut r) = num(r, 2)?;
    if h > 23 || m > 59 || sec > 59 {
        return None;
    }
    if let Some(f) = r.strip_prefix('.') {
        let n = f.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        r = &f[n..];
    }
    if !zoned {
        return r.is_empty().then_some(());
    }
    if r == "Z" {
        return Some(());
    }
    let z = r.strip_prefix(['+', '-'])?;
    let b = z.as_bytes();
    (b.len() == 5
        && b[2] == b':'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 2 || c.is_ascii_digit()))
    .then_some(())
}

/// `strconv.FormatFloat(f, 'g', -1, bits)` avec les remplacements de yaml.v3
/// (`.inf`, `-.inf`, `.nan`).
#[must_use]
pub fn format_float(f: f64, bits32: bool) -> String {
    if f.is_nan() {
        return ".nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { ".inf" } else { "-.inf" }.into();
    }
    // Chiffres les plus courts qui relisent la même valeur, à la précision du type.
    #[allow(clippy::cast_possible_truncation)]
    let sci = if bits32 {
        format!("{:e}", f as f32)
    } else {
        format!("{f:e}")
    };
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (neg, mant) = mant.strip_prefix('-').map_or((false, mant), |m| (true, m));
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let digits = if digits.chars().all(|c| c == '0') {
        "0".to_owned()
    } else {
        digits
    };
    let sign = if neg { "-" } else { "" };
    if digits == "0" {
        return format!("{sign}0");
    }
    if !(-4..6).contains(&exp) {
        let (first, rest) = digits.split_at(1);
        let frac = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let esign = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{first}{frac}e{esign}{:02}", exp.abs());
    }
    let nd = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let dp = exp + 1;
    let body = if dp <= 0 {
        format!(
            "0.{}{}",
            "0".repeat(usize::try_from(-dp).unwrap_or(0)),
            digits
        )
    } else if dp >= nd {
        format!(
            "{digits}{}",
            "0".repeat(usize::try_from(dp - nd).unwrap_or(0))
        )
    } else {
        let (a, b) = digits.split_at(usize::try_from(dp).unwrap_or(0));
        format!("{a}.{b}")
    };
    format!("{sign}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> Resolved {
        resolve("", s).map(|(_, v)| v).unwrap_or(Resolved::Null)
    }

    #[test]
    fn resolves_like_yaml_v3() {
        assert_eq!(r(""), Resolved::Null);
        assert_eq!(r("~"), Resolved::Null);
        assert_eq!(r("yes"), Resolved::Str("yes".into()));
        assert_eq!(r("True"), Resolved::Bool(true));
        assert_eq!(r("0x1F"), Resolved::Int(31));
        assert_eq!(r("010"), Resolved::Int(8));
        assert_eq!(r("08"), Resolved::Float(8.0));
        assert_eq!(r("1_000"), Resolved::Int(1000));
        assert_eq!(r("1e3"), Resolved::Float(1000.0));
        assert_eq!(r("1e400"), Resolved::Str("1e400".into()));
        assert_eq!(r(".5"), Resolved::Float(0.5));
        assert_eq!(r("-0b11"), Resolved::Int(-3));
        assert_eq!(r("2024-01-02"), Resolved::Timestamp("2024-01-02".into()));
        assert_eq!(r("100m"), Resolved::Str("100m".into()));
        assert_eq!(r("18446744073709551615"), Resolved::Uint(u64::MAX));
    }

    #[test]
    fn formats_like_go() {
        assert_eq!(format_float(2.0, true), "2");
        assert_eq!(format_float(0.5, true), "0.5");
        assert_eq!(format_float(1.1, true), "1.1");
        assert_eq!(format_float(100.0, false), "100");
        assert_eq!(format_float(1e21, false), "1e+21");
        assert_eq!(format_float(1e20, false), "1e+20");
        assert_eq!(format_float(123_456.7, false), "123456.7");
        assert_eq!(format_float(1_234_567.0, false), "1.234567e+06");
        assert_eq!(format_float(0.0001, false), "0.0001");
        assert_eq!(format_float(0.00001, false), "1e-05");
        assert_eq!(format_float(-2.5, false), "-2.5");
    }
}
