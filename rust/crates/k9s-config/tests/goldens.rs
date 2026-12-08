//! Goldens de `internal/config` (ADR-010, ADR-018) : sorties de l'oracle Go comparées au port.
//!
//! Régénérer depuis la racine du dépôt : `go run ./rust/oracle -out rust/goldens config-…`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "goldens/common.rs"]
mod common;

#[path = "goldens/colors.rs"]
mod colors;

#[path = "goldens/schemas.rs"]
mod schemas;

#[path = "goldens/paths.rs"]
mod paths;

#[path = "goldens/context.rs"]
mod context;

#[path = "goldens/load.rs"]
mod load;

#[path = "goldens/state.rs"]
mod state;

#[path = "goldens/skins.rs"]
mod skins;

#[path = "goldens/plugins.rs"]
mod plugins;

#[path = "goldens/aliases.rs"]
mod aliases;

#[path = "goldens/files.rs"]
mod files;
