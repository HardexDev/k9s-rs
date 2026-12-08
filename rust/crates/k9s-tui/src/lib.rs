//! Socle de la TUI : cadre de l'application, menu, fil d'Ariane, flash, barre `:`/`/`, pile de
//! vues, clavier et passage du terminal à un processus enfant.
//!
//! Port de `internal/ui` (app, logo, menu, crumbs, flash, prompt, indicator, key, action,
//! pages), de `internal/model` (cmd buffer, flash, stack, history, hints) et du cadre de
//! `internal/view/app.go` de k9s v0.60.0.
//!
//! Architecture Elm (ADR-009) : un seul thread possède l'[`AppState`] ; touches, ticks et
//! résultats des tâches arrivent en [`Msg`] ; [`update`] renvoie des [`Cmd`] ; [`view`] dessine
//! sans rien modifier. Clavier pausable et passage de main : ADR-015 ([`terminal`]). Seule
//! cette crate traduit les styles sémantiques en couleurs, via le skin (ADR-011, [`theme`]).

pub mod action;
pub mod app;
pub mod buffer;
pub mod cluster;
pub mod flash;
pub mod frame;
pub mod history;
pub mod key;
pub mod runtime;
pub mod stack;
pub mod terminal;
pub mod theme;
pub mod view;
pub mod views;
pub mod widgets;

pub use action::{ActionOpts, KeyAction, KeyActions, MenuHint};
pub use app::{ALIASES_NAME, AppState, Cmd, Completion, HELP_NAME, Msg, UiFlags, update};
pub use buffer::{BufferKind, CmdBuff};
pub use cluster::ClusterMeta;
pub use flash::{FlashLevel, FlashState};
pub use frame::view;
pub use history::History;
pub use key::Key;
pub use runtime::Runtime;
pub use stack::Stack;
pub use terminal::{ChildCommand, Input, hand_over};
pub use theme::{RowStyle, Theme};
pub use view::{Dialog, Effect, KeyOutcome, View};
