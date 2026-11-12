// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialogue avec la session Waystep en cours (canal de commande).

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

fn socket() -> Option<PathBuf> {
    std::env::var_os("WAYSTEP_SOCKET")
        .map(PathBuf::from)
        .or_else(|| {
            let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
            let display = std::env::var("WAYLAND_DISPLAY").ok()?;
            Some(PathBuf::from(dir).join(format!("waystep-{display}.sock")))
        })
}

/// Envoie une commande ; renvoie la réponse sans le préfixe `ok`.
pub fn send(command: &str) -> Result<String, String> {
    let path = socket().ok_or("Waystep ne semble pas lancé (WAYSTEP_SOCKET absent)")?;
    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("Waystep injoignable ({}) : {e}", path.display()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    writeln!(stream, "{command}").map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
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
pub fn config_path() -> Option<PathBuf> {
    send("config-path")
        .ok()
        .map(PathBuf::from)
        .or_else(waystep_config::Config::user_path)
}
