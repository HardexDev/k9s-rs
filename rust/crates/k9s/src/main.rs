//! `k9s-rs` : nom choisi pour ne pas masquer le vrai `k9s` dans le `PATH`.

use std::process::ExitCode;

use clap::Parser;
use k9s::boot;
use k9s::cli::Cli;

fn main() -> ExitCode {
    let cli = Cli::parse();
    match boot::run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Boom!! {e}.");
            ExitCode::FAILURE
        }
    }
}
