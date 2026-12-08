//! Le parser (`parser.go`). Les fonctions récursives de Go (`parseInsideAction` qui se rappelle
//! après chaque jeton) deviennent des boucles ; l'ordre des jetons et les erreurs restent ceux de Go.
//! Les positions sont des index d'octets, comme en Go.

use crate::{
    error::Error,
    node::{Node, ParamsEntry},
    unicode::{is_digit, is_letter, sharp_u},
};

/// Découpe un template en nœuds : du texte et une `Node::List` par action `{…}`.
///
/// C'est `Parse(name, text).Root.Nodes` de client-go ; le nom ne sert à rien en Go non plus.
pub fn parse(text: &str) -> Result<Vec<Node>, Error> {
    Parser {
        input: text,
        pos: 0,
        start: 0,
        width: 0,
    }
    .parse()
}

/// `parseAction` : parse `{text}` et renvoie les nœuds de la première action.
fn parse_action(text: &str) -> Result<Vec<Node>, Error> {
    let root = parse(&format!("{{{text}}}"))?;
    Ok(match root.into_iter().next() {
        Some(Node::List(nodes)) => nodes,
        _ => Vec::new(),
    })
}

struct Parser<'s> {
    input: &'s str,
    pos: usize,
    start: usize,
    width: usize,
}

impl<'s> Parser<'s> {
    fn parse(mut self) -> Result<Vec<Node>, Error> {
        let mut root = Vec::new();
        loop {
            // parseText
            loop {
                if self.rest().starts_with('{') {
                    if self.pos > self.start {
                        root.push(Node::Text(self.consume_text().to_string()));
                    }
                    break;
                }
                if self.next().is_none() {
                    if self.pos > self.start {
                        root.push(Node::Text(self.consume_text().to_string()));
                    }
                    return Ok(root);
                }
            }
            // parseLeftDelim, puis parseInsideAction jusqu'à parseRightDelim.
            self.pos += 1;
            self.consume_text();
            let mut list = Vec::new();
            self.parse_inside_action(&mut list)?;
            root.push(Node::List(list));
        }
    }

