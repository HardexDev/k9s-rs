//! Constantes et petites aides de `render/types.go`, `render/helpers.go`, `client/metrics.go` et
//! `model1/helpers.go`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::core::DynamicObject;
use serde::Deserialize;

use crate::header::{AGE_COL, Attrs, Header, HeaderColumn};
use crate::row::Row;
use crate::{Error, Result};

/// `MissingValue` : valeur non posée.
pub const MISSING_VALUE: &str = "<none>";
/// `NAValue` (render) : valeur sans objet.
pub const NA_VALUE: &str = "n/a";
/// `UnknownValue` : valeur inconnue.
pub const UNKNOWN_VALUE: &str = "<unknown>";
/// `ZeroValue`.
pub const ZERO_VALUE: &str = "0";
/// `Blank` : pas de valeur.
pub const BLANK: &str = "";
/// `UnsetValue` : valeur absente.
pub const UNSET_VALUE: &str = "<unset>";

/// `MegaByte` de `client/metrics.go`.
const MEGA_BYTE: i64 = 1024 * 1024;

/// `IsValid` : la colonne `VALID` est absente, vide ou vaut `true` (casse ignorée).
#[must_use]
pub fn is_valid(_ns: &str, h: &Header, r: &Row) -> bool {
    if r.fields.is_empty() {
        return true;
    }
    let Some(v) = h.index_of("VALID", true).and_then(|i| r.fields.get(i)) else {
        return true;
    };
    let v = v.trim();
    v.is_empty() || v.to_lowercase() == "true"
}

/// `mapToStr` : `k=v` triés par clé, séparés par des virgules.
#[must_use]
pub fn map_to_str(m: Option<&BTreeMap<String, String>>) -> String {
    let Some(m) = m else {
        return String::new();
    };
    m.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// `ToPercentage` : `floor(v / dv * 100)`, 0 si `dv` est nul.
fn to_percentage(v: i64, dv: i64) -> i64 {
    if dv == 0 {
        return 0;
    }
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "calcul en flottant comme le Go (float64 puis int)"
    )]
    let p = ((v as f64 / dv as f64) * 100.0).floor() as i64;
    p
}

/// `ToPercentageStr` : comme [`to_percentage`], mais `n/a` si `dv` est nul.
#[must_use]
pub fn to_percentage_str(v: i64, dv: i64) -> String {
    if dv == 0 {
        return NA_VALUE.to_owned();
    }
    to_percentage(v, dv).to_string()
}

/// `toMc` : millicores, `0` pour zéro.
pub(crate) fn to_mc(v: i64) -> String {
    v.to_string()
}

/// `toMi` : octets en Mio (division entière), `0` pour zéro.
pub(crate) fn to_mi(v: i64) -> String {
    (v / MEGA_BYTE).to_string()
}

/// `na` : `n/a` pour une chaîne vide.
pub(crate) fn na(s: &str) -> String {
    if s.is_empty() { NA_VALUE } else { s }.to_owned()
}

/// `missing` / `asNominated` : `<none>` pour une chaîne vide.
pub(crate) fn missing(s: &str) -> String {
    if s.is_empty() { MISSING_VALUE } else { s }.to_owned()
}

/// `FromUnstructured` d'une clé de premier niveau de l'objet (`spec`, `status`, `data`…) ; une clé
/// absente ou nulle vaut le défaut du type.
///
/// # Errors
/// La valeur ne se décode pas dans `T` ; `what` dit quoi.
pub(crate) fn decode<T: for<'de> Deserialize<'de> + Default>(
    obj: &DynamicObject,
    key: &str,
    what: &'static str,
) -> Result<T> {
    match obj.data.get(key) {
        None | Some(serde_json::Value::Null) => Ok(T::default()),
        Some(v) => T::deserialize(v).map_err(|e| Error::Decode {
            what,
            msg: e.to_string(),
        }),
    }
}

/// `GetCreationTimestamp` : la date de création, `None` si elle n'est pas posée.
pub(crate) fn created(md: &ObjectMeta) -> Option<Timestamp> {
    md.creation_timestamp.as_ref().map(|t| t.0)
}

/// Un en-tête à partir de noms ; `LABELS`, `VALID`, `SELECTOR` et `VOLUMEMODE` sont « wide »,
/// `AGE` est une colonne de temps, `CAPACITY` une colonne de capacité, comme dans les en-têtes Go
/// du cœur.
pub(crate) fn core_header(names: &[&str]) -> Header {
    Header(
        names
            .iter()
            .map(|&n| {
                let attrs = match n {
                    "LABELS" | "VALID" | "SELECTOR" | "VOLUMEMODE" => Attrs {
                        wide: true,
                        ..Attrs::default()
                    },
                    AGE_COL => Attrs {
                        time: true,
                        ..Attrs::default()
                    },
                    "CAPACITY" => Attrs {
                        capacity: true,
                        ..Attrs::default()
                    },
                    _ => Attrs::default(),
                };
                HeaderColumn::with(n, attrs)
            })
            .collect(),
    )
}
