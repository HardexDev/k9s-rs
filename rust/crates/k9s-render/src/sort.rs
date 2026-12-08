//! Comparaisons de tri (`model1/helpers.go`) : ordre naturel, nombres, durées et capacités.

use k9s_kube::natural_less;

use crate::quantity::Quantity;
use crate::row::Row;

/// `durationToSeconds` : une durée humanisée (`1y2d`, `3h25m`…) en secondes. Les valeurs qui ne
/// commencent pas par un chiffre (`<unknown>`, `n/a`…) valent `i64::MAX` et se trient en dernier.
///
/// Port exact du Go : les caractères qui ne sont pas une unité s'accumulent comme des chiffres, et
/// un nombre sans unité finale est ignoré.
pub(crate) fn duration_to_seconds(duration: &str) -> i64 {
    let Some(first) = duration.bytes().next() else {
        return 0;
    };
    if !first.is_ascii_digit() {
        return i64::MAX;
    }
    let mut num: Vec<char> = Vec::with_capacity(5);
    let mut n: i64 = 0;
    for r in duration.chars() {
        let m: i64 = match r {
            'y' => 365 * 24 * 60 * 60,
            'd' => 24 * 60 * 60,
            'h' => 60 * 60,
            'm' => 60,
            's' => 1,
            _ => {
                num.push(r);
                continue;
            }
        };
        n = n.wrapping_add(runes_to_num(&num).wrapping_mul(m));
        num.clear();
    }
    n
}

/// `runesToNum` : `r - '0'` par position, sans vérifier que `r` est un chiffre (comme le Go).
fn runes_to_num(rr: &[char]) -> i64 {
    let mut r: i64 = 0;
    let mut m: i64 = 1;
    for &c in rr.iter().rev() {
        let v = i64::from(u32::from(c)) - i64::from(b'0');
        r = r.wrapping_add(v.wrapping_mul(m));
        m = m.wrapping_mul(10);
    }
    r
}

/// `capacityToNumber` : une quantité k8s en unités ; vide vaut 0, invalide vaut `i64::MAX`.
pub(crate) fn capacity_to_number(capacity: &str) -> i64 {
    let c = capacity.trim();
    if c.is_empty() {
        return 0;
    }
    Quantity::parse(c).map_or(i64::MAX, |q| q.value())
}

fn less_number(s1: &str, s2: &str) -> bool {
    natural_less(&s1.replace(',', ""), &s2.replace(',', ""))
}

/// `Less` : `v1` avant `v2`, selon le mode ; à valeurs égales, par identifiant.
#[must_use]
pub fn less(
    is_number: bool,
    is_duration: bool,
    is_capacity: bool,
    id1: &str,
    id2: &str,
    v1: &str,
    v2: &str,
) -> bool {
    let (lt, equal) = if is_number {
        (less_number(v1, v2), false)
    } else if is_duration {
        let (d1, d2) = (duration_to_seconds(v1), duration_to_seconds(v2));
        (d1 < d2, d1 == d2)
    } else if is_capacity {
        let (c1, c2) = (capacity_to_number(v1), capacity_to_number(v2));
        (c1 < c2, c1 == c2)
    } else {
        (natural_less(v1, v2), false)
    };
    if v1 == v2 || equal {
        return natural_less(id1, id2);
    }
    lt
}

/// `lessRow` : par horodatage (plus récent d'abord) si `is_age`, sinon par cellule.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "signature de model1.lessRow"
)]
pub(crate) fn less_row(
    is_age: bool,
    is_number: bool,
    is_duration: bool,
    is_capacity: bool,
    idx: usize,
    r1: &Row,
    r2: &Row,
) -> bool {
    if is_age {
        if r1.age == r2.age {
            return natural_less(&r1.id, &r2.id);
        }
        // Plus récent = plus jeune = âge plus petit : en premier.
        return r1.age > r2.age;
    }
    let v1 = r1.fields.get(idx).map_or("", String::as_str);
    let v2 = r2.fields.get(idx).map_or("", String::as_str);
    less(is_number, is_duration, is_capacity, &r1.id, &r2.id, v1, v2)
}