    fn rest(&self) -> &'s str {
        &self.input[self.pos..]
    }

    fn consume_text(&mut self) -> &'s str {
        let value = &self.input[self.start..self.pos];
        self.start = self.pos;
        value
    }

    fn next(&mut self) -> Option<char> {
        let Some(c) = self.rest().chars().next() else {
            self.width = 0;
            return None;
        };
        self.width = c.len_utf8();
        self.pos += self.width;
        Some(c)
    }

    fn peek(&mut self) -> Option<char> {
        let r = self.next();
        self.backup();
        r
    }

    fn backup(&mut self) {
        self.pos -= self.width;
    }

    /// L'octet deux crans avant la position : celui qui précède le guillemet qu'on vient de lire.
    fn escaped(&self) -> bool {
        self.pos >= 2 && self.input.as_bytes()[self.pos - 2] == b'\\'
    }

    /// Lit les jetons d'une action jusqu'au `}` qui la ferme.
    fn parse_inside_action(&mut self, cur: &mut Vec<Node>) -> Result<(), Error> {
        loop {
            let rest = self.rest();
            if rest.starts_with('}') {
                self.pos += 1;
                self.consume_text();
                return Ok(());
            }
            if rest.starts_with("[?(") {
                self.parse_filter(cur)?;
                continue;
            }
            if rest.starts_with("..") {
                self.parse_recursive(cur)?;
                continue;
            }
            match self.next() {
                None | Some('\r' | '\n') => return Err(Error::new("unclosed action")),
                Some(' ' | '@' | '$') => {
                    self.consume_text();
                }
                Some('[') => self.parse_array(cur)?,
                Some(q @ ('"' | '\'')) => self.parse_quote(cur, q)?,
                Some('.') => self.parse_field(cur),
                Some(r) if r == '+' || r == '-' || is_digit(r) => {
                    self.backup();
                    self.parse_number(cur)?;
                }
                Some(r) if is_alpha_numeric(r) => {
                    self.backup();
                    self.parse_identifier(cur);
                }
                Some(r) => {
                    return Err(Error::new(format!(
                        "unrecognized character in action: {}",
                        sharp_u(r)
                    )));
                }
            }
        }
    }

    /// Mots réservés (`range`, `end`) et booléens.
    fn parse_identifier(&mut self, cur: &mut Vec<Node>) {
        while !is_terminator(self.next()) {}
        self.backup();
        let value = self.consume_text();
        cur.push(match value {
            "true" => Node::Bool(true),
            "false" => Node::Bool(false),
            _ => Node::Identifier(value.to_string()),
        });
    }

    fn parse_recursive(&mut self, cur: &mut Vec<Node>) -> Result<(), Error> {
        if matches!(cur.last(), Some(Node::Recursive)) {
            return Err(Error::new("invalid multiple recursive descent"));
        }
        self.pos += 2;
        self.consume_text();
        cur.push(Node::Recursive);
        if self.peek().is_some_and(is_alpha_numeric) {
            self.parse_field(cur);
        }
        Ok(())
    }

    fn parse_number(&mut self, cur: &mut Vec<Node>) -> Result<(), Error> {
        if matches!(self.peek(), Some('+' | '-')) {
            self.next();
        }
        loop {
            match self.next() {
                Some(r) if r == '.' || is_digit(r) => {}
                _ => {
                    self.backup();
                    break;
                }
            }
        }
        let value = self.consume_text();
        if let Ok(i) = value.parse::<i64>() {
            cur.push(Node::Int(i));
            return Ok(());
        }
        // strconv.ParseFloat refuse un dépassement (±Inf), Rust le rend sans erreur.
        match value.parse::<f64>() {
            Ok(f) if f.is_finite() => {
                cur.push(Node::Float(f));
                Ok(())
            }
            _ => Err(Error::new(format!("cannot parse number {value}"))),
        }
    }

    /// Index, tranche `[a:b:c]`, clé `['k']` ou union `[a,b]`.
    fn parse_array(&mut self, cur: &mut Vec<Node>) -> Result<(), Error> {
        loop {
            match self.next() {
                None | Some('\n') => return Err(Error::new("unterminated array")),
                Some(']') => break,
                Some(_) => {}
            }
        }
        let text = self.consume_text();
        let mut text = &text[1..text.len() - 1];
        if text == "*" {
            text = ":";
        }

        if text.contains(',') {
            let mut union = Vec::new();
            for s in text.split(',') {
                union.push(Node::List(parse_action(&format!(
                    "[{}]",
                    s.trim_matches(' ')
                ))?));
            }
            cur.push(Node::Union(union));
            return Ok(());
        }

        if let Some(key) = dict_key(text) {
            cur.extend(parse_action(&format!(".{key}"))?);
            return Ok(());
        }

        let Some(groups) = slice_groups(text) else {
            return Err(Error::new(format!("invalid array index {text}")));
        };
        let mut params = [ParamsEntry::default(); 3];
        for (i, group) in groups.into_iter().enumerate() {
            if group.is_empty() {
                if i == 1 {
                    params[1] = ParamsEntry {
                        value: params[0].value.wrapping_add(1),
                        known: true,
                        derived: true,
                    };
                }
                continue;
            }
            let v = if i > 0 { &group[1..] } else { group };
            if i > 0 && v.is_empty() {
                continue;
            }
            let value = v
                .parse::<i64>()
                .map_err(|_| Error::new(format!("array index {v} is not a number")))?;
            params[i] = ParamsEntry {
                value,
                known: true,
                derived: false,
            };
        }
        cur.push(Node::Array(params));
        Ok(())
    }

    /// `[?(…)]` : la parenthèse fermante compte seulement hors du premier couple de guillemets.
    fn parse_filter(&mut self, cur: &mut Vec<Node>) -> Result<(), Error> {
        self.pos += 3;
        self.consume_text();
        let (mut begin, mut end) = (false, false);
        let mut pair = '"';
        loop {
            match self.next() {
                None | Some('\n') => return Err(Error::new("unterminated filter")),
                Some(r @ ('"' | '\'')) => {
                    if !begin {
                        begin = true;
                        pair = r;
                        continue;
                    }
                    if !self.escaped() && r == pair {
                        end = true;
                    }
                }
                Some(')') if begin == end => break,
                Some(_) => {}
            }
        }
        if self.next() != Some(']') {
            return Err(Error::new("unclosed array expect ]"));
        }
        let text = self.consume_text();
        let text = &text[..text.len() - 2];
        let node = match filter_split(text) {
            None => Node::Filter {
                left: Box::new(Node::List(parse_action(text)?)),
                right: Box::new(Node::List(Vec::new())),
                operator: "exists".to_string(),
            },
            Some((left, op, right)) => {
                let left = parse_action(left)?;
                let right = parse_action(right)?;
                Node::Filter {
                    left: Box::new(Node::List(left)),
                    right: Box::new(Node::List(right)),
                    operator: op.to_string(),
                }
            }
        };
        cur.push(node);
        Ok(())
    }

    fn parse_quote(&mut self, cur: &mut Vec<Node>, end: char) -> Result<(), Error> {
        loop {
            match self.next() {
                None | Some('\n') => return Err(Error::new("unterminated quoted string")),
                Some(r) if r == end && !self.escaped() => break,
                Some(_) => {}
            }
        }
        let value = self.consume_text();
        let s = unquote_extend(value)
            .ok_or_else(|| Error::new(format!("unquote string {value} error invalid syntax")))?;
        cur.push(Node::Text(s));
        Ok(())
    }

    fn parse_field(&mut self, cur: &mut Vec<Node>) {
        self.consume_text();
        while self.advance() {}
        let value = self.consume_text();
        cur.push(if value == "*" {
            Node::Wildcard
        } else {
            Node::Field(value.replace('\\', ""))
        });
    }

    /// Avance jusqu'au prochain terminateur non échappé.
    fn advance(&mut self) -> bool {
        let r = self.next();
        if r == Some('\\') {
            self.next();
        } else if is_terminator(r) {
            self.backup();
            return false;
        }
        true
    }
}

