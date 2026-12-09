//! k9s-rs : la ligne de commande, le démarrage et le contrôleur des vues. Le binaire `k9s-rs`
//! n'est qu'un appel à [`boot::run`] ; le reste est ici pour être testé.

pub mod app;
pub mod boot;
pub mod cli;
pub mod clipboard;
pub mod command;
pub mod details;
pub mod exec;
pub mod logs;
pub mod meta;
pub mod session;
pub mod source;
pub mod viewer;
