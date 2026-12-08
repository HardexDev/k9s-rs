//! La barre de commande `:` de k9s : interpréteur, complétion, sélecteurs de labels et
//! substitution des variables de plugins.
//!
//! Port de `internal/view/cmd`, de `internal/view/env.go` et du parseur de sélecteurs
//! d'apimachinery (`labels.Parse`). Comportement vérifié contre les goldens `cmd`, `env` et
//! `labels` (ADR-018).

mod args;
mod env;
mod interpreter;
pub mod labels;
mod suggest;
mod text;

pub use env::Env;
pub use interpreter::Interpreter;
pub use suggest::{should_add_suggest, suggest_sub_command, to_labels};
