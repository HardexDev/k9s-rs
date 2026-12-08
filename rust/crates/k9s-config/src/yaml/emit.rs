//! Émetteur YAML qui reproduit la sortie de yaml.v3 (`SetIndent(2)`, largeur infinie) :
//! séquences indentées sous une clé, `{}` et `[]` pour les collections vides, choix du style
//! des chaînes comme `encoder.stringv` et `yaml_emitter_select_scalar_style`.

use super::encode::Out;
use super::resolve::{STR_TAG, format_float, resolve};

const INDENT: usize = 2;

struct Emitter {
    out: String,
    at_bol: bool,
}

/// Texte YAML de `v`, terminé par un saut de ligne.
#[must_use]
pub fn emit(v: &Out) -> String {
    let mut e = Emitter {
        out: String::new(),
        at_bol: true,
    };
    match v {
        Out::Map(m) if !m.is_empty() => e.map(m, 0, false),
        Out::Seq(s) if !s.is_empty() => e.seq(s, 0, false),
        other => e.value(other, 0),
    }
    e.newline();
    e.out
}

impl Emitter {
    fn newline(&mut self) {
        if !self.at_bol {
            self.out.push('\n');
            self.at_bol = true;
        }
    }

    fn write(&mut self, s: &str) {
        self.out.push_str(s);
        self.at_bol = false;
    }

    fn indent(&mut self, n: usize) {
        self.newline();
        self.write(&" ".repeat(n));
    }

    fn map(&mut self, m: &[(String, Out)], ind: usize, inline_first: bool) {
        for (i, (k, v)) in m.iter().enumerate() {
            if !(inline_first && i == 0) {
                self.indent(ind);
            }
            let key = scalar_text(k, true);
            self.write(&key);
            self.write(":");
            match v {
                Out::Map(c) if !c.is_empty() => self.map(c, ind + INDENT, false),
                Out::Seq(c) if !c.is_empty() => self.seq(c, ind + INDENT, false),
                other => {
                    self.write(" ");
                    self.value(other, ind + INDENT);
                }
            }
        }
    }

    fn seq(&mut self, s: &[Out], ind: usize, inline_first: bool) {
        for (i, v) in s.iter().enumerate() {
            if !(inline_first && i == 0) {
                self.indent(ind);
            }
            self.write("- ");
            match v {
                Out::Map(c) if !c.is_empty() => self.map(c, ind + INDENT, true),
                Out::Seq(c) if !c.is_empty() => self.seq(c, ind + INDENT, true),
                other => self.value(other, ind + INDENT),
            }
        }
    }

    /// Scalaire ou collection vide ; `block_ind` est l'indentation d'un éventuel bloc littéral.
    fn value(&mut self, v: &Out, block_ind: usize) {
        match v {
            Out::Null => self.write("null"),
            Out::Bool(b) => self.write(if *b { "true" } else { "false" }),
            Out::Int(i) => self.write(&i.to_string()),
            Out::Float(f, b32) => self.write(&format_float(*f, *b32)),
            Out::Map(_) => self.write("{}"),
            Out::Seq(_) => self.write("[]"),
            Out::Str(s) => {
                if s.contains('\n') && analyze(s).block_allowed {
                    self.literal(s, block_ind);
                } else {
                    let t = scalar_text(s, false);
                    self.write(&t);
                }
            }
        }
    }

    fn literal(&mut self, s: &str, ind: usize) {
        let mut header = String::from("|");
        if s.starts_with(|c: char| c == ' ' || is_break(c)) {
            header.push_str(&INDENT.to_string());
        }
        let chars: Vec<char> = s.chars().collect();
        let last = chars.len() - 1;
        if !is_break(chars[last]) {
            header.push('-');
        } else if last == 0 || is_break(chars[last - 1]) {
            header.push('+');
        }
        self.write(&header);
        let mut breaks = true;
        for c in chars {
            if c == '\n' {
                self.out.push('\n');
                self.at_bol = true;
                breaks = true;
            } else if is_break(c) {
                self.out.push(c);
                self.at_bol = true;
                breaks = true;
            } else {
                if breaks {
                    self.indent(ind);
                }
                let mut b = [0u8; 4];
                self.write(c.encode_utf8(&mut b));
                breaks = false;
            }
        }
    }
}

