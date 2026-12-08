//! Les formats de Go dont le moteur a besoin : `fmt` `%v`, `strconv.FormatFloat` et
//! `encoding/json` (`Marshal`, `MarshalIndent`), sur des `serde_json::Value`.
//!
//! Un nombre JSON entier qui tient dans un `i64` est un `int64` de Go ; tout autre nombre est un
//! `float64`, comme dans le contenu d'un `Unstructured`.

use std::fmt::Write as _;

use serde_json::{Map, Number, Value};

/// Un nombre JSON vu par Go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum GoNum {
    Int(i64),
    Float(f64),
}

pub(crate) fn go_num(n: &Number) -> GoNum {
    match n.as_i64() {
        Some(i) => GoNum::Int(i),
        None => GoNum::Float(n.as_f64().unwrap_or(f64::NAN)),
    }
}

/// Les chiffres significatifs les plus courts de |f| et la position du point décimal
/// (`0.d1d2… × 10^dp`), comme le `decimalSlice` de strconv.
fn shortest(f: f64) -> (Vec<u8>, i32) {
    let s = format!("{:e}", f.abs());
    let (mant, exp) = s.split_once('e').unwrap_or((s.as_str(), "0"));
    let digits = mant.bytes().filter(|b| *b != b'.').collect();
    (digits, exp.parse::<i32>().unwrap_or(0) + 1)
}

/// `fmtE` de strconv : `d.ddde±XX`, `prec` chiffres après le point.
fn fmt_e(out: &mut String, digits: &[u8], dp: i32, prec: usize) {
    out.push(char::from(digits[0]));
    if prec > 0 {
        out.push('.');
        for i in 1..=prec {
            out.push(char::from(digits.get(i).copied().unwrap_or(b'0')));
        }
    }
    out.push('e');
    let exp = dp - 1;
    out.push(if exp < 0 { '-' } else { '+' });
    let _ = write!(out, "{:02}", exp.unsigned_abs());
}

/// `fmtF` de strconv : partie entière complétée de zéros, `prec` chiffres après le point.
fn fmt_f(out: &mut String, digits: &[u8], dp: i32, prec: i32) {
    let nd = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    if dp > 0 {
        for i in 0..dp {
            out.push(char::from(if i < nd { digits[i as usize] } else { b'0' }));
        }
    } else {
        out.push('0');
    }
    if prec > 0 {
        out.push('.');
        for i in 1..=prec {
            let j = dp + i - 1;
            out.push(char::from(if (0..nd).contains(&j) {
                digits[j as usize]
            } else {
                b'0'
            }));
        }
    }
}

/// `strconv.FormatFloat(f, 'g', -1, 64)`, le `%v` de `fmt` pour un `float64`.
pub(crate) fn float_v(f: f64) -> String {
    let (digits, dp) = shortest(f);
    let nd = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let mut out = String::new();
    if f.is_sign_negative() {
        out.push('-');
    }
    // Le plus court possible : notation exponentielle si l'exposant sort de [-4, 6[.
    let exp = dp - 1;
    if !(-4..6).contains(&exp) {
        fmt_e(&mut out, &digits, dp, digits.len() - 1);
    } else {
        fmt_f(&mut out, &digits, dp, (nd - dp).max(0));
    }
    out
}

/// Un `float64` écrit par `encoding/json` : notation exponentielle hors de [1e-6, 1e21[,
/// avec `e-07` réduit en `e-7`.
pub(crate) fn float_json(f: f64) -> String {
    let (digits, dp) = shortest(f);
    let nd = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let mut out = String::new();
    if f.is_sign_negative() {
        out.push('-');
    }
    let abs = f.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        fmt_e(&mut out, &digits, dp, digits.len() - 1);
        let n = out.len();
        if out.ends_with(|c: char| c.is_ascii_digit()) && out[..n - 1].ends_with("e-0") {
            out.remove(n - 2);
        }
    } else {
        fmt_f(&mut out, &digits, dp, (nd - dp).max(0));
    }
    out
}

pub(crate) fn num_v(n: &Number) -> String {
    match go_num(n) {
        GoNum::Int(i) => i.to_string(),
        GoNum::Float(f) => float_v(f),
    }
}

/// Le `%v` de `fmt` sur une valeur décodée : `map[k:v]` aux clés triées, `[a b]`, `<nil>`.
pub(crate) fn write_v(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("<nil>"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&num_v(n)),
        Value::String(s) => out.push_str(s),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                write_v(out, x);
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push_str("map[");
            for (i, (k, x)) in sorted(m).into_iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                out.push_str(k);
                out.push(':');
                write_v(out, x);
            }
            out.push(']');
        }
    }
}

fn sorted(m: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut kv: Vec<_> = m.iter().collect();
    kv.sort_by(|a, b| a.0.cmp(b.0));
    kv
}

/// Une chaîne JSON échappée comme `encoding/json` (avec l'échappement HTML).
pub(crate) fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(crate) fn write_json_num(out: &mut String, n: &Number) {
    match go_num(n) {
        GoNum::Int(i) => {
            let _ = write!(out, "{i}");
        }
        GoNum::Float(f) => out.push_str(&float_json(f)),
    }
}

/// `json.Marshal` (`indent` absent) ou `json.MarshalIndent(v, "", indent)` à la profondeur `depth`.
pub(crate) fn write_json(out: &mut String, v: &Value, indent: Option<&str>, depth: usize) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => write_json_num(out, n),
        Value::String(s) => write_json_str(out, s),
        Value::Array(a) => {
            let items = a
                .iter()
                .map(|x| move |out: &mut String| write_json(out, x, indent, depth + 1));
            write_seq(out, ('[', ']'), items, indent, depth);
        }
        Value::Object(m) => {
            let items = sorted(m).into_iter().map(|(k, x)| {
                move |out: &mut String| {
                    write_json_str(out, k);
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    write_json(out, x, indent, depth + 1);
                }
            });
            write_seq(out, ('{', '}'), items, indent, depth);
        }
    }
}

/// Un tableau ou un objet JSON : vide, il reste `[]` ou `{}` même indenté.
pub(crate) fn write_seq<F: FnOnce(&mut String)>(
    out: &mut String,
    (open, close): (char, char),
    items: impl Iterator<Item = F>,
    indent: Option<&str>,
    depth: usize,
) {
    out.push(open);
    let mut empty = true;
    for (i, item) in items.enumerate() {
        empty = false;
        if i > 0 {
            out.push(',');
        }
        if let Some(ind) = indent {
            out.push('\n');
            out.push_str(&ind.repeat(depth + 1));
        }
        item(out);
    }
    if let (Some(ind), false) = (indent, empty) {
        out.push('\n');
        out.push_str(&ind.repeat(depth));
    }
    out.push(close);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flottants_de_go() {
        let v = [
            (0.0, "0"),
            (-0.0, "-0"),
            (1.0, "1"),
            (1.5, "1.5"),
            (100000.0, "100000"),
            (1e6, "1e+06"),
            (123456789.0, "1.23456789e+08"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1e21, "1e+21"),
            (1e100, "1e+100"),
            (-2.5, "-2.5"),
        ];
        for (f, want) in v {
            assert_eq!(float_v(f), want, "{f}");
        }
        let j = [
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (0.000001, "0.000001"),
            (1.5e-7, "1.5e-7"),
            (1e-10, "1e-10"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (0.0, "0"),
        ];
        for (f, want) in j {
            assert_eq!(float_json(f), want, "{f}");
        }
    }
}
