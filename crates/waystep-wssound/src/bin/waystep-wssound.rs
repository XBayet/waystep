//! `waystep-wssound`: plays a sound for each event of the running Waystep
//! session — the modern take on Window Maker's `wmsound`, named `wssound`
//! for "Waystep sound".
//!
//! How it works, end to end:
//!
//! 1. the compositor broadcasts its events (application started, workspace
//!    changed, window iconified…) as `event <name>` lines on its command
//!    socket, to every client that subscribed by sending `events`;
//! 2. this daemon reads Window Maker's `WMSound` file (a GNUstep property
//!    list: one key per event, plus a `SoundPath` of directories), so a
//!    former Window Maker user keeps their sounds without converting
//!    anything;
//! 3. it connects to the socket, subscribes, then for each `event <name>`
//!    line looks up the matching WAV file and plays it with an external
//!    player (`paplay`, `pw-play` or `aplay`, whichever is installed —
//!    Waystep itself has no audio backend).
//!
//! The daemon is deliberately dumb and small: it never blocks the
//! compositor (it is a client, not a part of it), a missing file or an
//! unknown event is silently skipped, and a finished player process is
//! reaped so no zombie is left behind.
//!
//! Rust notions met here:
//! - `BufReader::read_line` in a loop: blocking read, `Ok(0)` meaning the
//!   peer closed the connection (end of session);
//! - `std::process::Child` and `try_wait`: checking whether a background
//!   process ended without waiting for it;
//! - `Vec::retain_mut` to reap finished children in place.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use waystep_config::wmaker;
use waystep_wssound::{event_key, find_player, SoundSet};

const USAGE: &str = "\
usage : waystep-wssound [--dir DOSSIER] [--socket CHEMIN] [--player CMD]

Joue les sons des événements de la session Waystep, réglés à la façon de
Window Maker : le fichier WMSound du dossier DOSSIER (par défaut
~/GNUstep/Defaults) associe une clé (AppStart, Iconify, WorkspaceChange,
Shutdown…) à un fichier WAV, cherché dans les répertoires de SoundPath.
Le lecteur (par défaut le premier trouvé parmi paplay, pw-play, aplay)
reçoit le fichier WAV en argument. Sans WMSound, le démon refuse de
tourner : aucun son n'est configuré.";

/// Socket of the running compositor: `WAYSTEP_SOCKET` (set by Waystep for
/// the programs it launches), otherwise derived from `WAYLAND_DISPLAY`
/// (`wayland-1` → `$XDG_RUNTIME_DIR/waystep-wayland-1.sock`).
fn find_socket() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WAYSTEP_SOCKET") {
        return Some(PathBuf::from(p));
    }
    let display = std::env::var("WAYLAND_DISPLAY").ok()?;
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(dir).join(format!("waystep-{display}.sock")))
}

/// Reaps the finished player processes: `try_wait` returns `Ok(None)`
/// while a child is still running (keep it) and `Ok(Some(…))` once it is
/// done (drop it, the zombie disappears). A `try_wait` error (child gone)
/// also drops the entry.
fn reap(children: &mut Vec<Child>) {
    children.retain_mut(|child| child.try_wait().map(|done| done.is_none()).unwrap_or(false));
}

fn main() {
    // Step 1: options. The first argument that does not start with `-`
    // would be ambiguous here (there is no positional argument), so
    // anything unknown is rejected with the usage.
    let (mut dir, mut socket, mut player) = (None, None, None);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dir" => {
                dir = Some(PathBuf::from(it.next().unwrap_or_else(|| {
                    eprintln!("{USAGE}");
                    std::process::exit(2);
                })))
            }
            "--socket" => {
                socket = Some(PathBuf::from(it.next().unwrap_or_else(|| {
                    eprintln!("{USAGE}");
                    std::process::exit(2);
                })))
            }
            "--player" => {
                player = Some(it.next().unwrap_or_else(|| {
                    eprintln!("{USAGE}");
                    std::process::exit(2);
                }))
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            other => {
                eprintln!("option inconnue « {other} »\n{USAGE}");
                std::process::exit(2);
            }
        }
    }

    // Step 2: the sounds. Without a readable WMSound there is nothing to
    // play: say so and leave (the session keeps running without sounds).
    let dir = dir
        .or_else(wmaker::defaults_dir)
        .unwrap_or_else(|| PathBuf::from("GNUstep/Defaults"));
    let Some(sounds) = SoundSet::load(&dir) else {
        eprintln!(
            "waystep-wssound : aucun WMSound lisible dans {}",
            dir.display()
        );
        std::process::exit(1);
    };
    if sounds.is_empty() {
        eprintln!(
            "waystep-wssound : WMSound de {} sans aucun son",
            dir.display()
        );
        std::process::exit(1);
    }

    // Step 3: the player. `--player` wins; otherwise the first of
    // paplay / pw-play / aplay present in PATH.
    let Some(player) = player.or_else(|| find_player().map(str::to_owned)) else {
        eprintln!("waystep-wssound : aucun lecteur audio trouvé (paplay, pw-play, aplay)");
        std::process::exit(1);
    };

    // Step 4: connection to the compositor and subscription. The reply
    // must be `ok …`; anything else is an error worth reporting.
    let socket = socket.or_else(find_socket).unwrap_or_else(|| {
        eprintln!(
            "waystep-wssound : WAYSTEP_SOCKET et WAYLAND_DISPLAY absents : Waystep tourne-t-il ?"
        );
        std::process::exit(1);
    });
    let Ok(stream) = std::os::unix::net::UnixStream::connect(&socket) else {
        eprintln!(
            "waystep-wssound : connexion à {} impossible : Waystep tourne-t-il ?",
            socket.display()
        );
        std::process::exit(1);
    };
    let mut writer = stream.try_clone().expect("duplication du socket");
    if writeln!(writer, "events").is_err() {
        eprintln!("waystep-wssound : abonnement impossible");
        std::process::exit(1);
    }
    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    if reader.read_line(&mut reply).is_err() || !reply.starts_with("ok") {
        eprintln!("waystep-wssound : abonnement refusé ({})", reply.trim());
        std::process::exit(1);
    }
    println!(
        "waystep-wssound : {} son(s) configuré(s), lecteur {}, à l'écoute de {}",
        sounds.sounds_len(),
        player,
        socket.display()
    );

    // Step 5: the event loop. One line at a time, forever: `Ok(0)` means
    // the compositor closed the connection (end of session) and the
    // daemon exits quietly. Each `event <name>` line is matched to a WAV
    // file and played; anything else is ignored (future event kinds, or
    // noise).
    let mut children: Vec<Child> = Vec::new();
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) => {
                eprintln!("waystep-wssound : lecture interrompue : {err}");
                break;
            }
        }
        let Some(event) = line.strip_prefix("event ").map(str::trim) else {
            continue;
        };
        // Two silent skips: an event with no configured sound (the
        // mapping to the WMSound key fails) and a key whose file cannot
        // be found. `event_key` is only used to skip the unknown events
        // early; `file_for` does the same check internally.
        if event_key(event).is_none() {
            continue;
        }
        let Some(file) = sounds.file_for(event) else {
            continue;
        };
        // Reap the players that finished, then start a new one. The
        // standard streams are detached: the player must not write into
        // our terminal nor wait on us.
        reap(&mut children);
        match Command::new(&player)
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => children.push(child),
            Err(err) => {
                eprintln!(
                    "waystep-wssound : lancement de {} impossible : {err}",
                    player
                );
            }
        }
    }
}
