// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-volumes` : gestionnaire de volumes.
//!
//! ```text
//! waystep-volumes --add nas=//serveur/partage   # ajoute (ou remplace) un volume
//! waystep-volumes --remove nas                  # retire un volume
//! waystep-volumes --list                        # liste les volumes personnalisés
//! waystep-volumes --volume sauvegardes=/mnt/backup   # volume pour la session
//! ```

use waystep_dockapps::{
    launch,
    sources::Sys,
    volumes::{add_entry, config_path, parse_config, remove_entry, CustomVol, Vmgr},
};

/// Volumes `--volume nom=chemin` passés sur la ligne de commande (session).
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

    if list {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        for v in parse_config(&text) {
            println!("{} = {}", v.name, v.target);
        }
        return;
    }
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
    if let Some(name) = remove {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let new = remove_entry(&text, &name);
        if new != text {
            let _ = std::fs::write(&path, &new);
        }
        println!("volume « {name} » retiré (s'il était présent)");
        return;
    }

    launch(
        "waystep-volumes",
        "gestionnaire de volumes : double clic pour déplier la liste (taux de remplissage par volume), clic droit pour monter/démonter ; les volumes personnalisés (lecteur réseau…) sont gérés par --add/--remove/--list.",
        "waystep-volumes [--volume nom=chemin]…",
        |args, _| Vmgr::new(Sys::default(), Some(config_path()), extra_from_args(args)),
    );
}
