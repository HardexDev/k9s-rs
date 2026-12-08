//! Décodage d'un [`Node`] dans une valeur Rust avec les règles de yaml.v3 (`decode.go`).

use std::collections::BTreeMap;

use serde_json::Value;

use super::YamlError;
use super::node::Node;
use super::resolve::{BINARY_TAG, NULL_TAG, Resolved, STR_TAG, resolve};

/// État du décodage : erreurs de type accumulées (`d.terrors`) et erreur fatale (`failf`).
#[derive(Debug, Default)]
pub struct Decoder {
    terrors: Vec<String>,
    fatal: Option<String>,
}

/// Décodage « à la Go » d'un nœud dans une valeur existante.
///
/// Renvoie `true` si la valeur a été affectée (le `good` de yaml.v3).
pub trait GoDecode {
    /// Décode `n` dans `self`.
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool;
}

impl Decoder {
    /// Termine le décodage : `Ok` si aucune erreur.
    ///
    /// # Errors
    /// [`YamlError::Syntax`] pour une erreur fatale, [`YamlError::Type`] pour des erreurs de type.
    pub fn finish(self) -> Result<(), YamlError> {
        if let Some(f) = self.fatal {
            return Err(YamlError::Syntax(f));
        }
        if self.terrors.is_empty() {
            Ok(())
        } else {
            Err(YamlError::Type(self.terrors))
        }
    }

    /// Vrai si une erreur fatale arrête le décodage.
    #[must_use]
    pub const fn failed(&self) -> bool {
        self.fatal.is_some()
    }

    /// Enregistre une erreur de type (`d.terror`).
    pub fn terror(&mut self, n: &Node, target: &str) {
        let value = match n {
            Node::Scalar(s) => format!(" `{}`", s.value),
            _ => String::new(),
        };
        self.terrors.push(format!(
            "cannot unmarshal {}{value} into {target}",
            n.short_tag()
        ));
    }

    /// Résout un scalaire non nul ; `Ok(None)` pour un `null`.
    pub(crate) fn scalar(&mut self, n: &Node) -> Option<(String, Resolved)> {
        let Node::Scalar(s) = n else { return None };
        if s.quoted {
            return Some((STR_TAG.into(), Resolved::Str(s.value.clone())));
        }
        match resolve(&s.tag, &s.value) {
            Ok((tag, Resolved::Str(v))) if tag == BINARY_TAG => {
                Some((tag, Resolved::Str(decode_base64(&v).unwrap_or(v))))
            }
            Ok(r) => Some(r),
            Err(e) => {
                self.fatal.get_or_insert(e);
                None
            }
        }
    }

    /// Entrées d'un mapping pour un struct ou une map, après le contrôle des clés en double.
    /// `None` si le nœud n'est pas un mapping (erreur de type sauf pour `null`).
    pub fn mapping<'n>(&mut self, n: &'n Node, target: &str) -> Option<&'n [(Node, Node)]> {
        if self.failed() {
            return None;
        }
        match n {
            Node::Map(items) => {
                let before = self.terrors.len();
                for (i, (ki, _)) in items.iter().enumerate() {
                    for (kj, _) in &items[i + 1..] {
                        if let (Node::Scalar(a), Node::Scalar(b)) = (ki, kj)
                            && a.value == b.value
                        {
                            self.terrors
                                .push(format!("mapping key {:?} already defined", b.value));
                        }
                    }
                }
                (self.terrors.len() == before).then_some(items.as_slice())
            }
            n if n.is_null() => None,
            n => {
                self.terror(n, target);
                None
            }
        }
    }

    /// Nom d'une clé de mapping décodée dans un `string` (texte brut, `None` pour `null`).
    pub fn key(&mut self, k: &Node) -> Option<String> {
        let mut s = String::new();
        s.go_decode(k, self).then_some(s)
    }

    /// Erreur « champ déjà renseigné » d'un struct.
    pub fn duplicate_field(&mut self, name: &str, target: &str) {
        self.terrors
            .push(format!("field {name} already set in type {target}"));
    }

    /// Décodage dans un `any` Go puis `json.Marshal` : `Err` si encoding/json refuse la valeur.
    pub fn any(&mut self, n: &Node) -> Result<Value, String> {
        match n {
            Node::Scalar(_) => match self.scalar(n) {
                None | Some((_, Resolved::Null)) => Ok(Value::Null),
                Some((_, Resolved::Bool(b))) => Ok(Value::Bool(b)),
                Some((_, Resolved::Int(i))) => Ok(Value::from(i)),
                Some((_, Resolved::Uint(u))) => Ok(Value::from(u)),
                Some((_, Resolved::Float(f))) => serde_json::Number::from_f64(f)
                    .map(Value::Number)
                    .ok_or_else(|| format!("json: unsupported value: {f}")),
                Some((_, Resolved::Str(s) | Resolved::Timestamp(s))) => Ok(Value::String(s)),
            },
            Node::Seq(items) => items.iter().map(|i| self.any(i)).collect(),
            Node::Map(_) => {
                let Some(items) = self.mapping(n, "interface {}") else {
                    return Ok(Value::Null);
                };
                let string_keys = items
                    .iter()
                    .all(|(k, _)| matches!(k.short_tag().as_str(), STR_TAG | "!!merge"));
                let mut m = serde_json::Map::new();
                let mut err = None;
                for (k, v) in items {
                    let val = self.any(v);
                    let Some(key) = self.key(k) else { continue };
                    match val {
                        Ok(val) => {
                            m.insert(key, val);
                        }
                        Err(e) => err = Some(e),
                    }
                }
                if !string_keys {
                    return Err("json: unsupported type: map[interface {}]interface {}".into());
                }
                err.map_or(Ok(Value::Object(m)), Err)
            }
        }
    }
}

