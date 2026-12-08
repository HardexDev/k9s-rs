//! Encodage d'une valeur Rust en arbre [`Out`], avec les règles de `yaml.Marshal`.

use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Arbre de sortie, dans l'ordre d'émission.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// `null` (pointeur nil).
    Null,
    /// Booléen.
    Bool(bool),
    /// Entier.
    Int(i64),
    /// Flottant ; `true` pour un `float32` Go.
    Float(f64, bool),
    /// Chaîne.
    Str(String),
    /// Séquence.
    Seq(Vec<Self>),
    /// Mapping : champs de struct dans l'ordre déclaré, clés de map triées par [`key_less`].
    Map(Vec<(String, Self)>),
}

/// Encodage « à la Go » (`yaml.Marshal`).
pub trait GoEncode {
    /// Arbre de sortie.
    fn go_encode(&self) -> Out;
    /// Valeur nulle au sens de `omitempty`.
    fn is_zero(&self) -> bool;
}

impl GoEncode for String {
    fn go_encode(&self) -> Out {
        Out::Str(self.clone())
    }
    fn is_zero(&self) -> bool {
        self.is_empty()
    }
}

impl GoEncode for bool {
    fn go_encode(&self) -> Out {
        Out::Bool(*self)
    }
    fn is_zero(&self) -> bool {
        !*self
    }
}

impl GoEncode for i64 {
    fn go_encode(&self) -> Out {
        Out::Int(*self)
    }
    fn is_zero(&self) -> bool {
        *self == 0
    }
}

impl GoEncode for i32 {
    fn go_encode(&self) -> Out {
        Out::Int(i64::from(*self))
    }
    fn is_zero(&self) -> bool {
        *self == 0
    }
}

impl GoEncode for f32 {
    fn go_encode(&self) -> Out {
        Out::Float(f64::from(*self), true)
    }
    fn is_zero(&self) -> bool {
        *self == 0.0
    }
}

impl GoEncode for f64 {
    fn go_encode(&self) -> Out {
        Out::Float(*self, false)
    }
    fn is_zero(&self) -> bool {
        *self == 0.0
    }
}

impl<T: GoEncode> GoEncode for Vec<T> {
    fn go_encode(&self) -> Out {
        Out::Seq(self.iter().map(GoEncode::go_encode).collect())
    }
    fn is_zero(&self) -> bool {
        self.is_empty()
    }
}

impl<T: GoEncode> GoEncode for BTreeMap<String, T> {
    fn go_encode(&self) -> Out {
        let mut keys: Vec<&String> = self.keys().collect();
        keys.sort_by(|a, b| {
            if key_less(a, b) {
                Ordering::Less
            } else if key_less(b, a) {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        });
        Out::Map(
            keys.into_iter()
                .filter_map(|k| self.get(k).map(|v| (k.clone(), v.go_encode())))
                .collect(),
        )
    }
    fn is_zero(&self) -> bool {
        self.is_empty()
    }
}

impl<T: GoEncode> GoEncode for Option<T> {
    fn go_encode(&self) -> Out {
        self.as_ref().map_or(Out::Null, GoEncode::go_encode)
    }
    fn is_zero(&self) -> bool {
        self.is_none()
    }
}

impl<T: GoEncode> GoEncode for Box<T> {
    fn go_encode(&self) -> Out {
        self.as_ref().go_encode()
    }
    fn is_zero(&self) -> bool {
        self.as_ref().is_zero()
    }
}

/// Ordre des clés de map de yaml.v3 (`keyList.Less`) : les suites de chiffres se comparent
/// comme des nombres, les lettres passent avant les autres caractères.
#[must_use]
pub fn key_less(a: &str, b: &str) -> bool {
    let ar: Vec<char> = a.chars().collect();
    let br: Vec<char> = b.chars().collect();
    let mut digits = false;
    let mut i = 0;
    while i < ar.len() && i < br.len() {
        if ar[i] == br[i] {
            digits = ar[i].is_numeric();
            i += 1;
            continue;
        }
        let al = ar[i].is_alphabetic();
        let bl = br[i].is_alphabetic();
        if al && bl {
            return ar[i] < br[i];
        }
        if al || bl {
            return if digits { al } else { bl };
        }
        let (mut an, mut bn) = (0i64, 0i64);
        if ar[i] == '0' || br[i] == '0' {
            let mut j = i;
            while j > 0 && ar[j - 1].is_numeric() {
                j -= 1;
                if ar[j] != '0' {
                    an = 1;
                    bn = 1;
                    break;
                }
            }
        }
        let mut ai = i;
        while ai < ar.len() && ar[ai].is_ascii_digit() {
            an = an
                .wrapping_mul(10)
                .wrapping_add(i64::from(ar[ai] as u8 - b'0'));
            ai += 1;
        }
        let mut bi = i;
        while bi < br.len() && br[bi].is_ascii_digit() {
            bn = bn
                .wrapping_mul(10)
                .wrapping_add(i64::from(br[bi] as u8 - b'0'));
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

#[cfg(test)]
mod tests {
    use super::key_less;

    #[test]
    fn natural_key_order() {
        assert!(key_less("ns2", "ns10"));
        assert!(key_less("a", "b"));
        assert!(key_less("cpu", "memory"));
        assert!(!key_less("b", "a"));
        assert!(key_less("a", "ab"));
    }
}
