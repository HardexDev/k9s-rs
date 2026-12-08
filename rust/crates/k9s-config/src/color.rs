//! Couleurs de skin (`internal/config/color.go`) : noms tcell, `#rrggbb`, et inversion de la
//! luminosité en OKLCH (port des fonctions utilisées de `go-colorful`).

// Les constantes de go-colorful sont recopiées telles quelles.
#![allow(clippy::excessive_precision)]

use crate::tcell_colors::TCELL_COLORS;
use crate::yaml::{Decoder, GoDecode, GoEncode, Node, Out};

/// Couleur par défaut du terminal.
pub const DEFAULT_COLOR: &str = "default";
/// Fond transparent.
pub const TRANSPARENT_COLOR: &str = "-";

/// Couleur telle qu'écrite dans un skin (nom tcell, `#rrggbb`, `default`, `-`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Color(pub String);

/// Suite de couleurs (`Colors`).
pub type Colors = Vec<Color>;

impl Color {
    /// `NewColor`.
    #[must_use]
    pub fn new(s: &str) -> Self {
        Self(s.to_owned())
    }

    /// Texte de la couleur.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn is_hex(&self) -> bool {
        self.0.len() == 7 && self.0.starts_with('#')
    }

    /// `Color()` puis `TrueColor().Hex()` : la valeur RGB, `None` pour la couleur par défaut.
    #[must_use]
    pub fn rgb(&self) -> Option<u32> {
        if self.0 == DEFAULT_COLOR {
            return None;
        }
        lookup(&self.0)
    }

    /// `String()` : `#rrggbb`, ou `-` pour la couleur par défaut.
    #[must_use]
    pub fn to_go_string(&self) -> String {
        if self.is_hex() {
            return self.0.clone();
        }
        if self.0 == DEFAULT_COLOR {
            return "-".into();
        }
        self.rgb()
            .map_or_else(|| "-".into(), |v| format!("#{v:06x}"))
    }

    /// `InvertColor` : inverse la luminosité OKLCH en gardant la teinte et une partie de la
    /// saturation. `default`, `-`, vide et les couleurs inconnues ne changent pas.
    #[must_use]
    pub fn invert(&self) -> Self {
        if self.0 == DEFAULT_COLOR || self.0 == TRANSPARENT_COLOR || self.0.is_empty() {
            return self.clone();
        }
        let Some(hex) = self.rgb() else {
            return self.clone();
        };
        let col = Rgb::from_hex(hex);
        let (l, c, h) = col.oklch();
        if c < 0.01 {
            return Self(Rgb::from_oklch(1.0 - l, 0.0, h).clamped().hex());
        }
        let target_l = 1.0 - l;
        let min_c = c * CHROMA_PRESERVE_FACTOR;
        let actual_l = closest_l_for_chroma(target_l, min_c, h);
        let max_c = max_chroma_for_lh(actual_l, h);
        let actual_c = if max_c < c { max_c } else { c };
        Self(Rgb::from_oklch(actual_l, actual_c, h).clamped().hex())
    }
}

/// `tcell.GetColor(name).TrueColor().Hex()`.
fn lookup(name: &str) -> Option<u32> {
    if let Ok(i) = TCELL_COLORS.binary_search_by(|(n, _)| (*n).cmp(name)) {
        return Some(TCELL_COLORS[i].1);
    }
    if name.len() == 7 && name.starts_with('#') {
        // strconv.ParseInt(name[1:], 16, 32) : signe optionnel, chiffres hexadécimaux.
        let v = i32::from_str_radix(&name[1..], 16).ok()?;
        return Some(v.cast_unsigned() & 0x00ff_ffff);
    }
    None
}

/// Inverse une suite de couleurs (`Colors.Invert`).
#[must_use]
pub fn invert_all(cc: &[Color]) -> Colors {
    cc.iter().map(Color::invert).collect()
}

impl GoDecode for Color {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        self.0.go_decode(n, d)
    }
}

impl GoEncode for Color {
    fn go_encode(&self) -> Out {
        self.0.go_encode()
    }
    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }
}

const CHROMA_PRESERVE_FACTOR: f64 = 0.5;

/// Couleur sRGB de go-colorful (composantes dans [0, 1] si valide).
#[derive(Debug, Clone, Copy)]
struct Rgb {
    r: f64,
    g: f64,
    b: f64,
}

/// `math.Pow(x, 3)` de Go : `x * (x * x)` (mantisse et exposant séparés, sans arrondi en plus).
fn cube(x: f64) -> f64 {
    x * (x * x)
}

