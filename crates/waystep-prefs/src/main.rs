// SPDX-License-Identifier: GPL-3.0-or-later
//! Waystep preferences — the equivalent of WPrefs.app: without arguments,
//! the window; with arguments, the command line (`waystep-prefs --help`).
//!
//! This file is the entry point of the executable. It only dispatches: the
//! graphical interface is in `gui.rs`, the command line in `cli.rs`, and
//! both rely on the library of the same crate (`lib.rs`: locales, outputs,
//! printers, session, XKB).
//!
//! Rust notions met here: `mod` (declaring modules private to the binary),
//! `Result` and `match` (explicit handling of success and failure),
//! `Vec<String>` (growable array of owned strings).

/// Interface language, chosen like the compositor does: the `language`
/// of the configuration, otherwise the configured locale, otherwise the
/// environment; English by default.
fn set_language() {
    use waystep_config::{ConfigEditor, Language};
    use waystep_i18n::Lang;
    let config = waystep_prefs::session::config_path()
        .and_then(|p| ConfigEditor::open(&p).ok())
        .and_then(|e| e.config().ok())
        .unwrap_or_default();
    let lang = match config.language {
        Language::Fr => Lang::Fr,
        Language::En => Lang::En,
        Language::De => Lang::De,
        Language::It => Lang::It,
        Language::Es => Lang::Es,
        Language::Pt => Lang::Pt,
        Language::Auto => config
            .locale
            .lang
            .as_deref()
            .and_then(waystep_i18n::from_locale)
            .or_else(waystep_i18n::from_env)
            .unwrap_or(Lang::En),
    };
    waystep_i18n::set(lang);
}

// Modules specific to the executable: they are not part of the public
// library (no `pub`), since only `main` and themselves need them.
mod cli;
mod gui;
mod launcher;

/// Entry point: chooses between the GTK window and the command line.
///
/// `main` returns an `ExitCode`, the process exit status seen by the shell
/// (0 = success). GTK's code (`glib::ExitCode`) is converted to a byte, the
/// only format the system accepts.
fn main() -> std::process::ExitCode {
    set_language();
    // The arguments, without the first one (the program name). `collect()`
    // gathers the iterator into the annotated type, here a `Vec<String>`.
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--launcher N`: the settings panel of a dock icon (`launcher.rs`).
    if let [flag, n] = args.as_slice() {
        if flag == "--launcher" {
            let Ok(index) = n.parse::<usize>() else {
                eprintln!("--launcher: launcher number expected");
                return std::process::ExitCode::FAILURE;
            };
            let code = launcher::run(index);
            return std::process::ExitCode::from(code.value() as u8);
        }
    }
    // No arguments: open the window and return its exit code.
    if args.is_empty() {
        let code = gui::run();
        return std::process::ExitCode::from(code.value() as u8);
    }
    // Otherwise, command line. `cli::run` returns a `Result`: `Ok(())` on
    // success, `Err(e)` with a message otherwise. `match` forces us to
    // handle both cases; the error is printed on standard error.
    // `&args` lends the vector without giving up ownership.
    match cli::run(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
