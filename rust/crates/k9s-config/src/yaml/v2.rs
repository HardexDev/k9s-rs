//! Sortie YAML de `sigs.k8s.io/yaml.JSONToYAML`, telle que `kubectl get -o yaml` et la vue YAML
//! de k9s l'affichent : le JSON est relu par `go.yaml.in/yaml/v2` v2.4.4 dans un `any`, puis
//! réémis par son émetteur (port de libyaml).
//!
//! Règles de yaml.v2 reproduites (différentes de la couche yaml.v3 du reste du module) :
//! - clés triées par `keyList.Less` (tri « naturel » : lettres avant chiffres, nombres comparés
//!   par valeur) ;
//! - séquences non indentées sous une clé (`clé:\n- a`) ;
//! - lignes repliées au-delà de 80 colonnes (scalaires plain, entre apostrophes ou guillemets) ;
//! - chaînes résolues en YAML 1.1 : `yes`, `on`, `0x1F`, `1_000`, dates (`2024-01-15`,
//!   `2024-01-15T10:00:00Z`) sortent entre guillemets ;
//! - caractères hors du plan multilingue de base (emoji) jugés non imprimables : échappés en
//!   `\U0001F600` dans une chaîne entre guillemets ;
//! - clé de plus de 128 octets écrite en clé complexe (`? clé` puis `: valeur`).
//!
//! Écarts connus : `unicode.IsLetter` et `unicode.IsDigit` du tri des clés sont approchés par
//! `char::is_alphabetic` et `char::is_ascii_digit` ; un entier JSON au-delà de `u64` est relu
//! en flottant par serde_json, alors que Go passe par un `float64` puis par `encoding/json`.

use serde_json::Value;

use super::emit::is_base60_float;
use super::resolve::format_float;

/// `best_width` par défaut de l'émetteur (yaml.v2 replie les lignes, `FutureLineWrap` absent).
const BEST_WIDTH: usize = 80;
/// `best_indent`.
const BEST_INDENT: isize = 2;
/// Au-delà, une clé n'est plus « simple » (`yaml_emitter_check_simple_key`).
const MAX_SIMPLE_KEY: usize = 128;

/// Erreur du lecteur de yaml.v2 quand le JSON contient un caractère qu'il refuse.
pub const CONTROL_CHARS_ERR: &str = "yaml: control characters are not allowed";

/// `sigs.k8s.io/yaml.JSONToYAML` : le texte YAML d'une valeur JSON, terminé par un saut de ligne.
///
/// # Errors
/// [`CONTROL_CHARS_ERR`] si une chaîne contient un caractère que le lecteur de yaml.v2 refuse
/// (DEL, contrôles C1 sauf NEL, U+FFFE, U+FFFF) : `encoding/json` les laisse bruts.
pub fn json_to_yaml(v: &Value) -> Result<String, String> {
    if has_forbidden(v) {
        return Err(CONTROL_CHARS_ERR.to_owned());
    }
    let node = Node::from_json(v);
    let mut e = Emitter::default();
    e.emit_node(&node, Ctx::ROOT);
    // `yaml_emitter_emit_document_end` (document implicite).
    e.write_indent();
    Ok(e.out)
}

/// `yaml_parser_update_buffer` : caractères hors de `#x9 | #xA | #xD | [#x20-#x7E] | #x85 |
/// [#xA0-#xD7FF] | [#xE000-#xFFFD] | [#x10000-#x10FFFF]` ; les autres contrôles sont déjà
/// échappés par `encoding/json`.
fn has_forbidden(v: &Value) -> bool {
    let bad = |s: &str| {
        s.chars()
            .any(|c| matches!(c as u32, 0x7F..=0x84 | 0x86..=0x9F | 0xFFFE | 0xFFFF))
    };
    match v {
        Value::String(s) => bad(s),
        Value::Array(a) => a.iter().any(has_forbidden),
        Value::Object(m) => m.iter().any(|(k, v)| bad(k) || has_forbidden(v)),
        _ => false,
    }
}

