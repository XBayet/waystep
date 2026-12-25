// SPDX-License-Identifier: GPL-3.0-or-later
//! Talking to the running Waystep session (command channel).
//!
//! The Waystep compositor (the program that displays the windows of
//! Wayland applications, called "clients") opens a local Unix socket (see
//! `crates/waystep/src/ipc.rs`). We write one command per line (`reload`,
//! `config-path`, `version`) and read a one-line reply starting with `ok`
//! or `erreur`. This module is the client side of that channel: the
//! preferences tool uses it to have the configuration re-read after
//! changing it, and to find out which file the session uses.
//!
//! Rust notions met here: `Option` / `Result`, the `?` operator, closures
//! passed to `or_else` / `map_err`, and the I/O traits (`Write`, `BufRead`)
//! that must be imported to use their methods.

// The `BufRead` and `Write` traits are imported to make their methods
// (`read_line`, `writeln!`) available on the types implementing them: in
// Rust, a trait method can only be called when the trait is in scope.
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

/// Path of the session socket.
///
/// Waystep exports `WAYSTEP_SOCKET` into its clients' environment; failing
/// that (tool started outside the session, from a terminal opened
/// elsewhere), we rebuild the conventional name
/// `$XDG_RUNTIME_DIR/waystep-$WAYLAND_DISPLAY.sock`. `None` if neither is
/// possible.
fn socket() -> Option<PathBuf> {
    // `var_os` returns an `Option`; `or_else` only calls the closure when
    // the first source is missing. Inside the closure, `?` returns from the
    // closure (not the function) with `None` as soon as a variable is missing.
    std::env::var_os("WAYSTEP_SOCKET")
        .map(PathBuf::from)
        .or_else(|| {
            let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
            let display = std::env::var("WAYLAND_DISPLAY").ok()?;
            Some(PathBuf::from(dir).join(format!("waystep-{display}.sock")))
        })
}

/// Sends a command; returns the reply without the `ok` prefix.
///
/// An `erreur …` reply becomes `Err` with the text following the word
/// `erreur`. Any local failure (socket not found, connection refused,
/// 10 s timeout exceeded) also becomes a readable `Err`.
pub fn send(command: &str) -> Result<String, String> {
    // Step 1: connect. `ok_or` turns an `Option` into a `Result` so the
    // absence can be propagated with `?`; `map_err` converts the system
    // error into a message. The `?` returns the `Err` to the caller.
    let path = socket().ok_or("Waystep does not seem to be running (WAYSTEP_SOCKET missing)")?;
    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("Waystep unreachable ({}): {e}", path.display()))?;
    // Step 2: bound the wait for the reply, so the interface does not
    // freeze if the compositor does not answer.
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    // Step 3: write the command, then read one reply line.
    // `BufReader::new(stream)` takes ownership of the socket (it is
    // "moved"): we can no longer use it afterwards, which is fine here.
    writeln!(stream, "{command}").map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    // Step 4: interpret the `ok` / `erreur` prefix.
    let reply = reply.trim_end();
    match reply.strip_prefix("ok") {
        Some(rest) => Ok(rest.trim().to_owned()),
        None => Err(reply.trim_start_matches("error").trim().to_owned()),
    }
}

/// Asks Waystep to re-read its configuration.
pub fn reload() -> Result<(), String> {
    send("reload").map(|_| ())
}

/// Asks the session to write the image of the dock to `path` (a PNG file,
/// written at its next frame).
pub fn dock_image(path: &std::path::Path) -> Result<(), String> {
    send(&format!("dock-image {}", path.display())).map(|_| ())
}

/// Configuration file used by the session (otherwise the default one).
///
/// If the session does not answer, we fall back to the standard user path
/// (`Config::user_path`, from the `waystep-config` crate), so the tool
/// stays usable outside a session.
pub fn config_path() -> Option<PathBuf> {
    send("config-path")
        .ok()
        .map(PathBuf::from)
        .or_else(waystep_config::Config::user_path)
}