const fn is_break(c: char) -> bool {
    matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

const fn is_printable(c: char) -> bool {
    matches!(c as u32, 0x0A | 0x20..=0x7E | 0xA0..=0xD7FF)
        || (matches!(c as u32, 0xE000..=0xFFFD) && c as u32 != 0xFEFF)
}

#[allow(clippy::struct_excessive_bools)]
struct Analysis {
    multiline: bool,
    block_plain_allowed: bool,
    single_quoted_allowed: bool,
    block_allowed: bool,
}

/// `yaml_emitter_analyze_scalar` (hors contexte flow).
#[allow(clippy::fn_params_excessive_bools)]
fn analyze(s: &str) -> Analysis {
    if s.is_empty() {
        return Analysis {
            multiline: false,
            block_plain_allowed: true,
            single_quoted_allowed: true,
            block_allowed: false,
        };
    }
    let chars: Vec<char> = s.chars().collect();
    let mut block_indicators = s.starts_with("---") || s.starts_with("...");
    let (mut line_breaks, mut special, mut tabs) = (false, false, false);
    let (mut leading_space, mut leading_break, mut trailing_space, mut trailing_break) =
        (false, false, false, false);
    let (mut break_space, mut space_break) = (false, false);
    let (mut preceded_ws, mut prev_space, mut prev_break) = (true, false, false);
    let blank = |c: char| c == ' ' || c == '\t';
    for (i, &c) in chars.iter().enumerate() {
        let followed_ws = chars.get(i + 1).is_none_or(|n| blank(*n) || is_break(*n));
        if i == 0 {
            match c {
                '#' | ',' | '[' | ']' | '{' | '}' | '&' | '*' | '!' | '|' | '>' | '\'' | '"'
                | '%' | '@' | '`' => block_indicators = true,
                '?' | ':' | '-' if followed_ws => block_indicators = true,
                _ => {}
            }
        } else {
            match c {
                ':' if followed_ws => block_indicators = true,
                '#' if preceded_ws => block_indicators = true,
                _ => {}
            }
        }
        if c == '\t' {
            tabs = true;
        } else if !is_printable(c) {
            special = true;
        }
        let last = i + 1 == chars.len();
        if c == ' ' {
            leading_space |= i == 0;
            trailing_space |= last;
            break_space |= prev_break;
            prev_space = true;
            prev_break = false;
        } else if is_break(c) {
            line_breaks = true;
            leading_break |= i == 0;
            trailing_break |= last;
            space_break |= prev_space;
            prev_space = false;
            prev_break = true;
        } else {
            prev_space = false;
            prev_break = false;
        }
        preceded_ws = blank(c) || is_break(c);
    }
    let mut a = Analysis {
        multiline: line_breaks,
        block_plain_allowed: true,
        single_quoted_allowed: true,
        block_allowed: true,
    };
    if leading_space || leading_break || trailing_space || trailing_break {
        a.block_plain_allowed = false;
    }
    if trailing_space {
        a.block_allowed = false;
    }
    if break_space {
        a.block_plain_allowed = false;
        a.single_quoted_allowed = false;
    }
    if space_break || tabs || special {
        a.block_plain_allowed = false;
        a.single_quoted_allowed = false;
    }
    if space_break || special {
        a.block_allowed = false;
    }
    if line_breaks || block_indicators {
        a.block_plain_allowed = false;
    }
    a
}

pub(super) fn is_base60_float(s: &str) -> bool {
    // ^[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+(?:\.[0-9_]*)?$
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    if !b.get(i).is_some_and(u8::is_ascii_digit) || !s.contains(':') {
        return false;
    }
    while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
        i += 1;
    }
    let mut groups = 0;
    while b.get(i) == Some(&b':') {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() && i - start < 2 {
            i += 1;
        }
        let n = &b[start..i];
        let ok = match n.len() {
            1 => true,
            2 => (b'0'..=b'5').contains(&n[0]),
            _ => false,
        };
        if !ok {
            return false;
        }
        groups += 1;
    }
    if groups == 0 {
        return false;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
            i += 1;
        }
    }
    i == b.len()
}

