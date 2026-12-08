//! Comportements de la bibliothèque standard Go dont dépendent les sorties de k9s :
//! `path.Clean/Join/Split`, `time.ParseDuration`, `clientcmd.ParseTimeout`, `strconv.Quote` et le texte
//! des erreurs système. Portés à l'identique pour que les goldens (ADR-018) correspondent.

use std::io;
use std::path::{Path, PathBuf};

/// `path.Clean` : forme la plus courte équivalente, sans `.`, `..` résolubles ni `/` doublés.
pub(crate) fn clean(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let p = path.as_bytes();
    let n = p.len();
    let rooted = p[0] == b'/';
    let mut out: Vec<u8> = Vec::with_capacity(n);
    let (mut r, mut dotdot) = (0, 0);
    if rooted {
        out.push(b'/');
        r = 1;
        dotdot = 1;
    }
    while r < n {
        // Séparateur vide ou élément `.` : on saute.
        if p[r] == b'/' || (p[r] == b'.' && (r + 1 == n || p[r + 1] == b'/')) {
            r += 1;
        } else if p[r] == b'.' && p.get(r + 1) == Some(&b'.') && (r + 2 == n || p[r + 2] == b'/') {
            r += 2;
            if out.len() > dotdot {
                // Recule jusqu'au `/` qui précède le dernier élément (exclu), sans passer `dotdot`.
                let mut w = out.len() - 1;
                while w > dotdot && out[w] != b'/' {
                    w -= 1;
                }
                out.truncate(w);
            } else if !rooted {
                if !out.is_empty() {
                    out.push(b'/');
                }
                out.extend_from_slice(b"..");
                dotdot = out.len();
            }
        } else {
            if (rooted && out.len() != 1) || (!rooted && !out.is_empty()) {
                out.push(b'/');
            }
            while r < n && p[r] != b'/' {
                out.push(p[r]);
                r += 1;
            }
        }
    }
    if out.is_empty() {
        return ".".to_owned();
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `path.Join` : relie les éléments non vides par `/`, puis `Clean`. Tout vide : chaîne vide.
pub(crate) fn join(elems: &[&str]) -> String {
    let parts: Vec<&str> = elems.iter().copied().filter(|e| !e.is_empty()).collect();
    if parts.is_empty() {
        return String::new();
    }
    clean(&parts.join("/"))
}

/// `path.Split` : coupe juste après le dernier `/`.
pub(crate) fn split(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    }
}

/// `filepath.Abs` puis `Clean`, relatif au dossier courant donné.
pub(crate) fn abs(cwd: &Path, p: &Path) -> PathBuf {
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    PathBuf::from(clean(&joined.to_string_lossy()))
}

const NANOS_PER_UNIT: &[(&str, u64)] = &[
    ("ns", 1),
    ("us", 1_000),
    ("µs", 1_000),
    ("μs", 1_000),
    ("ms", 1_000_000),
    ("s", 1_000_000_000),
    ("m", 60 * 1_000_000_000),
    ("h", 3_600 * 1_000_000_000),
];

const LIMIT: u64 = 1 << 63;

/// `time.ParseDuration`, en nanosecondes. `None` quand Go renverrait une erreur.
pub(crate) fn parse_duration(input: &str) -> Option<i64> {
    let mut s = input.as_bytes();
    let mut neg = false;
    if let Some(&c) = s.first()
        && (c == b'-' || c == b'+')
    {
        neg = c == b'-';
        s = &s[1..];
    }
    if s == b"0" {
        return Some(0);
    }
    if s.is_empty() {
        return None;
    }
    let mut d: u64 = 0;
    while !s.is_empty() {
        if !(s[0] == b'.' || s[0].is_ascii_digit()) {
            return None;
        }
        let pl = s.len();
        let (v, rest) = leading_int(s)?;
        s = rest;
        let pre = pl != s.len();
        let (mut f, mut scale, mut post) = (0u64, 1f64, false);
        if s.first() == Some(&b'.') {
            s = &s[1..];
            let pl = s.len();
            let (ff, sc, rest) = leading_fraction(s);
            f = ff;
            scale = sc;
            s = rest;
            post = pl != s.len();
        }
        if !pre && !post {
            return None;
        }
        let i = s
            .iter()
            .position(|&c| c == b'.' || c.is_ascii_digit())
            .unwrap_or(s.len());
        if i == 0 {
            return None;
        }
        let unit_name = std::str::from_utf8(&s[..i]).ok()?;
        s = &s[i..];
        let unit = NANOS_PER_UNIT.iter().find(|(n, _)| *n == unit_name)?.1;
        if v > LIMIT / unit {
            return None;
        }
        let mut v = v * unit;
        if f > 0 {
            // Même arrondi que Go : conversion en flottant, puis troncature.
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            let add = (f as f64 * (unit as f64 / scale)) as u64;
            v = v.checked_add(add)?;
            if v > LIMIT {
                return None;
            }
        }
        d = d.checked_add(v)?;
        if d > LIMIT {
            return None;
        }
    }
    if neg {
        #[allow(clippy::cast_possible_wrap)]
        return Some((d as i64).wrapping_neg());
    }
    if d > LIMIT - 1 {
        return None;
    }
    i64::try_from(d).ok()
}

fn leading_int(s: &[u8]) -> Option<(u64, &[u8])> {
    let mut x: u64 = 0;
    let mut i = 0;
    while i < s.len() && s[i].is_ascii_digit() {
        if x > LIMIT / 10 {
            return None;
        }
        x = x * 10 + u64::from(s[i] - b'0');
        if x > LIMIT {
            return None;
        }
        i += 1;
    }
    Some((x, &s[i..]))
}

fn leading_fraction(s: &[u8]) -> (u64, f64, &[u8]) {
    let (mut x, mut scale, mut overflow) = (0u64, 1f64, false);
    let mut i = 0;
    while i < s.len() && s[i].is_ascii_digit() {
        if !overflow {
            if x > (LIMIT - 1) / 10 {
                overflow = true;
            } else {
                let y = x * 10 + u64::from(s[i] - b'0');
                if y > LIMIT {
                    overflow = true;
                } else {
                    x = y;
                    scale *= 10.0;
                }
            }
        }
        i += 1;
    }
    (x, scale, &s[i..])
}

/// Message de `clientcmd.ParseTimeout` quand la valeur est invalide.
pub(crate) const INVALID_TIMEOUT: &str = "Invalid timeout value. Timeout must be a single integer in seconds, or an \
                                          integer followed by a corresponding time unit (e.g. 1s | 2m | 3h)";

/// `clientcmd.ParseTimeout` : un entier positif est un nombre de secondes, sinon une durée Go.
pub(crate) fn parse_timeout(s: &str) -> Result<i64, String> {
    if let Ok(i) = s.parse::<i64>()
        && i >= 0
    {
        return Ok(i.wrapping_mul(1_000_000_000));
    }
    parse_duration(s).ok_or_else(|| INVALID_TIMEOUT.to_owned())
}

/// `strconv.Quote` pour les noms rencontrés (contextes, clusters, chemins).
pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Texte d'une erreur système comme Go l'écrit (`syscall.Errno.Error()`).
pub(crate) fn errno_text(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(2) => "no such file or directory".to_owned(),
        Some(13) => "permission denied".to_owned(),
        Some(20) => "not a directory".to_owned(),
        Some(21) => "is a directory".to_owned(),
        Some(40) => "too many levels of symbolic links".to_owned(),
        _ => e.kind().to_string(),
    }
}

