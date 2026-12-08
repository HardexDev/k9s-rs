//! Quantités k8s (`k8s.io/apimachinery/pkg/api/resource`) : juste ce que le rendu lit, à savoir
//! `ParseQuantity`, `Add`, `MilliValue`, `Value` et `String` (forme canonique).
//!
//! Une quantité est gardée en nano-unités dans un `i128`, arrondie à la nano-unité supérieure
//! (en valeur absolue) comme `ParseQuantity`. Écart connu : les valeurs qui débordent un `int64` en
//! Go (au-delà de ~9,2 × 10¹⁸ unités ou milli-unités) ne reproduisent pas ses débordements.

use std::fmt;
use std::ops::{Add, AddAssign};

const NANO: i128 = 1_000_000_000;

/// Une quantité, en nano-unités.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Quantity(i128);

/// Erreur de `ParseQuantity` ; les textes sont ceux d'apimachinery.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QuantityError {
    /// `ErrFormatWrong`.
    #[error(
        "quantities must match the regular expression '^([+-]?[0-9.]+)([eEinumkKMGTP]*[-+]?[0-9]*)$'"
    )]
    FormatWrong,
    /// `ErrSuffix`.
    #[error("unable to parse quantity's suffix")]
    Suffix,
}

/// Les morceaux d'une quantité (`parseQuantityString`).
struct Parts<'a> {
    positive: bool,
    num: &'a str,
    denom: &'a str,
    suffix: &'a str,
}

fn is_suffix_char(b: u8) -> bool {
    b"eEinumkKMGTP".contains(&b)
}

/// Port de `parseQuantityString`, octet pour octet.
fn split(s: &str) -> Result<Parts<'_>, QuantityError> {
    let b = s.as_bytes();
    let end = b.len();
    let mut pos = 0;
    let mut positive = true;
    match b.first() {
        Some(b'-') => {
            positive = false;
            pos += 1;
        }
        Some(b'+') => pos += 1,
        _ => {}
    }
    // Zéros de tête.
    while pos < end && b[pos] == b'0' {
        pos += 1;
    }
    let zero = Parts {
        positive,
        num: "0",
        denom: "",
        suffix: "",
    };
    if pos >= end {
        return Ok(zero);
    }
    // Numérateur.
    let start = pos;
    while pos < end && b[pos].is_ascii_digit() {
        pos += 1;
    }
    let mut num = &s[start..pos];
    if pos >= end {
        return Ok(Parts { num, ..zero });
    }
    if num.is_empty() {
        num = "0";
    }
    // Dénominateur.
    let mut denom = "";
    if b[pos] == b'.' {
        pos += 1;
        let start = pos;
        while pos < end && b[pos].is_ascii_digit() {
            pos += 1;
        }
        denom = &s[start..pos];
        if pos >= end {
            return Ok(Parts { num, denom, ..zero });
        }
    }
    // Suffixe : lettres d'unité, signe, chiffres de l'exposant.
    let suffix_start = pos;
    while pos < end && is_suffix_char(b[pos]) {
        pos += 1;
    }
    if pos < end && (b[pos] == b'-' || b[pos] == b'+') {
        pos += 1;
    }
    while pos < end && b[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos < end {
        return Err(QuantityError::FormatWrong);
    }
    Ok(Parts {
        positive,
        num,
        denom,
        suffix: &s[suffix_start..],
    })
}

/// `interpret` : base et exposant d'un suffixe.
fn interpret(suffix: &str) -> Result<(u32, i32), QuantityError> {
    let dec = |e| Ok((10, e));
    let bin = |e| Ok((2, e));
    match suffix {
        "n" => dec(-9),
        "u" => dec(-6),
        "m" => dec(-3),
        "" => dec(0),
        "k" => dec(3),
        "M" => dec(6),
        "G" => dec(9),
        "T" => dec(12),
        "P" => dec(15),
        "E" => dec(18),
        "Ki" => bin(10),
        "Mi" => bin(20),
        "Gi" => bin(30),
        "Ti" => bin(40),
        "Pi" => bin(50),
        "Ei" => bin(60),
        s if s.len() > 1 && (s.starts_with('e') || s.starts_with('E')) => {
            // strconv.ParseInt accepte un signe ; un exposant absurde déborde de toute façon.
            let e: i64 = s[1..].parse().map_err(|_| QuantityError::Suffix)?;
            let e = i32::try_from(e.clamp(-1000, 1000)).unwrap_or_default();
            dec(e)
        }
        _ => Err(QuantityError::Suffix),
    }
}