/// Style demandé par l'encodeur (`encoder.stringv`, `intv`…).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Plain,
    Single,
    Double,
    Literal,
}

/// Un nœud du document, dans l'ordre d'émission.
enum Node {
    Scalar(String, Style),
    Seq(Vec<Node>),
    Map(Vec<(Node, Node)>),
}

impl Node {
    fn from_json(v: &Value) -> Self {
        match v {
            Value::Null => Self::Scalar("null".to_owned(), Style::Plain),
            Value::Bool(b) => Self::Scalar(b.to_string(), Style::Plain),
            Value::Number(n) => Self::Scalar(number(n), Style::Plain),
            Value::String(s) => string(&fold_nel(s)),
            Value::Array(a) => Self::Seq(a.iter().map(Self::from_json).collect()),
            Value::Object(m) => {
                // Deux clés repliées identiques : yaml.v2 garde la dernière lue (ordre JSON).
                let mut entries: Vec<(String, &Value)> = Vec::with_capacity(m.len());
                for k in m.keys() {
                    let f = fold_nel(k).into_owned();
                    match entries.iter_mut().find(|(e, _)| *e == f) {
                        Some(e) => e.1 = &m[k],
                        None => entries.push((f, &m[k])),
                    }
                }
                entries.sort_by(|(a, _), (b, _)| {
                    if key_less(a, b) {
                        std::cmp::Ordering::Less
                    } else if key_less(b, a) {
                        std::cmp::Ordering::Greater
                    } else {
                        std::cmp::Ordering::Equal
                    }
                });
                Self::Map(
                    entries
                        .into_iter()
                        .map(|(k, v)| (string(&k), Self::from_json(v)))
                        .collect(),
                )
            }
        }
    }
}

/// Un nombre JSON tel qu'il ressort : Go le réécrit avec `encoding/json` (entier `int64`, sinon
/// flottant au format `'f'` le plus court sous 1e21), yaml.v2 le relit (`int`, `uint64` ou
/// `float64`) puis l'écrit (`FormatInt`, `FormatFloat(f, 'g', -1, 64)`).
fn number(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    let f = n.as_f64().unwrap_or(f64::NAN);
    if f.fract() == 0.0 && f.abs() < 1e21 {
        // `Display` de Rust donne, comme `'f'` avec -1, les chiffres les plus courts sans exposant.
        let s = format!("{f}");
        if let Ok(i) = s.parse::<i64>() {
            return i.to_string();
        }
        if let Ok(u) = s.parse::<u64>() {
            return u.to_string();
        }
    }
    format_float(f, false)
}

/// `encoder.stringv` : littéral si la chaîne a un saut de ligne, plain si elle se relit en
/// chaîne, sinon entre guillemets.
fn string(s: &str) -> Node {
    let style = if s.contains('\n') {
        Style::Literal
    } else if plain_is_str(s) && !is_base60_float(s) {
        Style::Plain
    } else {
        Style::Double
    };
    Node::Scalar(s.to_owned(), style)
}

/// Relecture par yaml.v2 d'une chaîne JSON entre guillemets : `encoding/json` laisse NEL (U+0085)
/// brut, et le scanner le traite comme un saut de ligne. Une suite d'espaces et de NEL devient une
/// espace (un seul NEL) ou `n - 1` sauts de ligne ; les espaces qui l'entourent disparaissent.
fn fold_nel(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\u{85}') {
        return s.into();
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while it.peek().is_some() {
        while let Some(&c) = it.peek() {
            if c == ' ' || c == '\u{85}' {
                break;
            }
            out.push(c);
            it.next();
        }
        let (mut spaces, mut breaks) = (0_usize, 0_usize);
        while let Some(&c) = it.peek() {
            match c {
                ' ' if breaks == 0 => spaces += 1,
                ' ' => {}
                '\u{85}' => breaks += 1,
                _ => break,
            }
            it.next();
        }
        match breaks {
            0 => out.extend(std::iter::repeat_n(' ', spaces)),
            1 => out.push(' '),
            n => out.extend(std::iter::repeat_n('\n', n - 1)),
        }
    }
    out.into()
}

