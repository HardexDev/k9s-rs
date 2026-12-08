//! Tri naturel de `fvbommel/sortorder` v1.2.1 (`NaturalCompare`), porté octet pour octet :
//! les suites de chiffres se comparent par valeur, les zéros de tête départagent (« 2 » < « 02 »),
//! le reste se compare octet par octet. Seuls les chiffres ASCII comptent.

use std::cmp::Ordering;

/// Compare deux chaînes dans l'ordre naturel de k9s.
#[must_use]
pub fn natural_compare(a: &str, b: &str) -> Ordering {
    let (s1, s2) = (a.as_bytes(), b.as_bytes());
    let (mut i1, mut i2) = (0, 0);
    while i1 < s1.len() && i2 < s2.len() {
        let (c1, c2) = (s1[i1], s2[i2]);
        let (d1, d2) = (c1.is_ascii_digit(), c2.is_ascii_digit());
        if d1 != d2 {
            // Une partie non numérique s'est arrêtée : celle qui continue passe après.
            return if d1 {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        if !d1 {
            if c1 != c2 {
                return c1.cmp(&c2);
            }
            i1 += 1;
            i2 += 1;
            continue;
        }
        while i1 < s1.len() && s1[i1] == b'0' {
            i1 += 1;
        }
        while i2 < s2.len() && s2[i2] == b'0' {
            i2 += 1;
        }
        let (nz1, nz2) = (i1, i2);
        while i1 < s1.len() && s1[i1].is_ascii_digit() {
            i1 += 1;
        }
        while i2 < s2.len() && s2[i2].is_ascii_digit() {
            i2 += 1;
        }
        let (l1, l2) = (i1 - nz1, i2 - nz2);
        if l1 != l2 {
            return l1.cmp(&l2);
        }
        let (n1, n2) = (&s1[nz1..i1], &s2[nz2..i2]);
        if n1 != n2 {
            return n1.cmp(n2);
        }
        if nz1 != nz2 {
            return nz1.cmp(&nz2);
        }
    }
    s1.len().cmp(&s2.len())
}

/// `sortorder.NaturalLess`.
#[must_use]
pub fn natural_less(a: &str, b: &str) -> bool {
    natural_compare(a, b) == Ordering::Less
}
