//! Fonctions de chemins de `path/filepath` (Unix), sur des chaînes : les chemins de k9s sont
//! comparés tels que Go les calcule (`Join` nettoie, `Dir` de `"a"` vaut `"."`…).

/// `filepath.Clean`.
#[must_use]
pub fn clean(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let rooted = p.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if !rooted {
                    out.push("..");
                }
            }
            s => out.push(s),
        }
    }
    let body = out.join("/");
    match (rooted, body.is_empty()) {
        (true, _) => format!("/{body}"),
        (false, true) => ".".into(),
        (false, false) => body,
    }
}

/// `filepath.Join` : éléments non vides joints par `/`, puis nettoyés.
#[must_use]
pub fn join(parts: &[&str]) -> String {
    let kept: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if kept.is_empty() {
        return String::new();
    }
    clean(&kept.join("/"))
}

/// `filepath.Dir`.
#[must_use]
pub fn dir(p: &str) -> String {
    let i = p.rfind('/').map_or(0, |i| i + 1);
    clean(&p[..i])
}

/// `filepath.Base`.
#[must_use]
pub fn base(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return "/".into();
    }
    t.rsplit('/').next().unwrap_or(t).to_owned()
}

/// `filepath.Ext`.
#[must_use]
pub fn ext(p: &str) -> String {
    for (i, c) in p.char_indices().rev() {
        if c == '/' {
            break;
        }
        if c == '.' {
            return p[i..].to_owned();
        }
    }
    String::new()
}

/// `filepath.IsAbs`.
#[must_use]
pub fn is_abs(p: &str) -> bool {
    p.starts_with('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_go() {
        assert_eq!(clean("a//b/../c/."), "a/c");
        assert_eq!(clean("/../a"), "/a");
        assert_eq!(clean("../../a"), "../../a");
        assert_eq!(join(&["/tmp/", "", "k9s"]), "/tmp/k9s");
        assert_eq!(join(&["", ""]), "");
        assert_eq!(dir("/a/b/c.yaml"), "/a/b");
        assert_eq!(dir("c.yaml"), ".");
        assert_eq!(base("/a/b.yaml"), "b.yaml");
        assert_eq!(ext("/a.b/c"), "");
        assert_eq!(ext("x.multi.yaml"), ".yaml");
    }
}