fn decode_base64(s: &str) -> Option<String> {
    const ALPHA: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = u32::try_from(ALPHA.iter().position(|a| *a == c)?).ok()?;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buf >> bits) & 0xff).ok()?);
        }
    }
    String::from_utf8(out).ok()
}

impl GoDecode for String {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        match n {
            Node::Scalar(s) => match d.scalar(n) {
                None | Some((_, Resolved::Null)) => false,
                Some((tag, Resolved::Str(v))) if tag == BINARY_TAG => {
                    *self = v;
                    true
                }
                Some(_) => {
                    self.clone_from(&s.value);
                    true
                }
            },
            _ => {
                d.terror(n, "string");
                false
            }
        }
    }
}

impl GoDecode for bool {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        if !matches!(n, Node::Scalar(_)) {
            d.terror(n, "bool");
            return false;
        }
        match d.scalar(n) {
            None | Some((_, Resolved::Null)) => false,
            Some((_, Resolved::Bool(b))) => {
                *self = b;
                true
            }
            Some((_, Resolved::Str(s))) => match s.as_str() {
                "y" | "Y" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" => {
                    *self = true;
                    true
                }
                "n" | "N" | "no" | "No" | "NO" | "off" | "Off" | "OFF" => {
                    *self = false;
                    true
                }
                _ => {
                    d.terror(n, "bool");
                    false
                }
            },
            Some(_) => {
                d.terror(n, "bool");
                false
            }
        }
    }
}

macro_rules! go_int {
    ($($t:ty => $go:literal),*) => {$(
        impl GoDecode for $t {
            fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
                if !matches!(n, Node::Scalar(_)) {
                    d.terror(n, $go);
                    return false;
                }
                let v: Option<$t> = match d.scalar(n) {
                    None | Some((_, Resolved::Null)) => return false,
                    Some((_, Resolved::Int(i))) => <$t>::try_from(i).ok(),
                    Some((_, Resolved::Uint(u))) => {
                        i64::try_from(u).ok().and_then(|i| <$t>::try_from(i).ok())
                    }
                    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
                    Some((_, Resolved::Float(f))) if f <= i64::MAX as f64 => {
                        <$t>::try_from(f as i64).ok()
                    }
                    Some(_) => None,
                };
                if let Some(v) = v {
                    *self = v;
                    true
                } else {
                    d.terror(n, $go);
                    false
                }
            }
        }
    )*};
}

go_int!(i64 => "int64", i32 => "int32");

macro_rules! go_float {
    ($($t:ty => $go:literal),*) => {$(
        impl GoDecode for $t {
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
                if !matches!(n, Node::Scalar(_)) {
                    d.terror(n, $go);
                    return false;
                }
                let v = match d.scalar(n) {
                    None | Some((_, Resolved::Null)) => return false,
                    Some((_, Resolved::Int(i))) => i as f64,
                    Some((_, Resolved::Uint(u))) => u as f64,
                    Some((_, Resolved::Float(f))) => f,
                    Some(_) => {
                        d.terror(n, $go);
                        return false;
                    }
                };
                *self = v as $t;
                true
            }
        }
    )*};
}

go_float!(f32 => "float32", f64 => "float64");

impl<T: GoDecode + Default> GoDecode for Vec<T> {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        match n {
            Node::Seq(items) => {
                let mut out = Vec::with_capacity(items.len());
                for i in items {
                    let mut e = T::default();
                    if e.go_decode(i, d) {
                        out.push(e);
                    }
                }
                *self = out;
                true
            }
            n if n.is_null() => {
                self.clear();
                true
            }
            n => {
                d.terror(n, "[]T");
                false
            }
        }
    }
}

