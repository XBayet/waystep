// SPDX-License-Identifier: GPL-3.0-or-later
//! Préférences de Waystep — l'équivalent de WPrefs.app : sans argument, la
//! fenêtre ; avec, la ligne de commande (`waystep-prefs --help`).
//!
//! Ce fichier est le point d'entrée de l'exécutable. Il ne fait qu'aiguiller :
//! l'interface graphique est dans `gui.rs`, la ligne de commande dans
//! `cli.rs`, et les deux s'appuient sur la bibliothèque du même crate
//! (`lib.rs` : locales, écrans, imprimantes, session, XKB).
//!
//! Notions Rust rencontrées ici : `mod` (déclaration de modules privés au
//! binaire), `Result` et `match` (traitement explicite du succès et de
//! l'échec), `Vec<String>` (tableau dynamique de chaînes possédées).

// Modules propres à l'exécutable : ils ne font pas partie de la bibliothèque
// publique (pas de `pub`), car seuls `main` et eux-mêmes en ont besoin.
mod cli;
mod gui;

/// Point d'entrée : choisit entre la fenêtre GTK et la ligne de commande.
///
/// `main` renvoie un `ExitCode`, le code de sortie du processus vu par le
/// shell (0 = succès). Le code de GTK (`glib::ExitCode`) est converti en
/// octet, seul format que le système accepte.
fn main() -> std::process::ExitCode {
    // Les arguments, sans le premier (le nom du programme). `collect()`
    // rassemble l'itérateur dans le type annoté, ici un `Vec<String>`.
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Aucun argument : on ouvre la fenêtre et on rend son code de sortie.
    if args.is_empty() {
        let code = gui::run();
        return std::process::ExitCode::from(code.value() as u8);
    }
    // Sinon, ligne de commande. `cli::run` renvoie un `Result` : `Ok(())` en
    // cas de succès, `Err(e)` avec un message sinon. `match` oblige à traiter
    // les deux cas ; l'erreur est affichée sur la sortie d'erreur.
    // `&args` prête le vecteur sans en céder la propriété.
    match cli::run(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
