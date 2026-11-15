// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialogue avec la session Waystep en cours (canal de commande).
//!
//! Le compositeur Waystep (le programme qui affiche les fenêtres des
//! applications Wayland, dites « clients ») ouvre une socket Unix locale
//! (voir `crates/waystep/src/ipc.rs`). On y écrit une commande par ligne
//! (`reload`, `config-path`, `version`) et on lit une réponse d'une ligne
//! commençant par `ok` ou `erreur`. Ce module est le côté client de ce
//! canal : l'outil de préférences s'en sert pour faire relire la
//! configuration après l'avoir modifiée, et pour savoir quel fichier la
//! session utilise.
//!
//! Notions Rust rencontrées : `Option` / `Result`, l'opérateur `?`, les
//! fermetures passées à `or_else` / `map_err`, et les traits d'entrée-sortie
//! (`Write`, `BufRead`) qu'il faut importer pour utiliser leurs méthodes.

// Les traits `BufRead` et `Write` sont importés pour rendre leurs méthodes
// (`read_line`, `writeln!`) disponibles sur les types qui les implémentent :
// en Rust, une méthode de trait n'est appelable que si le trait est en portée.
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

/// Chemin de la socket de la session.
///
/// Waystep exporte `WAYSTEP_SOCKET` dans l'environnement de ses clients ;
/// à défaut (outil lancé hors de la session, depuis un terminal ouvert
/// ailleurs), on reconstruit le nom conventionnel
/// `$XDG_RUNTIME_DIR/waystep-$WAYLAND_DISPLAY.sock`. `None` si ni l'un ni
/// l'autre n'est possible.
fn socket() -> Option<PathBuf> {
    // `var_os` renvoie un `Option` ; `or_else` n'appelle la fermeture que si
    // la première source est absente. Dans la fermeture, `?` sort de la
    // fermeture (pas de la fonction) avec `None` dès qu'une variable manque.
    std::env::var_os("WAYSTEP_SOCKET")
        .map(PathBuf::from)
        .or_else(|| {
            let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
            let display = std::env::var("WAYLAND_DISPLAY").ok()?;
            Some(PathBuf::from(dir).join(format!("waystep-{display}.sock")))
        })
}

/// Envoie une commande ; renvoie la réponse sans le préfixe `ok`.
///
/// Une réponse `erreur …` devient `Err` avec le texte qui suit le mot
/// `erreur`. Toute défaillance locale (socket introuvable, connexion
/// refusée, délai de 10 s dépassé) devient aussi un `Err` lisible.
pub fn send(command: &str) -> Result<String, String> {
    // Étape 1 : se connecter. `ok_or` change un `Option` en `Result` pour
    // pouvoir propager l'absence avec `?` ; `map_err` convertit l'erreur
    // système en message. Le `?` renvoie l'`Err` à l'appelant.
    let path = socket().ok_or("Waystep ne semble pas lancé (WAYSTEP_SOCKET absent)")?;
    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("Waystep injoignable ({}) : {e}", path.display()))?;
    // Étape 2 : borner l'attente de la réponse, pour ne pas figer
    // l'interface si le compositeur ne répond pas.
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    // Étape 3 : écrire la commande puis lire une ligne de réponse.
    // `BufReader::new(stream)` prend possession de la socket (elle est
    // « déplacée ») : on ne peut plus l'utiliser ensuite, ce qui convient.
    writeln!(stream, "{command}").map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    // Étape 4 : interpréter le préfixe `ok` / `erreur`.
    let reply = reply.trim_end();
    match reply.strip_prefix("ok") {
        Some(rest) => Ok(rest.trim().to_owned()),
        None => Err(reply.trim_start_matches("erreur").trim().to_owned()),
    }
}

/// Demande à Waystep de relire sa configuration.
pub fn reload() -> Result<(), String> {
    send("reload").map(|_| ())
}

/// Fichier de configuration utilisé par la session (sinon celui par défaut).
///
/// Si la session ne répond pas, on se rabat sur le chemin utilisateur
/// standard (`Config::user_path`, du crate `waystep-config`), pour que
/// l'outil reste utilisable hors session.
pub fn config_path() -> Option<PathBuf> {
    send("config-path")
        .ok()
        .map(PathBuf::from)
        .or_else(waystep_config::Config::user_path)
}
