//! Couche YAML compatible `gopkg.in/yaml.v3` (ADR-004, ADR-017).
//!
//! k9s lit ses fichiers avec `yaml.Unmarshal` dans des structures Go : décodage dans une valeur
//! existante, erreurs de type non fatales (décodage partiel), `null` qui laisse un scalaire
//! intact, texte brut d'un scalaire copié dans un champ `string`. serde ne sait pas reproduire
//! ces règles. On lit donc les événements du parseur `granit-parser` (réexporté par
//! `serde-saphyr`) pour construire un arbre [`Node`], puis on décode cet arbre avec les règles de
//! yaml.v3 ([`GoDecode`]). L'écriture passe par un émetteur qui reproduit la sortie de yaml.v3
//! avec une indentation de 2 ([`GoEncode`], [`emit`]).
//!
//! La vue YAML de k9s passe, elle, par `sigs.k8s.io/yaml`, donc par `gopkg.in/yaml.v2` : le
//! module `v2` reproduit cet émetteur-là (tri des clés, repli à 80 colonnes, résolution YAML 1.1)
//! à partir d'une valeur JSON ([`json_to_yaml`]).

mod decode;
mod emit;
mod encode;
mod node;
mod resolve;
mod v2;

pub use decode::{Decoder, GoDecode};
pub use emit::emit;
pub use encode::{GoEncode, Out, key_less};
pub use node::{Node, Scalar, parse_document};
pub use resolve::{Resolved, format_float, resolve};
pub use v2::{CONTROL_CHARS_ERR, json_to_yaml};

use thiserror::Error;

/// Erreur de lecture YAML.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum YamlError {
    /// Erreur de syntaxe : rien n'a été décodé.
    #[error("yaml: {0}")]
    Syntax(String),
    /// Erreurs de type : la cible est décodée partiellement, comme `*yaml.TypeError`.
    #[error("yaml: unmarshal errors:\n  {}", .0.join("\n  "))]
    Type(Vec<String>),
}

/// Équivalent de `yaml.Unmarshal(bb, out)` : décode le premier document dans `out`, qui garde
/// ses valeurs pour les clés absentes.
///
/// # Errors
/// [`YamlError::Syntax`] si le texte n'est pas du YAML valide ; [`YamlError::Type`] si des
/// valeurs n'ont pas le bon type (la cible est alors décodée partiellement, comme en Go).
pub fn unmarshal<T: GoDecode + ?Sized>(bb: &[u8], out: &mut T) -> Result<(), YamlError> {
    let Some(node) = parse_bytes(bb)? else {
        return Ok(());
    };
    let mut d = Decoder::default();
    out.go_decode(&node, &mut d);
    d.finish()
}

/// Lit le premier document d'un flux d'octets.
///
/// # Errors
/// [`YamlError::Syntax`] si le texte n'est pas de l'UTF-8 ou pas du YAML valide.
pub fn parse_bytes(bb: &[u8]) -> Result<Option<Node>, YamlError> {
    let src = std::str::from_utf8(bb).map_err(|e| YamlError::Syntax(e.to_string()))?;
    parse_document(src)
}

/// Équivalent de `yaml.Unmarshal(bb, &m)` avec `m any`, puis `json.Marshal(m)` :
/// la valeur JSON que gojsonschema valide.
///
/// # Errors
/// Une erreur YAML, ou une valeur que `encoding/json` refuse (clé non chaîne, NaN, infini).
pub fn to_json(bb: &[u8]) -> Result<serde_json::Value, YamlError> {
    let Some(node) = parse_bytes(bb)? else {
        return Ok(serde_json::Value::Null);
    };
    let mut d = Decoder::default();
    let v = d.any(&node);
    d.finish()?;
    v.map_err(YamlError::Syntax)
}

/// Équivalent de `yaml.Marshal` suivi de `yaml.Unmarshal` dans un `any` puis `json.Marshal` :
/// la forme canonique des goldens (ADR-018).
///
/// # Errors
/// Une erreur si le YAML émis ne se relit pas (bug de l'émetteur).
pub fn canonical<T: GoEncode + ?Sized>(v: &T) -> Result<serde_json::Value, YamlError> {
    to_json(emit(&v.go_encode()).as_bytes())
}

/// Équivalent de `yaml.Marshal` avec `SetIndent(2)` (helpers `WriteYAML` / `SaveYAML`).
#[must_use]
pub fn marshal<T: GoEncode + ?Sized>(v: &T) -> String {
    emit(&v.go_encode())
}