/// Un caractère qui peut suivre un identifiant ; `None` est la fin du texte.
fn is_terminator(r: Option<char>) -> bool {
    matches!(
        r,
        None | Some(' ' | '\t' | '\r' | '\n' | '.' | ',' | '[' | ']' | '$' | '@' | '{' | '}')
    )
}

fn is_alpha_numeric(r: char) -> bool {
    r == '_' || is_letter(r) || is_digit(r)
}

/// `^'([^']*)'$`.
fn dict_key(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    (!inner.contains('\'')).then_some(inner)
}

/// `^(-?[\d]*)(:-?[\d]*)?(:-?[\d]*)?$` (chiffres ASCII, comme RE2) : les trois groupes, vides
/// quand ils manquent ; les deux derniers gardent leur `:`.
fn slice_groups(text: &str) -> Option<[&str; 3]> {
    let b = text.as_bytes();
    let mut i = 0;
    let number = |i: &mut usize| {
        if b.get(*i) == Some(&b'-') {
            *i += 1;
        }
        while b.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
    };
    number(&mut i);
    let mut groups = [&text[..i], "", ""];
    for g in &mut groups[1..] {
        if b.get(i) == Some(&b':') {
            let s = i;
            i += 1;
            number(&mut i);
            *g = &text[s..i];
        }
    }
    (i == b.len()).then_some(groups)
}

/// `^([^!<>=]+)([!<>=]+)(.+?)$` : gauche, opérateur (le plus long qui laisse un caractère à droite)
/// et droite.
fn filter_split(text: &str) -> Option<(&str, &str, &str)> {
    let is_op = |c: &u8| matches!(c, b'!' | b'<' | b'>' | b'=');
    let b = text.as_bytes();
    let i = b.iter().position(is_op).filter(|&i| i > 0)?;
    let mut j = i + b[i..].iter().take_while(|c| is_op(c)).count();
    if j == b.len() {
        if j - i < 2 {
            return None;
        }
        j -= 1;
    }
    Some((&text[..i], &text[i..j], &text[j..]))
}