impl<T: GoDecode + Default> GoDecode for BTreeMap<String, T> {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        if n.is_null() {
            self.clear();
            return true;
        }
        let Some(items) = d.mapping(n, "map[string]T") else {
            return false;
        };
        for (k, v) in items {
            let Some(key) = d.key(k) else { continue };
            let mut e = T::default();
            let null = v.short_tag() == NULL_TAG;
            if e.go_decode(v, d) || (null && !self.contains_key(&key)) {
                self.insert(key, e);
            }
        }
        true
    }
}

/// Un pointeur Go : `null` le remet à `nil`, sinon on décode dans la valeur pointée
/// (allouée si besoin, et qui reste allouée même si le décodage échoue).
impl<T: GoDecode + Default> GoDecode for Option<T> {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        if n.is_null() {
            *self = None;
            return true;
        }
        self.get_or_insert_with(T::default).go_decode(n, d)
    }
}

impl<T: GoDecode + Default> GoDecode for Box<T> {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        self.as_mut().go_decode(n, d)
    }
}

/// Déclare un struct Go : décodage (`GoDecode`) et encodage (`GoEncode`) avec les noms des tags
/// yaml. `[omitempty]` reproduit l'option du même nom.
#[macro_export]
macro_rules! go_yaml_struct {
    ($ty:ident { $($field:ident => $name:literal $([$flag:ident])?),* $(,)? }) => {
        impl $crate::yaml::GoDecode for $ty {
            fn go_decode(
                &mut self,
                n: &$crate::yaml::Node,
                d: &mut $crate::yaml::Decoder,
            ) -> bool {
                let Some(items) = d.mapping(n, stringify!($ty)) else {
                    return false;
                };
                let mut done: Vec<&'static str> = Vec::new();
                for (k, v) in items {
                    if d.failed() {
                        return false;
                    }
                    let Some(key) = d.key(k) else { continue };
                    match key.as_str() {
                        $($name => {
                            if done.contains(&$name) {
                                d.duplicate_field($name, stringify!($ty));
                                continue;
                            }
                            done.push($name);
                            $crate::yaml::GoDecode::go_decode(&mut self.$field, v, d);
                        })*
                        _ => {}
                    }
                }
                true
            }
        }

        impl $crate::yaml::GoEncode for $ty {
            fn go_encode(&self) -> $crate::yaml::Out {
                #[allow(unused_mut)]
                let mut m: Vec<(String, $crate::yaml::Out)> = Vec::new();
                $(
                    if !$crate::go_yaml_struct!(@omit self.$field $(, $flag)?) {
                        m.push(($name.to_owned(), $crate::yaml::GoEncode::go_encode(&self.$field)));
                    }
                )*
                $crate::yaml::Out::Map(m)
            }

            fn is_zero(&self) -> bool {
                true $(&& $crate::yaml::GoEncode::is_zero(&self.$field))*
            }
        }
    };
    (@omit $e:expr) => { false };
    (@omit $e:expr, omitempty) => { $crate::yaml::GoEncode::is_zero(&$e) };
}

#[cfg(test)]
mod tests {
    use super::super::{YamlError, unmarshal};
    use super::*;

    #[derive(Debug, Default, PartialEq)]
    struct T {
        s: String,
        i: i32,
        b: bool,
        f: f32,
        v: Vec<String>,
        m: BTreeMap<String, String>,
        p: Option<bool>,
    }
    crate::go_yaml_struct!(T { s => "s", i => "i", b => "b", f => "f", v => "v", m => "m", p => "p" });

    #[test]
    fn partial_decode() {
        let mut t = T {
            s: "keep".into(),
            ..T::default()
        };
        let r = unmarshal(
            b"s: ~\ni: 2.9\nb: yes\nf: 3\nv: [a, [x], 1]\nm: {a: 1}\np: [1]\n",
            &mut t,
        );
        assert!(matches!(r, Err(YamlError::Type(ref e)) if e.len() == 2));
        assert_eq!(t.s, "keep");
        assert_eq!(t.i, 2);
        assert!(t.b);
        assert!((t.f - 3.0).abs() < f32::EPSILON);
        assert_eq!(t.v, vec!["a".to_owned(), "1".to_owned()]);
        assert_eq!(t.m.get("a").map(String::as_str), Some("1"));
        assert_eq!(t.p, Some(false));
    }

    #[test]
    fn duplicate_keys_skip_mapping() {
        let mut t = T::default();
        assert!(unmarshal(b"s: a\ns: b\n", &mut t).is_err());
        assert_eq!(t.s, "");
    }

    #[test]
    fn syntax_error() {
        let mut t = T::default();
        assert!(matches!(
            unmarshal(b"s: [\n", &mut t),
            Err(YamlError::Syntax(_))
        ));
    }
}
