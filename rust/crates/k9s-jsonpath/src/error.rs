//! L'erreur du moteur : le texte de l'erreur Go, mot pour mot.

use std::fmt;

/// Une erreur de parse ou d'évaluation. Son texte est celui de client-go.
///
/// Là où Go panique (`reflect: call of reflect.Value.Type on zero Value`, une valeur absente lue
/// comme un tableau), le port renvoie une erreur au texte de la panique, marquée par
/// [`Error::is_panic`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
    panic: bool,
}

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            panic: false,
        }
    }

    pub(crate) fn panic(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            panic: true,
        }
    }

    /// Vrai quand Go aurait paniqué au lieu de renvoyer cette erreur.
    pub fn is_panic(&self) -> bool {
        self.panic
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