/// Le format d'une quantité, tiré de son suffixe (`Format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    /// `DecimalSI` : `k`, `M`, `m`… ou pas de suffixe.
    DecimalSi,
    /// `BinarySI` : `Ki`, `Mi`…
    BinarySi,
    /// `DecimalExponent` : `e3`, `E-2`…
    DecimalExponent,
}

fn format_of(suffix: &str) -> Format {
    match suffix {
        "Ki" | "Mi" | "Gi" | "Ti" | "Pi" | "Ei" => Format::BinarySi,
        "" | "n" | "u" | "m" | "k" | "M" | "G" | "T" | "P" | "E" => Format::DecimalSi,
        _ => Format::DecimalExponent,
    }
}

/// `ParseQuantity` garde la chaîne d'origine quand elle est déjà canonique : chemin rapide en
/// `int64` (précision et échelle suffisantes, pas de débordement), puis la règle de son format.
fn keeps_string(p: &Parts<'_>, exp: i32, format: Format) -> bool {
    let digits = i32::try_from(p.num.len() + p.denom.len()).unwrap_or(i32::MAX);
    let denom = i32::try_from(p.denom.len()).unwrap_or(i32::MAX);
    let (precision, scale) = match format {
        Format::BinarySi if exp >= 0 && p.denom.is_empty() => {
            let num = i32::try_from(p.num.len()).unwrap_or(i32::MAX);
            (15 - num - exp * 3 / 10 - 1, 0)
        }
        Format::BinarySi => (-1, 0),
        Format::DecimalSi | Format::DecimalExponent => (18 - digits, exp - denom),
    };
    if precision < 0 || scale < -9 {
        return false;
    }
    let shifted = format!("{}{}", p.num, p.denom);
    let Ok(value) = shifted.parse::<i64>() else {
        return false;
    };
    match format {
        Format::BinarySi => {
            let fits = u32::try_from(exp)
                .ok()
                .and_then(|e| 1i64.checked_shl(e))
                .and_then(|m| value.checked_mul(m))
                .is_some();
            fits && exp % 10 == 0 && value & 0x07 != 0
        }
        Format::DecimalSi | Format::DecimalExponent => {
            scale % 3 == 0 && !shifted.ends_with("000") && !shifted.starts_with('0')
        }
    }
}

/// `removeInt64Factors` : retire les facteurs `base` de `v` ; renvoie le reste et leur nombre.
fn remove_factors(mut v: i128, base: i128) -> (i128, i32) {
    let mut times = 0;
    while v.abs() >= base && v % base == 0 {
        v /= base;
        times += 1;
    }
    (v, times)
}

/// `Quantity.String()` d'une quantité lue dans un objet : la chaîne d'origine si `ParseQuantity`
/// la garde, sinon la forme canonique (`CanonicalizeBytes`).
///
/// Écart connu : au-delà de ~10²⁹ unités, les valeurs saturent au lieu de rester exactes.
///
/// # Errors
/// Chaîne vide ou mal formée, suffixe inconnu.
pub fn canonical(s: &str) -> Result<String, QuantityError> {
    let q = Quantity::parse(s)?;
    if s == "0" {
        return Ok(s.to_owned());
    }
    let p = split(s)?;
    let (_, exp) = interpret(p.suffix)?;
    let mut format = format_of(p.suffix);
    if keeps_string(&p, exp, format) {
        return Ok(s.to_owned());
    }
    let mut nanos = q.0;
    // Plafond du chemin lent, pour le format binaire seulement.
    let max = i128::from(i64::MAX) * NANO;
    if format == Format::BinarySi && nanos.abs() > max {
        nanos = max * nanos.signum();
    }
    if nanos == 0 {
        return Ok("0".to_owned());
    }
    if format == Format::BinarySi && (nanos.abs() < 1024 * NANO || nanos % NANO != 0) {
        format = Format::DecimalSi;
    }
    if format == Format::BinarySi {
        let (v, times) = remove_factors(nanos / NANO, 1024);
        let suffix = match times {
            1 => "Ki",
            2 => "Mi",
            3 => "Gi",
            4 => "Ti",
            5 => "Pi",
            6 => "Ei",
            _ => "",
        };
        return Ok(format!("{v}{suffix}"));
    }
    let (mut v, times) = remove_factors(nanos, 10);
    let mut e = times - 9;
    let r = e.rem_euclid(3);
    v *= pow10(r.unsigned_abs());
    e -= r;
    let suffix = match (format, e) {
        (Format::DecimalExponent, 0) => String::new(),
        (Format::DecimalExponent, e) => format!("e{e}"),
        (_, -9) => "n".to_owned(),
        (_, -6) => "u".to_owned(),
        (_, -3) => "m".to_owned(),
        (_, 3) => "k".to_owned(),
        (_, 6) => "M".to_owned(),
        (_, 9) => "G".to_owned(),
        (_, 12) => "T".to_owned(),
        (_, 15) => "P".to_owned(),
        (_, 18) => "E".to_owned(),
        _ => String::new(),
    };
    Ok(format!("{v}{suffix}"))
}

