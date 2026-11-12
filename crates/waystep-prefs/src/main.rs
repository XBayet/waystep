// SPDX-License-Identifier: GPL-3.0-or-later
//! Préférences de Waystep — l'équivalent de WPrefs.app : sans argument, la
//! fenêtre ; avec, la ligne de commande (`waystep-prefs --help`).

mod cli;
mod gui;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        let code = gui::run();
        return std::process::ExitCode::from(code.value() as u8);
    }
    match cli::run(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