/// `*os.PathError` : `<op> <chemin>: <errno>`.
pub(crate) fn path_error(op: &str, path: &Path, e: &io::Error) -> String {
    format!("{op} {}: {}", path.display(), errno_text(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_like_go() {
        let cases = [
            ("", "."),
            ("abc", "abc"),
            ("abc/def", "abc/def"),
            ("a/b/c", "a/b/c"),
            (".", "."),
            ("..", ".."),
            ("../..", "../.."),
            ("../../abc", "../../abc"),
            ("/abc", "/abc"),
            ("/", "/"),
            ("abc/", "abc"),
            ("abc/def/", "abc/def"),
            ("/abc/", "/abc"),
            ("abc//def//ghi", "abc/def/ghi"),
            ("//abc", "/abc"),
            ("///abc", "/abc"),
            ("abc/./def", "abc/def"),
            ("/./abc/def", "/abc/def"),
            ("abc/.", "abc"),
            ("abc/def/ghi/../jkl", "abc/def/jkl"),
            ("abc/def/../ghi/../jkl", "abc/jkl"),
            ("abc/def/..", "abc"),
            ("abc/def/../..", "."),
            ("/abc/def/../..", "/"),
            ("abc/def/../../..", ".."),
            ("/abc/def/../../..", "/"),
            ("abc/def/../../../ghi/jkl/../../../mno", "../../mno"),
            ("abc/./../def", "def"),
            ("abc//./../def", "def"),
            ("abc/../../././../def", "../../def"),
        ];
        for (i, o) in cases {
            assert_eq!(clean(i), o, "clean({i:?})");
        }
    }

    #[test]
    fn split_like_go() {
        assert_eq!(split("a/b"), ("a/", "b"));
        assert_eq!(split("a/b/"), ("a/b/", ""));
        assert_eq!(split("a/"), ("a/", ""));
        assert_eq!(split("a"), ("", "a"));
        assert_eq!(split("/"), ("/", ""));
        assert_eq!(split(""), ("", ""));
    }

    #[test]
    fn duration_like_go() {
        assert_eq!(
            parse_duration("1h15m30.918273645s"),
            Some(4_530_918_273_645)
        );
        assert_eq!(parse_duration("9223372036854775807ns"), Some(i64::MAX));
        assert_eq!(parse_duration("9223372036854775808ns"), None);
        assert_eq!(parse_duration("-9223372036854775808ns"), Some(i64::MIN));
        assert_eq!(
            parse_duration("0.3333333333333333333h"),
            Some(1_200_000_000_000)
        );
        assert_eq!(parse_duration("3"), None);
        assert_eq!(parse_duration("."), None);
        assert_eq!(parse_duration("-.s"), None);
        assert_eq!(parse_duration("+.s"), None);
        assert_eq!(parse_duration("1d"), None);
    }

    #[test]
    fn quote_like_go() {
        assert_eq!(quote("bozo"), "\"bozo\"");
        assert_eq!(quote("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }
}