fn is_old_bool(s: &str) -> bool {
    matches!(
        s,
        "y" | "Y"
            | "yes"
            | "Yes"
            | "YES"
            | "on"
            | "On"
            | "ON"
            | "n"
            | "N"
            | "no"
            | "No"
            | "NO"
            | "off"
            | "Off"
            | "OFF"
    )
}

#[derive(PartialEq, Eq)]
enum Style {
    Plain,
    Single,
    Double,
}

/// Texte d'une chaîne sur une ligne (plain, simples ou doubles guillemets).
fn scalar_text(s: &str, simple_key: bool) -> String {
    let can_plain =
        resolve("", s).is_ok_and(|(t, _)| t == STR_TAG) && !(is_base60_float(s) || is_old_bool(s));
    let a = analyze(s);
    let mut style = if s.contains('\n') {
        Style::Double
    } else if can_plain {
        Style::Plain
    } else {
        Style::Double
    };
    if simple_key && a.multiline {
        style = Style::Double;
    }
    if style == Style::Plain && (!a.block_plain_allowed || (s.is_empty() && simple_key)) {
        style = Style::Single;
    }
    if style == Style::Single && !a.single_quoted_allowed {
        style = Style::Double;
    }
    match style {
        Style::Plain => s.to_owned(),
        Style::Single => format!("'{}'", s.replace('\'', "''")),
        Style::Double => double_quoted(s),
    }
}

fn double_quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        if !is_printable(c) || c == '\u{FEFF}' || is_break(c) || c == '"' || c == '\\' {
            out.push('\\');
            match c {
                '\0' => out.push('0'),
                '\u{7}' => out.push('a'),
                '\u{8}' => out.push('b'),
                '\t' => out.push('t'),
                '\n' => out.push('n'),
                '\u{b}' => out.push('v'),
                '\u{c}' => out.push('f'),
                '\r' => out.push('r'),
                '\u{1b}' => out.push('e'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '\u{85}' => out.push('N'),
                '\u{a0}' => out.push('_'),
                '\u{2028}' => out.push('L'),
                '\u{2029}' => out.push('P'),
                c => {
                    let v = c as u32;
                    if v <= 0xFF {
                        out.push_str(&format!("x{v:02X}"));
                    } else if v <= 0xFFFF {
                        out.push_str(&format!("u{v:04X}"));
                    } else {
                        out.push_str(&format!("U{v:08X}"));
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::super::encode::Out;
    use super::*;

    fn s(v: &str) -> Out {
        Out::Str(v.to_owned())
    }

    #[test]
    fn like_yaml_v3() {
        let v = Out::Map(vec![
            (
                "k9s".into(),
                Out::Map(vec![
                    ("a".into(), s("")),
                    ("b".into(), s("*")),
                    ("c".into(), s("true")),
                    ("d".into(), Out::Seq(vec![s("x"), s("y")])),
                    ("e".into(), Out::Map(vec![])),
                    ("f".into(), s("l1\nl2")),
                    ("g".into(), Out::Float(2.0, true)),
                    ("h".into(), s("arn:aws:eks:x/y")),
                    ("i".into(), s("it's: me")),
                    ("j".into(), Out::Null),
                ]),
            ),
            (
                "list".into(),
                Out::Seq(vec![Out::Map(vec![
                    ("n".into(), s("1")),
                    ("m".into(), s("yes")),
                ])]),
            ),
        ]);
        let want = "k9s:\n  a: \"\"\n  b: '*'\n  c: \"true\"\n  d:\n    - x\n    - \"y\"\n  e: {}\n  f: |-\n    l1\n    l2\n  g: 2\n  h: arn:aws:eks:x/y\n  i: 'it''s: me'\n  j: null\nlist:\n  - \"n\": \"1\"\n    m: \"yes\"\n";
        assert_eq!(emit(&v), want);
    }
}
