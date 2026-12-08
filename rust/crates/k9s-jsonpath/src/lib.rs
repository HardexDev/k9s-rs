//! Port de `k8s.io/client-go/util/jsonpath` (v0.37.3, celle de k9s v0.60), ADR-032.
//!
//! Le dialecte JSONPath de Kubernetes, pas celui de la RFC 9535 : templates `{range}…{end}`,
//! filtres `[?(@.a == "x")]`, unions, tranches, descente `..`, texte libre autour des actions.
//! Le parser, l'évaluateur et leurs messages d'erreur suivent le code Go ; [`relaxed_expression`]
//! porte le mode relaxed de kubectl qu'utilise `views.yaml`.
//!
//! Les données sont des `serde_json::Value`, lues comme le contenu d'un `Unstructured` : un nombre
//! entier qui tient dans un `i64` est un `int64`, tout autre nombre un `float64`. Les objets Go
//! typés (structs et tags `json`) n'existent pas ici.
//!
//! Écarts avec Go :
//! - une panique de Go (valeur absente lue comme un tableau) est une [`Error`] marquée
//!   [`Error::is_panic`] ;
//! - une map est parcourue (`*`, `..`) dans l'ordre de la `serde_json::Map`, aléatoire en Go ;
//! - `find_results` ne modifie pas le template, que Go tronque après un `range` ;
//! - un `\xNN` ou un octal au-dessus de 0x7F dans un texte entre guillemets donne U+FFFD, pas un
//!   octet seul.

mod error;
mod gofmt;
mod jsonpath;
mod node;
mod parser;
mod relaxed;
mod unicode;

pub use error::Error;
pub use jsonpath::{Item, JsonPath};
pub use node::{Node, ParamsEntry};
pub use parser::parse;
pub use relaxed::relaxed_expression;