/// `UnquoteExtend` : `strconv.Unquote` qui accepte aussi les apostrophes. `None` est `ErrSyntax`.
///
/// Un `\xNN` ou un octal au-dessus de 0x7F donne en Go un octet seul, donc une chaîne qui n'est
/// pas de l'UTF-8 ; le port le remplace par U+FFFD.
pub(crate) fn unquote_extend(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let n = b.len();
    if n < 2 || b[0] != b[n - 1] || !matches!(b[0], b'"' | b'\'') {
        return None;
    }
    let quote = b[0];
    let mut s = &b[1..n - 1];
    if !s.contains(&b'\\') && !s.contains(&quote) {
        return Some(String::from_utf8_lossy(s).into_owned());
    }
    let mut buf = Vec::with_capacity(3 * s.len() / 2);
    while !s.is_empty() {
        let (c, multibyte, tail) = unquote_char(s, quote)?;
        s = tail;
        if c < 0x80 || !multibyte {
            buf.push(c as u8);
        } else {
            let ch = char::from_u32(c)?;
            buf.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// `strconv.UnquoteChar` sur des octets : (valeur, multi-octets, reste).
fn unquote_char(s: &[u8], quote: u8) -> Option<(u32, bool, &[u8])> {
    let c = *s.first()?;
    if c == quote {
        return None;
    }
    if c >= 0x80 {
        let w = match c {
            0xF0.. => 4,
            0xE0.. => 3,
            _ => 2,
        };
        let ch = std::str::from_utf8(s.get(..w)?).ok()?.chars().next()?;
        return Some((u32::from(ch), true, &s[w..]));
    }
    if c != b'\\' {
        return Some((u32::from(c), false, &s[1..]));
    }
    let c = *s.get(1)?;
    let mut s = &s[2..];
    let mut multibyte = false;
    let value = match c {
        b'a' => 7,
        b'b' => 8,
        b'f' => 12,
        b'n' => 10,
        b'r' => 13,
        b't' => 9,
        b'v' => 11,
        b'x' | b'u' | b'U' => {
            let n = match c {
                b'x' => 2,
                b'u' => 4,
                _ => 8,
            };
            let mut v: u32 = 0;
            for &h in s.get(..n)? {
                v = v << 4 | char::from(h).to_digit(16)?;
            }
            s = &s[n..];
            if c != b'x' {
                char::from_u32(v)?;
                multibyte = true;
            }
            v
        }
        b'0'..=b'7' => {
            let mut v = u32::from(c - b'0');
            for &d in s.get(..2)? {
                if !(b'0'..=b'7').contains(&d) {
                    return None;
                }
                v = v << 3 | u32::from(d - b'0');
            }
            s = &s[2..];
            if v > 255 {
                return None;
            }
            v
        }
        b'\\' => u32::from(b'\\'),
        b'\'' | b'"' if c == quote => u32::from(c),
        _ => return None,
    };
    Some((value, multibyte, s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regex_du_parser() {
        assert_eq!(dict_key("'a.b'"), Some("a.b"));
        assert_eq!(dict_key("'"), None);
        assert_eq!(slice_groups("1:-2:3"), Some(["1", ":-2", ":3"]));
        assert_eq!(slice_groups(""), Some(["", "", ""]));
        assert_eq!(slice_groups("1:2:3:4"), None);
        assert_eq!(filter_split("@.a==1"), Some(("@.a", "==", "1")));
        assert_eq!(filter_split("@=="), Some(("@", "=", "=")));
        assert_eq!(filter_split("@="), None);
        assert_eq!(filter_split("==1"), None);
    }

    #[test]
    fn unquote() {
        assert_eq!(unquote_extend(r#""a\tb""#).as_deref(), Some("a\tb"));
        assert_eq!(unquote_extend(r"'it\'s'").as_deref(), Some("it's"));
        assert_eq!(unquote_extend(r#""\101\x41é""#).as_deref(), Some("AAé"));
        assert_eq!(unquote_extend(r#""\é""#), None);
        assert_eq!(unquote_extend(r#"'\"'"#), None);
    }
}