/// `ceil(n / d)` en valeur absolue, pour `n >= 0` et `d > 0`.
fn div_ceil(n: i128, d: i128) -> i128 {
    n / d + i128::from(n % d != 0)
}

fn pow10(e: u32) -> i128 {
    10i128.checked_pow(e).unwrap_or(i128::MAX)
}

impl Quantity {
    /// Zéro.
    pub const ZERO: Self = Self(0);

    /// `ParseQuantity`.
    ///
    /// # Errors
    /// Chaîne vide ou mal formée, suffixe inconnu.
    pub fn parse(s: &str) -> Result<Self, QuantityError> {
        if s.is_empty() {
            return Err(QuantityError::FormatWrong);
        }
        if s == "0" {
            return Ok(Self::ZERO);
        }
        let p = split(s)?;
        let (base, exp) = interpret(p.suffix)?;
        // digits × base^exp × 10^9 / 10^len(denom), arrondi vers le haut à la nano-unité.
        let digits: i128 = format!("{}{}", p.num, p.denom).parse().unwrap_or(i128::MAX);
        let mut n = digits;
        let mut scale10 = 9i64 - i64::try_from(p.denom.len()).unwrap_or(i64::MAX);
        if base == 2 {
            n = n.saturating_mul(2i128.checked_pow(exp.unsigned_abs()).unwrap_or(i128::MAX));
        } else {
            scale10 += i64::from(exp);
        }
        let n = if scale10 >= 0 {
            n.saturating_mul(pow10(u32::try_from(scale10).unwrap_or(u32::MAX)))
        } else {
            div_ceil(
                n,
                pow10(u32::try_from(scale10.unsigned_abs()).unwrap_or(u32::MAX)),
            )
        };
        Ok(Self(if p.positive { n } else { -n }))
    }

    /// Une quantité en nano-unités.
    #[must_use]
    pub fn from_nanos(n: i128) -> Self {
        Self(n)
    }

    /// La valeur en nano-unités.
    #[must_use]
    pub fn nanos(self) -> i128 {
        self.0
    }

    /// `ScaledValue` : la valeur à l'échelle `10^-scale`, arrondie vers le haut en valeur absolue.
    fn scaled(self, unit: i128) -> i64 {
        let v = div_ceil(self.0.abs(), unit);
        let v = if self.0 < 0 { -v } else { v };
        i64::try_from(v).unwrap_or(if v < 0 { i64::MIN } else { i64::MAX })
    }

    /// `MilliValue` : en milli-unités (millicœurs pour le CPU).
    #[must_use]
    pub fn milli_value(self) -> i64 {
        self.scaled(NANO / 1000)
    }

    /// `Value` : en unités (octets pour la mémoire).
    #[must_use]
    pub fn value(self) -> i64 {
        self.scaled(NANO)
    }
}

impl Add for Quantity {
    type Output = Self;

    fn add(self, o: Self) -> Self {
        Self(self.0.saturating_add(o.0))
    }
}

impl AddAssign for Quantity {
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}

impl std::iter::Sum for Quantity {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, Add::add)
    }
}

impl fmt::Display for Quantity {
    /// Affichage de diagnostic en nano-unités ; ce n'est pas la forme canonique de k8s.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}n", self.0)
    }
}
