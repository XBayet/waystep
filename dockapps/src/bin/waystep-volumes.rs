// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-volumes`: volume manager.
//!
//! ```text
//! waystep-volumes --add nas=//serveur/partage   # adds (or replaces) a volume
//! waystep-volumes --remove nas                  # removes a volume
//! waystep-volumes --list                        # lists the custom volumes
//! waystep-volumes --volume sauvegardes=/mnt/backup   # volume for the session
//! ```
//!
//! Unlike the other binaries, this one is not *only* a dock-app launcher
//! (the common `launch` pattern is explained in `waystep-clock.rs`): it is
//! also a small command-line tool that edits the list of custom volumes
//! persisted in `volumes.conf` (see `volumes::config_path`). `--add`,
//! `--remove` and `--list` do their job and exit without ever connecting to
//! the compositor; otherwise the `Vmgr` dock-app (module `volumes`) is
//! launched, with the extra `--volume` entries kept for this session only.
//!
//! Rust notions met here: a `while` loop with a manual index (needed to
//! consume an option *and* its value), `match` arms with a guard
//! (`"--add" if …`), and `let … else` to leave early on a malformed entry.
//! `std::process::exit(code)` ends the process at once with an exit status
//! (2 for a usage error, 1 for a write failure, as is customary).

use waystep_dockapps::{
    launch,
    sources::Sys,
    volumes::{add_entry, config_path, parse_config, remove_entry, CustomVol, Vmgr},
};

/// Volumes `--volume name=path` given on the command line (session only,
/// never written to the configuration file).
///
/// Malformed entries (no `=`, empty name or path) are silently skipped. When
/// `--volume` is found, the index advances by one extra step so that its
/// value is not examined again as an option.
fn extra_from_args(args: &[String]) -> Vec<CustomVol> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--volume" {
            if let Some(entry) = args.get(i + 1) {
                if let Some((name, target)) = entry.split_once('=') {
                    let (name, target) = (name.trim(), target.trim());
                    if !name.is_empty() && !target.is_empty() {
                        out.push(CustomVol {
                            name: name.to_owned(),
                            target: target.to_owned(),
                        });
                    }
                }
            }
            i += 1;
        }
        i += 1;
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = config_path();

    // Step 1: scan the arguments for the configuration commands. Each
    // command that takes a value consumes the next argument (`i += 1` in
    // its arm); the guard `if i + 1 < args.len()` ignores a command given
    // without a value. Unknown arguments (including `--volume`) are left for
    // the dock-app.
    let mut add = None;
    let mut remove = None;
    let mut list = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--add" if i + 1 < args.len() => {
                add = Some(args[i + 1].clone());
                i += 1;
            }
            "--remove" if i + 1 < args.len() => {
                remove = Some(args[i + 1].clone());
                i += 1;
            }
            "--list" => list = true,
            _ => {}
        }
        i += 1;
    }

    // Step 2: `--list` prints the custom volumes from the configuration
    // file (a missing file reads as empty) and exits.
    if list {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        for v in parse_config(&text) {
            println!("{} = {}", v.name, v.target);
        }
        return;
    }
    // Step 3: `--add name=path` validates the entry, rewrites the file with
    // the entry added or replaced (keeping comments and order), creating the
    // configuration directory if needed, and exits.
    if let Some(entry) = add {
        let Some((name, target)) = entry.split_once('=') else {
            eprintln!("--add attend nom=chemin (ex. --add nas=//serveur/partage)");
            std::process::exit(2);
        };
        let (name, target) = (name.trim(), target.trim());
        if name.is_empty() || target.is_empty() || name.contains('=') || name.starts_with('#') {
            eprintln!("--add : le nom et le chemin doivent être non vides (et le nom ne pas contenir « = » ni commencer par « # »)");
            std::process::exit(2);
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let new = add_entry(&text, name, target);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::write(&path, &new) {
            Ok(()) => println!("volume « {name} » ajouté dans {}", path.display()),
            Err(err) => {
                eprintln!("écriture impossible ({}) : {err}", path.display());
                std::process::exit(1);
            }
        }
        return;
    }
    // Step 4: `--remove name` rewrites the file without that entry, only if
    // something actually changed, and exits.
    if let Some(name) = remove {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let new = remove_entry(&text, &name);
        if new != text {
            let _ = std::fs::write(&path, &new);
        }
        println!("volume « {name} » retiré (s'il était présent)");
        return;
    }

    // Step 5: no configuration command: run the dock-app. The custom volumes
    // from the file are read by `Vmgr` itself from `config_path()`; the
    // session volumes come from `--volume`.
    launch(
        "waystep-volumes",
        "gestionnaire de volumes : double clic pour déplier la liste (taux de remplissage par volume), clic droit pour monter/démonter ; les volumes personnalisés (lecteur réseau…) sont gérés par --add/--remove/--list.",
        "waystep-volumes [--volume nom=chemin]…",
        |args, _| Vmgr::new(Sys::default(), Some(config_path()), extra_from_args(args)),
    );
}