/// `keyList.Less` pour deux clés chaînes.
#[must_use]
pub(super) fn key_less(a: &str, b: &str) -> bool {
    let ar: Vec<char> = a.chars().collect();
    let br: Vec<char> = b.chars().collect();
    let digit = |c: char| c.is_ascii_digit();
    let val = |c: char| i64::from(u32::from(c)) - i64::from(u32::from('0'));
    for i in 0..ar.len().min(br.len()) {
        if ar[i] == br[i] {
            continue;
        }
        let al = ar[i].is_alphabetic();
        let bl = br[i].is_alphabetic();
        if al && bl {
            return ar[i] < br[i];
        }
        if al || bl {
            return bl;
        }
        let (mut an, mut bn) = (0_i64, 0_i64);
        if ar[i] == '0' || br[i] == '0' {
            let mut j = i;
            while j > 0 && digit(ar[j - 1]) {
                if ar[j - 1] != '0' {
                    an = 1;
                    bn = 1;
                    break;
                }
                j -= 1;
            }
        }
        let mut ai = i;
        while ai < ar.len() && digit(ar[ai]) {
            an = an.wrapping_mul(10).wrapping_add(val(ar[ai]));
            ai += 1;
        }
        let mut bi = i;
        while bi < br.len() && digit(br[bi]) {
            bn = bn.wrapping_mul(10).wrapping_add(val(br[bi]));
            bi += 1;
        }
        if an != bn {
            return an < bn;
        }
        if ai != bi {
            return ai < bi;
        }
        return ar[i] < br[i];
    }
    ar.len() < br.len()
}

/// `resolve("", s)` de yaml.v2 rend-il `!!str` ?
fn plain_is_str(s: &str) -> bool {
    const MAP: [&str; 39] = [
        "y", "Y", "yes", "Yes", "YES", "true", "True", "TRUE", "on", "On", "ON", "n", "N", "no",
        "No", "NO", "false", "False", "FALSE", "off", "Off", "OFF", "", "~", "null", "Null",
        "NULL", ".nan", ".NaN", ".NAN", ".inf", ".Inf", ".INF", "+.inf", "+.Inf", "+.INF", "-.inf",
        "-.Inf", "-.INF",
    ];
    // `resolveTable` : sans indice sur le premier octet, c'est une chaîne (même `<<`).
    let Some(&first) = s.as_bytes().first() else {
        return false;
    };
    if !matches!(
        first,
        b'+' | b'-' | b'0'
            ..=b'9'
                | b'.'
                | b'y'
                | b'Y'
                | b'n'
                | b'N'
                | b't'
                | b'T'
                | b'f'
                | b'F'
                | b'o'
                | b'O'
                | b'~'
    ) {
        return true;
    }
    if MAP.contains(&s) {
        return false;
    }
    match s.as_bytes()[0] {
        b'.' => !go_float_ok(s),
        b'+' | b'-' | b'0'..=b'9' => {
            if parse_timestamp(s) {
                return false;
            }
            let plain = s.replace('_', "");
            if parse_int(&plain, 0, true).is_some() || parse_int(&plain, 0, false).is_some() {
                return false;
            }
            if yaml_style_float(&plain) && go_float_ok(&plain) {
                return false;
            }
            if let Some(rest) = plain.strip_prefix("0b") {
                return parse_int(rest, 2, true).is_none() && parse_int(rest, 2, false).is_none();
            }
            if let Some(rest) = plain.strip_prefix("-0b") {
                return parse_int(&format!("-{rest}"), 2, true).is_none();
            }
            true
        }
        _ => true,
    }
}

