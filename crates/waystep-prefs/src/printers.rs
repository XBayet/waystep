// SPDX-License-Identifier: GPL-3.0-or-later
//! Printers, through the CUPS commands: list and state (`lpstat`), the
//! user's default printer (`lpoptions -d`). Adding or configuring a
//! printer is left to the system tool.
//!
//! CUPS is the standard printing service on Linux. Rather than linking a
//! library, this module runs its commands and reads their text output,
//! forced to English (`LC_ALL=C`) so the parsing does not depend on the
//! user's language. It serves the "Printers" page of `gui.rs` and the
//! `printers` command of `cli.rs`.
//!
//! Rust notions met here: `#[derive]`, `Option` and `?`, `then` (from
//! `bool` to `Option`), chained iterators, slices (`&[&str]`) and the
//! `'static` lifetime.

use std::process::Command;

/// A printer known to CUPS, as shown to the user.
///
/// `#[derive(…)]` asks the compiler to write trait implementations
/// automatically: `Debug` (debug printing), `Clone` (explicit copy),
/// `PartialEq`/`Eq` (comparison with `==`, handy in tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printer {
    /// CUPS queue name (the one passed to `lpoptions -d`).
    pub name: String,
    /// State as given by CUPS ("idle", "printing"…).
    /// In practice, [`parse`] translates it into « prête », « désactivée »,
    /// « en cours d'impression » or « état inconnu ».
    pub status: String,
    /// True for the default printer.
    pub default: bool,
}

/// Runs a command in English and returns its standard output if it
/// succeeded; `None` if it cannot be found or failed.
///
/// `&[&str]` is a slice: a borrowed view over a sequence of strings,
/// whatever way it is stored (array, `Vec`…).
fn run(cmd: &str, args: &[&str]) -> Option<String> {
    // `.ok()?`: a launch error becomes `None` and returns early.
    let out = Command::new(cmd)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    // `bool::then` yields `Some(…)` if the boolean is true, `None`
    // otherwise; the closure is only evaluated in the first case.
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Is CUPS installed and reachable?
///
/// `lpstat -r` answers "scheduler is running" when the daemon is up.
pub fn available() -> bool {
    run("lpstat", &["-r"]).is_some_and(|s| s.contains("is running"))
}

/// Printers known to CUPS.
///
/// Combines two calls: `lpstat -p` (one line per printer, with its state)
/// and `lpstat -d` (default destination). A failing command counts as
/// empty output.
pub fn list() -> Vec<Printer> {
    let status = run("lpstat", &["-p"]).unwrap_or_default();
    let default = run("lpstat", &["-d"]).unwrap_or_default();
    parse(&status, &default)
}

/// Lines `printer NAME is idle.  enabled since …` and
/// `system default destination: NAME`.
///
/// Kept separate from [`list`] so it can be tested without CUPS. Lines
/// that do not start with `printer ` (e.g. "reason unavailable" lines) are
/// ignored. The English state is translated into a short French label.
pub fn parse(status: &str, default: &str) -> Vec<Printer> {
    // Default printer name: the text after `destination:`. `find_map`
    // returns the first `Some` result; if there is no default ("no system
    // default destination"), the result is `None`.
    let default_name = default.lines().find_map(|l| {
        l.split_once("destination:")
            .map(|(_, n)| n.trim().to_owned())
    });
    // One `Printer` per `printer NAME …` line: the name is the first word,
    // the state is deduced from the rest of the line.
    status
        .lines()
        .filter_map(|l| l.strip_prefix("printer "))
        .filter_map(|rest| {
            let (name, tail) = rest.split_once(' ')?;
            let state = if tail.contains("disabled") {
                "désactivée"
            } else if tail.starts_with("is idle") {
                "prête"
            } else if tail.starts_with("now printing") {
                "en cours d'impression"
            } else {
                "état inconnu"
            };
            Some(Printer {
                name: name.to_owned(),
                status: state.to_owned(),
                // `as_deref` views the `Option<String>` as an
                // `Option<&str>` to compare it with the `&str` without a copy.
                default: default_name.as_deref() == Some(name),
            })
        })
        .collect()
}

/// User's default printer (no administrator rights needed).
///
/// `lpoptions -d` writes the choice to `~/.cups/lpoptions`, which belongs
/// to the user. On failure, the command's error message is returned as is.
pub fn set_default(name: &str) -> Result<(), String> {
    let out = Command::new("lpoptions")
        .args(["-d", name])
        .output()
        .map_err(|e| format!("lpoptions : {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Opens the system tool to add or configure printers:
/// system-config-printer if installed, otherwise the CUPS web interface.
///
/// Returns the name of the command started. The `&'static str` type means
/// a string that lives for the whole program (here, a literal in the
/// code), which lets us return it without a copy. The command is started
/// without waiting for it to finish (`spawn`); only a launch failure is
/// detected.
pub fn open_manager() -> Result<&'static str, String> {
    // Candidates tried in order. `&[][..]` and `&[…][..]` turn arrays of
    // different sizes into slices of the same type, so they fit in a single
    // array of pairs.
    for (cmd, args) in [
        ("system-config-printer", &[][..]),
        ("xdg-open", &["http://localhost:631/printers/"][..]),
    ] {
        if Command::new(cmd).args(args).spawn().is_ok() {
            return Ok(cmd);
        }
    }
    Err("ni system-config-printer ni xdg-open ne sont disponibles".into())
}

/// Tests of the `lpstat` parsing, on hand-written outputs.
#[cfg(test)]
mod tests {
    use super::*;

    /// Covers the three recognized states, ignoring a reason line
    /// (`\treason unknown`), spotting the default printer, and the case
    /// with no printer at all.
    #[test]
    fn parses_lpstat() {
        let status = "printer Bureau is idle.  enabled since Mon 01 Jan\n\
                      printer Etiquettes disabled since Tue -\n\treason unknown\n\
                      printer Couleur now printing Couleur-12.  enabled since …\n";
        let p = parse(status, "system default destination: Couleur\n");
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].status, "prête");
        assert_eq!(p[1].status, "désactivée");
        assert!(p[2].default && !p[0].default);
        assert!(parse("", "no system default destination\n").is_empty());
    }
}
