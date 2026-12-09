//! Port de `internal/config` de k9s v0.60.0 (et `config/data`, `config/json`).
//!
//! Compatibilité stricte avec la config k9s existante (ADR-004) : mêmes chemins, mêmes fichiers,
//! mêmes schémas JSON, même fusion. Pas d'état global (ADR-012) : l'environnement est injecté
//! ([`paths::Env`]) et les emplacements sont une valeur ([`paths::Locations`]).

pub mod alias;
pub mod color;
pub mod config;
pub mod context;
pub mod duration;
pub mod gopath;
pub mod hotkey;
pub mod jumps;
pub mod k9s;
pub mod k9s_rs;
pub mod kube;
pub mod paths;
pub mod plugin;
pub mod schema;
pub mod styles;
mod tcell_colors;
pub mod views;
pub mod yaml;
