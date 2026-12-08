//! Âges humanisés : `duration.HumanDuration` d'apimachinery, `render.ToAge` et `toAgeHuman`.
//!
//! Le Go lit `time.Now` ; ici « maintenant » est toujours passé par l'appelant (ADR-012), ce qui
//! rend le rendu déterministe.

use jiff::{SignedDuration, Timestamp};

use crate::helpers::{NA_VALUE, UNKNOWN_VALUE};

/// `HumanDuration` : `45s`, `2m30s`, `3h25m`, `2d2h`, `7y361d`…
///
/// Jusqu'à 2 s dans le futur (exclues) on affiche `0s` ; au-delà, `<invalid>`.
#[must_use]
pub fn human_duration(d: SignedDuration) -> String {
    // int(d.Seconds()) en Go : troncature vers zéro.
    let seconds = d.as_secs();
    if seconds < -1 {
        return "<invalid>".to_owned();
    }
    if seconds < 0 {
        return "0s".to_owned();
    }
    if seconds < 60 * 2 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 10 {
        let s = seconds % 60;
        if s == 0 {
            return format!("{minutes}m");
        }
        return format!("{minutes}m{s}s");
    }
    if minutes < 60 * 3 {
        return format!("{minutes}m");
    }
    let hours = seconds / 3600;
    if hours < 8 {
        let m = minutes % 60;
        if m == 0 {
            return format!("{hours}h");
        }
        return format!("{hours}h{m}m");
    }
    if hours < 48 {
        return format!("{hours}h");
    }
    if hours < 24 * 8 {
        let h = hours % 24;
        if h == 0 {
            return format!("{}d", hours / 24);
        }
        return format!("{}d{h}h", hours / 24);
    }
    if hours < 24 * 365 * 2 {
        return format!("{}d", hours / 24);
    }
    if hours < 24 * 365 * 8 {
        let dy = (hours / 24) % 365;
        if dy == 0 {
            return format!("{}y", hours / 24 / 365);
        }
        return format!("{}y{dy}d", hours / 24 / 365);
    }
    format!("{}y", hours / 24 / 365)
}

/// `ToAge` : l'âge de `t` à l'instant `now`, `<unknown>` sans date.
#[must_use]
pub fn to_age(t: Option<Timestamp>, now: Timestamp) -> String {
    match t {
        None => UNKNOWN_VALUE.to_owned(),
        Some(t) => human_duration(now.duration_since(t)),
    }
}

/// `toAgeHuman` (`AgeDecorator`) : l'âge d'une date RFC3339 ; `<unknown>` si vide, `n/a` si
/// illisible.
///
/// Écart possible : jiff accepte quelques variantes ISO 8601 (séparateur espace…) que le
/// `time.Parse(time.RFC3339, …)` du Go refuse.
#[must_use]
pub fn to_age_human(s: &str, now: Timestamp) -> String {
    if s.is_empty() {
        return UNKNOWN_VALUE.to_owned();
    }
    match s.parse::<Timestamp>() {
        Ok(t) => human_duration(now.duration_since(t)),
        Err(_) => NA_VALUE.to_owned(),
    }
}