/// `strconv.ParseFloat(s, 64)` réussit (sans dépassement) ; seule la syntaxe décimale sert ici.
fn go_float_ok(s: &str) -> bool {
    !s.contains('_')
        && !s.contains(['i', 'I', 'n', 'N', 'x', 'X', 'p', 'P'])
        && s.parse::<f64>().is_ok_and(f64::is_finite)
}

/// `^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$`.
fn yaml_style_float(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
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

/// `strconv.ParseInt(s, base, 64)` (`signed`) ou `ParseUint` ; base 0 : préfixes `0x`, `0o`,
/// `0b` et `0` octal, comme Go.
fn parse_int(s: &str, base: u32, signed: bool) -> Option<i128> {
    let (neg, body) = match s.as_bytes().first() {
        Some(b'+') if signed => (false, &s[1..]),
        Some(b'-') if signed => (true, &s[1..]),
        _ => (false, s),
    };
    let (base, digits) = if base == 0 {
        let lower = body.get(..2).map(str::to_ascii_lowercase);
        match lower.as_deref() {
            Some("0x") => (16, &body[2..]),
            Some("0o") => (8, &body[2..]),
            Some("0b") => (2, &body[2..]),
            _ if body.len() > 1 && body.starts_with('0') => (8, &body[1..]),
            _ => (10, body),
        }
    } else {
        (base, body)
    };
    if digits.is_empty() {
        return None;
    }
    let mut v: i128 = 0;
    for c in digits.chars() {
        let d = c.to_digit(base)?;
        v = v
            .checked_mul(i128::from(base))?
            .checked_add(i128::from(d))?;
        if v > i128::from(u64::MAX) {
            return None;
        }
    }
    let v = if neg { -v } else { v };
    let ok = if signed {
        i64::try_from(v).is_ok()
    } else {
        u64::try_from(v).is_ok()
    };
    ok.then_some(v)
}

/// `parseTimestamp` : les quatre formats que yaml.v2 essaie avec `time.Parse`.
fn parse_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 5 || !b[..4].iter().all(u8::is_ascii_digit) || b[4] != b'-' {
        return false;
    }
    let year: i64 = s[..4].parse().unwrap_or(0);
    let mut i = 5;
    // `getnum(value, false)` : un ou deux chiffres.
    let num = |i: &mut usize| -> Option<i64> {
        let d0 = b.get(*i).filter(|c| c.is_ascii_digit())?;
        let mut n = i64::from(d0 - b'0');
        *i += 1;
        if let Some(d1) = b.get(*i).filter(|c| c.is_ascii_digit()) {
            n = n * 10 + i64::from(d1 - b'0');
            *i += 1;
        }
        Some(n)
    };
    let lit = |i: &mut usize, c: u8| -> bool {
        if b.get(*i) == Some(&c) {
            *i += 1;
            true
        } else {
            false
        }
    };
    let Some(month) = num(&mut i) else {
        return false;
    };
    if !(1..=12).contains(&month) || !lit(&mut i, b'-') {
        return false;
    }
    let Some(day) = num(&mut i) else {
        return false;
    };
    if day < 1 || day > days_in(month, year) {
        return false;
    }
    if i == b.len() {
        return true;
    }
    let sep = b[i];
    if !matches!(sep, b'T' | b't' | b' ') {
        return false;
    }
    i += 1;
    let (Some(h), true) = (num(&mut i), lit(&mut i, b':')) else {
        return false;
    };
    let (Some(m), true) = (num(&mut i), lit(&mut i, b':')) else {
        return false;
    };
    let Some(sec) = num(&mut i) else {
        return false;
    };
    if h >= 24 || m >= 60 || sec >= 60 {
        return false;
    }
    if matches!(b.get(i), Some(b'.' | b',')) && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if sep == b' ' {
        return i == b.len();
    }
    if lit(&mut i, b'Z') {
        return i == b.len();
    }
    // `Z07:00` : `±hh:mm`.
    let z = &b[i..];
    z.len() == 6
        && matches!(z[0], b'+' | b'-')
        && z[1].is_ascii_digit()
        && z[2].is_ascii_digit()
        && z[3] == b':'
        && z[4].is_ascii_digit()
        && z[5].is_ascii_digit()
        && (z[1] - b'0') * 10 + (z[2] - b'0') <= 24
        && (z[4] - b'0') * 10 + (z[5] - b'0') <= 60
}