fn linearize(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn delinearize(v: f64) -> f64 {
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

impl Rgb {
    fn from_hex(v: u32) -> Self {
        let f = |x: u32| f64::from(x & 0xff) * (1.0 / 255.0);
        Self {
            r: f(v >> 16),
            g: f(v >> 8),
            b: f(v),
        }
    }

    fn is_valid(self) -> bool {
        (0.0..=1.0).contains(&self.r)
            && (0.0..=1.0).contains(&self.g)
            && (0.0..=1.0).contains(&self.b)
    }

    fn clamped(self) -> Self {
        let c = |v: f64| 0.0_f64.max(v.min(1.0));
        Self {
            r: c(self.r),
            g: c(self.g),
            b: c(self.b),
        }
    }

    fn hex(self) -> String {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let q = |v: f64| (v * 255.0 + 0.5) as u8;
        format!("#{:02x}{:02x}{:02x}", q(self.r), q(self.g), q(self.b))
    }

    fn oklch(self) -> (f64, f64, f64) {
        let (r, g, b) = (linearize(self.r), linearize(self.g), linearize(self.b));
        let x = 0.412_390_799_265_959_48 * r
            + 0.357_584_339_383_877_96 * g
            + 0.180_480_788_401_834_29 * b;
        let y = 0.212_639_005_871_510_36 * r
            + 0.715_168_678_767_755_93 * g
            + 0.072_192_315_360_733_715 * b;
        let z = 0.019_330_818_715_591_851 * r
            + 0.119_194_779_794_625_99 * g
            + 0.950_532_152_249_660_58 * b;
        let l_ = (0.818_933_010_1 * x + 0.361_866_742_4 * y - 0.128_859_713_7 * z).cbrt();
        let m_ = (0.032_984_543_6 * x + 0.929_311_871_5 * y + 0.036_145_638_7 * z).cbrt();
        let s_ = (0.048_200_301_8 * x + 0.264_366_269_1 * y + 0.633_851_707 * z).cbrt();
        let l = 0.210_454_255_3 * l_ + 0.793_617_785 * m_ - 0.004_072_046_8 * s_;
        let a = 1.977_998_495_1 * l_ - 2.428_592_205 * m_ + 0.450_593_709_9 * s_;
        let bb = 0.025_904_037_1 * l_ + 0.782_771_766_2 * m_ - 0.808_675_766 * s_;
        let c = (a * a + bb * bb).sqrt();
        let mut h = bb.atan2(a);
        if h < 0.0 {
            h += 2.0 * std::f64::consts::PI;
        }
        (l, c, h * 180.0 / std::f64::consts::PI)
    }

    fn from_oklch(l: f64, c: f64, h: f64) -> Self {
        let h = h * (std::f64::consts::PI / 180.0);
        let (a, b) = (c * h.cos(), c * h.sin());
        let l_ = 0.999_999_998_450_519_6 * l
            + 0.396_337_792_173_767_74 * a
            + 0.215_803_758_060_758_8 * b;
        let m_ = 1.000_000_008_881_760_7 * l
            - 0.105_561_342_323_656_33 * a
            - 0.063_854_174_771_705_9 * b;
        let s_ = 1.000_000_054_672_410_8 * l
            - 0.089_484_182_094_965_74 * a
            - 1.291_485_537_864_091_7 * b;
        let (ll, m, s) = (cube(l_), cube(m_), cube(s_));
        let x = 1.226_879_873_374_155_7 * ll - 0.557_814_996_555_481_3 * m
            + 0.281_391_050_177_215_94 * s;
        let y = -0.040_575_762_624_313_72 * ll + 1.112_286_829_397_059_4 * m
            - 0.071_711_066_661_516_96 * s;
        let z = -0.076_372_949_746_721_42 * ll - 0.421_493_323_962_791_6 * m
            + 1.586_924_024_427_242_2 * s;
        let r = 3.240_969_941_904_521_4 * x
            - 1.537_383_177_570_093_5 * y
            - 0.498_610_760_293_003_28 * z;
        let g = -0.969_243_636_280_879_83 * x
            + 1.875_967_501_507_720_7 * y
            + 0.041_555_057_407_175_613 * z;
        let b = 0.055_630_079_696_993_609 * x - 0.203_976_958_888_976_57 * y
            + 1.056_971_514_242_878_6 * z;
        Self {
            r: delinearize(r),
            g: delinearize(g),
            b: delinearize(b),
        }
    }
}

/// `maxChromaForLH` : recherche dichotomique de la saturation maximale dans le gamut sRGB.
fn max_chroma_for_lh(l: f64, h: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, 0.4);
    while hi - lo > 0.001 {
        let mid = f64::midpoint(lo, hi);
        if Rgb::from_oklch(l, mid, h).is_valid() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// `closestLForChroma`.
fn closest_l_for_chroma(target_l: f64, c: f64, h: f64) -> f64 {
    if max_chroma_for_lh(target_l, h) >= c {
        return target_l;
    }
    if target_l < 0.5 {
        let mut ll = target_l;
        while ll <= 0.5 {
            if max_chroma_for_lh(ll, h) >= c {
                return ll;
            }
            ll += 0.01;
        }
        let mut ll = 0.51;
        while ll <= 0.95 {
            if max_chroma_for_lh(ll, h) >= c {
                return ll;
            }
            ll += 0.01;
        }
    } else {
        let mut ll = target_l;
        while ll >= 0.5 {
            if max_chroma_for_lh(ll, h) >= c {
                return ll;
            }
            ll -= 0.01;
        }
        let mut ll = 0.49;
        while ll >= 0.05 {
            if max_chroma_for_lh(ll, h) >= c {
                return ll;
            }
            ll -= 0.01;
        }
    }
    target_l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings() {
        assert_eq!(Color::new("").to_go_string(), "-");
        assert_eq!(Color::new("default").to_go_string(), "-");
        assert_eq!(Color::new("blue").to_go_string(), "#0000ff");
        assert_eq!(Color::new("lightgray").to_go_string(), "#d3d3d3");
        assert_eq!(Color::new("#00ff00").to_go_string(), "#00ff00");
    }

    #[test]
    fn invert() {
        assert_eq!(Color::new("#000000").invert().0, "#ffffff");
        assert_eq!(Color::new("#ffffff").invert().0, "#000000");
        assert_eq!(Color::new("default").invert().0, "default");
    }
}