const fn days_in(month: i64, year: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

const fn is_break(c: char) -> bool {
    matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

const fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// `is_printable` de yaml.v2 : rien au-delà de U+FFFF.
const fn is_printable(c: char) -> bool {
    matches!(c as u32, 0x0A | 0x20..=0x7E | 0xA0..=0xD7FF)
        || (matches!(c as u32, 0xE000..=0xFFFD) && c as u32 != 0xFEFF)
}

/// `scalar_data` après `yaml_emitter_analyze_scalar` (contexte bloc seulement).
#[expect(clippy::struct_excessive_bools, reason = "drapeaux de libyaml")]
struct Analysis {
    multiline: bool,
    block_plain_allowed: bool,
    single_quoted_allowed: bool,
    block_allowed: bool,
}

/// `yaml_emitter_analyze_scalar`.
fn analyze(s: &str) -> Analysis {
    if s.is_empty() {
        return Analysis {
            multiline: false,
            block_plain_allowed: true,
            single_quoted_allowed: true,
            block_allowed: false,
        };
    }
    let cc: Vec<char> = s.chars().collect();
    let mut block_indicators = s.starts_with("---") || s.starts_with("...");
    let (mut line_breaks, mut special) = (false, false);
    let (mut leading_space, mut leading_break, mut trailing_space, mut trailing_break) =
        (false, false, false, false);
    let (mut break_space, mut space_break) = (false, false);
    let (mut preceded_ws, mut prev_space, mut prev_break) = (true, false, false);
    for (i, &c) in cc.iter().enumerate() {
        let followed_ws = cc.get(i + 1).is_none_or(|n| is_blank(*n));
        let last = i + 1 == cc.len();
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
        if !is_printable(c) {
            special = true;
        }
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
        // `is_blankz` : blanc, saut de ligne ou NUL.
        preceded_ws = is_blank(c) || is_break(c) || c == '\0';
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
    if space_break || special {
        a.block_plain_allowed = false;
        a.single_quoted_allowed = false;
        a.block_allowed = false;
    }
    if line_breaks || block_indicators {
        a.block_plain_allowed = false;
    }
    a
}

/// Le contexte d'un nœud (`yaml_emitter_emit_node`) : seuls ceux qui comptent en bloc.
#[derive(Debug, Clone, Copy, Default)]
struct Ctx {
    mapping: bool,
    simple_key: bool,
}

impl Ctx {
    const ROOT: Self = Self {
        mapping: false,
        simple_key: false,
    };
    const ITEM: Self = Self::ROOT;
    const VALUE: Self = Self {
        mapping: true,
        simple_key: false,
    };
    const SIMPLE_KEY: Self = Self {
        mapping: true,
        simple_key: true,
    };
}

/// L'état de l'émetteur de libyaml utile en contexte bloc.
struct Emitter {
    out: String,
    column: usize,
    indent: isize,
    indents: Vec<isize>,
    whitespace: bool,
    indention: bool,
    ctx: Ctx,
}

impl Default for Emitter {
    fn default() -> Self {
        Self {
            out: String::new(),
            column: 0,
            indent: -1,
            indents: Vec::new(),
            whitespace: true,
            indention: true,
            ctx: Ctx::default(),
        }
    }
}

impl Emitter {
    fn put(&mut self, c: char) {
        self.out.push(c);
        self.column += 1;
    }

    fn put_break(&mut self) {
        self.out.push('\n');
        self.column = 0;
    }

    /// `write_break`.
    fn write_break(&mut self, c: char) {
        if c == '\n' {
            self.put_break();
        } else {
            self.out.push(c);
            self.column = 0;
        }
    }

    fn increase_indent(&mut self, flow: bool, indentless: bool) {
        self.indents.push(self.indent);
        if self.indent < 0 {
            self.indent = if flow { BEST_INDENT } else { 0 };
        } else if !indentless {
            self.indent += BEST_INDENT;
        }
    }

    fn pop_indent(&mut self) {
        self.indent = self.indents.pop().unwrap_or(-1);
    }

    fn indent_cols(&self) -> usize {
        usize::try_from(self.indent).unwrap_or(0)
    }

    /// `yaml_emitter_write_indent`.
    fn write_indent(&mut self) {
        let indent = self.indent_cols();
        if !self.indention || self.column > indent || (self.column == indent && !self.whitespace) {
            self.put_break();
        }
        while self.column < indent {
            self.put(' ');
        }
        self.whitespace = true;
        self.indention = true;
    }

    /// `yaml_emitter_write_indicator`.
    fn write_indicator(&mut self, ind: &str, need_ws: bool, is_ws: bool, is_indention: bool) {
        if need_ws && !self.whitespace {
            self.put(' ');
        }
        for c in ind.chars() {
            self.put(c);
        }
        self.whitespace = is_ws;
        self.indention = self.indention && is_indention;
    }

    fn emit_node(&mut self, n: &Node, ctx: Ctx) {
        self.ctx = ctx;
        match n {
            Node::Scalar(s, style) => self.emit_scalar(s, *style),
            Node::Seq(items) if items.is_empty() => self.empty_flow("[", "]"),
            Node::Map(items) if items.is_empty() => self.empty_flow("{", "}"),
            Node::Seq(items) => self.block_sequence(items),
            Node::Map(items) => self.block_mapping(items),
        }
    }

    /// Une collection vide sort en flux (`yaml_emitter_check_empty_*`).
    fn empty_flow(&mut self, open: &str, close: &str) {
        self.write_indicator(open, true, true, false);
        self.increase_indent(true, false);
        self.pop_indent();
        self.write_indicator(close, false, false, false);
    }

    fn block_sequence(&mut self, items: &[Node]) {
        self.increase_indent(false, self.ctx.mapping && !self.indention);
        for it in items {
            self.write_indent();
            self.write_indicator("-", true, false, true);
            self.emit_node(it, Ctx::ITEM);
        }
        self.pop_indent();
    }

    fn block_mapping(&mut self, items: &[(Node, Node)]) {
        self.increase_indent(false, false);
        for (k, v) in items {
            self.write_indent();
            if is_simple_key(k) {
                self.emit_node(k, Ctx::SIMPLE_KEY);
                self.write_indicator(":", false, false, false);
            } else {
                self.write_indicator("?", true, false, true);
                self.emit_node(k, Ctx::VALUE);
                self.write_indent();
                self.write_indicator(":", true, false, true);
            }
            self.emit_node(v, Ctx::VALUE);
        }
        self.pop_indent();
    }

    /// `yaml_emitter_emit_scalar` : choix du style, puis écriture.
    fn emit_scalar(&mut self, s: &str, requested: Style) {
        let a = analyze(s);
        let simple_key = self.ctx.simple_key;
        let mut style = requested;
        if simple_key && a.multiline {
            style = Style::Double;
        }
        if style == Style::Plain && (!a.block_plain_allowed || (s.is_empty() && simple_key)) {
            style = Style::Single;
        }
        if style == Style::Single && !a.single_quoted_allowed {
            style = Style::Double;
        }
        if style == Style::Literal && (!a.block_allowed || simple_key) {
            style = Style::Double;
        }
        self.increase_indent(true, false);
        let breaks = !simple_key;
        match style {
            Style::Plain => self.plain(s, breaks),
            Style::Single => self.single_quoted(s, breaks),
            Style::Double => self.double_quoted(s, breaks),
            Style::Literal => self.literal(s),
        }
        self.pop_indent();
    }

    fn plain(&mut self, s: &str, allow_breaks: bool) {
        if !self.whitespace {
            self.put(' ');
        }
        let cc: Vec<char> = s.chars().collect();
        let (mut spaces, mut breaks) = (false, false);
        for (i, &c) in cc.iter().enumerate() {
            if c == ' ' {
                if allow_breaks
                    && !spaces
                    && self.column > BEST_WIDTH
                    && cc.get(i + 1) != Some(&' ')
                {
                    self.write_indent();
                } else {
                    self.put(c);
                }
                spaces = true;
            } else if is_break(c) {
                if !breaks && c == '\n' {
                    self.put_break();
                }
                self.write_break(c);
                self.indention = true;
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                self.put(c);
                self.indention = false;
                spaces = false;
                breaks = false;
            }
        }
        self.whitespace = false;
        self.indention = false;
    }

    fn single_quoted(&mut self, s: &str, allow_breaks: bool) {
        self.write_indicator("'", true, false, false);
        let cc: Vec<char> = s.chars().collect();
        let (mut spaces, mut breaks) = (false, false);
        for (i, &c) in cc.iter().enumerate() {
            if c == ' ' {
                if allow_breaks
                    && !spaces
                    && self.column > BEST_WIDTH
                    && i > 0
                    && i + 1 < cc.len()
                    && cc[i + 1] != ' '
                {
                    self.write_indent();
                } else {
                    self.put(c);
                }
                spaces = true;
            } else if is_break(c) {
                if !breaks && c == '\n' {
                    self.put_break();
                }
                self.write_break(c);
                self.indention = true;
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                if c == '\'' {
                    self.put('\'');
                }
                self.put(c);
                self.indention = false;
                spaces = false;
                breaks = false;
            }
        }
        self.write_indicator("'", false, false, false);
        self.whitespace = false;
        self.indention = false;
    }

    fn double_quoted(&mut self, s: &str, allow_breaks: bool) {
        self.write_indicator("\"", true, false, false);
        // `is_bom(value, i)` teste le début de la valeur, pas la position courante.
        let bom = s.starts_with('\u{FEFF}');
        let cc: Vec<char> = s.chars().collect();
        let mut spaces = false;
        for (i, &c) in cc.iter().enumerate() {
            if !is_printable(c) || bom || is_break(c) || c == '"' || c == '\\' {
                self.put('\\');
                match c {
                    '\0' => self.put('0'),
                    '\u{7}' => self.put('a'),
                    '\u{8}' => self.put('b'),
                    '\t' => self.put('t'),
                    '\n' => self.put('n'),
                    '\u{b}' => self.put('v'),
                    '\u{c}' => self.put('f'),
                    '\r' => self.put('r'),
                    '\u{1b}' => self.put('e'),
                    '"' => self.put('"'),
                    '\\' => self.put('\\'),
                    '\u{85}' => self.put('N'),
                    '\u{a0}' => self.put('_'),
                    '\u{2028}' => self.put('L'),
                    '\u{2029}' => self.put('P'),
                    c => {
                        let v = u32::from(c);
                        let hex = if v <= 0xFF {
                            format!("x{v:02X}")
                        } else if v <= 0xFFFF {
                            format!("u{v:04X}")
                        } else {
                            format!("U{v:08X}")
                        };
                        for h in hex.chars() {
                            self.put(h);
                        }
                    }
                }
                spaces = false;
            } else if c == ' ' {
                if allow_breaks && !spaces && self.column > BEST_WIDTH && i > 0 && i + 1 < cc.len()
                {
                    self.write_indent();
                    if cc[i + 1] == ' ' {
                        self.put('\\');
                    }
                } else {
                    self.put(c);
                }
                spaces = true;
            } else {
                self.put(c);
                spaces = false;
            }
        }
        self.write_indicator("\"", false, false, false);
        self.whitespace = false;
        self.indention = false;
    }

    fn literal(&mut self, s: &str) {
        self.write_indicator("|", true, false, false);
        // `yaml_emitter_write_block_scalar_hints`.
        if s.starts_with(|c: char| c == ' ' || is_break(c)) {
            self.write_indicator("2", false, false, false);
        }
        let cc: Vec<char> = s.chars().collect();
        let n = cc.len();
        let chomp = if !is_break(cc[n - 1]) {
            Some("-")
        } else if n == 1 || is_break(cc[n - 2]) {
            Some("+")
        } else {
            None
        };
        if let Some(h) = chomp {
            self.write_indicator(h, false, false, false);
        }
        self.put_break();
        self.indention = true;
        self.whitespace = true;
        let mut breaks = true;
        for c in cc {
            if is_break(c) {
                self.write_break(c);
                self.indention = true;
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                self.put(c);
                self.indention = false;
                breaks = false;
            }
        }
    }
}

/// `yaml_emitter_check_simple_key` pour une clé.
fn is_simple_key(k: &Node) -> bool {
    match k {
        Node::Scalar(s, _) => !analyze(s).multiline && s.len() <= MAX_SIMPLE_KEY,
        Node::Seq(c) => c.is_empty(),
        Node::Map(c) => c.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn comme_kubectl() {
        let v = json!({
            "kind": "Pod",
            "apiVersion": "v1",
            "metadata": {"name": "a", "creationTimestamp": "2024-01-15T10:00:00Z",
                "labels": {"on": "yes", "n": "1"}},
            "spec": {"containers": [{"name": "c", "ports": [{"containerPort": 80}]}],
                "list": [], "map": {}, "nums": [1.5, 1.0, -0.0, 1e21, 0.000001]},
        });
        let want = "\
apiVersion: v1
kind: Pod
metadata:
  creationTimestamp: \"2024-01-15T10:00:00Z\"
  labels:
    \"n\": \"1\"
    \"on\": \"yes\"
  name: a
spec:
  containers:
  - name: c
    ports:
    - containerPort: 80
  list: []
  map: {}
  nums:
  - 1.5
  - 1
  - 0
  - 1e+21
  - 1e-06
";
        assert_eq!(json_to_yaml(&v).as_deref(), Ok(want));
    }

    #[test]
    fn tri_des_cles() {
        let mut keys = vec!["a10", "a9", "a1", "B", "b", "_x", "10", "9", "a09", "a010"];
        keys.sort_by(|a, b| {
            if key_less(a, b) {
                std::cmp::Ordering::Less
            } else if key_less(b, a) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        });
        assert_eq!(
            keys,
            ["_x", "9", "10", "B", "a1", "a9", "a09", "a10", "a010", "b"]
        );
    }

    #[test]
    fn nel_replie() {
        assert_eq!(fold_nel("\u{85}nel"), " nel");
        assert_eq!(fold_nel("a  \u{85}  b"), "a b");
        assert_eq!(fold_nel("a\u{85}\u{85} \u{85}b"), "a\n\nb");
        assert_eq!(fold_nel("a  b"), "a  b");
    }

    #[test]
    fn resolution_yaml_1_1() {
        for s in [
            "yes", "on", "~", "", "0x1F", "1_000", "017", "089", "1e3", ".5", "2024-1-5",
        ] {
            assert!(!plain_is_str(s), "{s:?} n'est pas une chaîne pour yaml.v2");
        }
        for s in [
            "<<",
            "0x",
            "1.2.3",
            "2024-13-01",
            "abc",
            "+",
            "-",
            ".",
            "1e400",
            "0xG",
        ] {
            assert!(plain_is_str(s), "{s:?} est une chaîne pour yaml.v2");
        }
    }

    #[test]
    fn repli_a_80_colonnes() {
        let long = "mot ".repeat(30).trim_end().to_owned();
        let out = json_to_yaml(&json!({ "k": long })).expect("yaml");
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines.len() > 1, "{out}");
        assert!(lines[1].starts_with("  mot"), "{out}");
    }
}
