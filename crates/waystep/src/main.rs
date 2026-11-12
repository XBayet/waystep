// SPDX-License-Identifier: GPL-3.0-or-later
//! Waystep — compositeur Wayland dans l'esprit de Window Maker.
//!
//! Deux backends : imbriqué (`winit`) et console (`tty`). Le socle dérive de
//! l'exemple `smallvil` et du backend `udev` d'anvil (Smithay, MIT, voir NOTICE).

#![allow(irrefutable_let_patterns)]

mod apps;
mod binds;
mod cursor;
mod dockapp;
mod focus;
mod grabs;
mod handlers;
mod i18n;
mod input;
mod ipc;
mod layout;
mod menu;
mod output_management;
mod outputs;
mod render;
mod screencopy;
mod shell;
mod state;
mod toplevels;
mod udev;
mod winit;
mod workspace;
mod xwayland;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
pub use state::Waystep;
use waystep_config::Config;

/// Données de la boucle d'événements : l'état du compositeur lui-même
/// (certains modules de Smithay, comme ext-idle-notify, l'exigent).
pub type CalloopData = Waystep;

const USAGE: &str = "\
Usage : waystep [OPTIONS]

Options :
      --backend <winit|tty>  Mode imbriqué (fenêtre) ou plein écran sur une console.
                             Par défaut : winit si une session graphique existe
                             (WAYLAND_DISPLAY ou DISPLAY), tty sinon.
  -c, --command <PROG>   Lance PROG au démarrage à la place du terminal et de l'autostart
      --config <FICHIER> Utilise ce fichier de configuration KDL
      --check-config     Vérifie la configuration et quitte

  waystep msg <commande> Envoie une commande à la session en cours
                         (reload, config-path, version)
  -h, --help             Affiche cette aide
  -V, --version          Affiche la version";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Backend {
    Winit,
    Tty,
}

struct Cli {
    backend: Option<Backend>,
    command: Option<String>,
    config: Option<std::path::PathBuf>,
    check_config: bool,
}

fn parse_cli() -> Result<Cli, String> {
    let mut cli = Cli {
        backend: None,
        command: None,
        config: None,
        check_config: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--command" => {
                cli.command = Some(args.next().ok_or("--command attend un programme")?);
            }
            "--config" => {
                cli.config = Some(args.next().ok_or("--config attend un chemin")?.into());
            }
            "--check-config" => cli.check_config = true,
            "--backend" => {
                cli.backend = Some(match args.next().as_deref() {
                    Some("winit") => Backend::Winit,
                    Some("tty") => Backend::Tty,
                    _ => return Err("--backend attend winit ou tty".into()),
                });
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("waystep {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => return Err(format!("option inconnue : {other}\n\n{USAGE}")),
        }
    }
    Ok(cli)
}

/// Lance une dock-app : un programme livré avec Waystep est cherché d'abord à
/// côté de l'exécutable `waystep` (utile en développement), puis dans le PATH.
pub fn spawn_dockapp(cmd: &[String]) -> Option<u32> {
    let (prog, args) = cmd.split_first()?;
    let local = (!prog.contains('/'))
        .then(|| std::env::current_exe().ok())
        .flatten()
        .and_then(|exe| exe.parent().map(|d| d.join(prog)))
        .filter(|p| p.is_file());
    let mut full = vec![local.map_or_else(|| prog.clone(), |p| p.to_string_lossy().into_owned())];
    full.extend(args.iter().cloned());
    spawn(&full)
}

/// Lance une commande (programme puis arguments) sans attendre sa fin.
/// Renvoie le PID du processus lancé.
pub fn spawn(cmd: &[String]) -> Option<u32> {
    let (prog, args) = cmd.split_first()?;
    match std::process::Command::new(prog).args(args).spawn() {
        // Récolte le processus à sa fin pour ne pas laisser de zombie.
        Ok(mut child) => {
            let pid = child.id();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Some(pid)
        }
        Err(err) => {
            tracing::warn!(%prog, %err, "lancement impossible");
            None
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `waystep msg reload` : client du canal de commande.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("msg") {
        let command = args[1..].join(" ");
        if command.is_empty() {
            eprintln!("usage : waystep msg reload|config-path|version");
            std::process::exit(2);
        }
        match ipc::send(&command) {
            Ok(reply) if reply.starts_with("ok") => {
                println!("{}", reply.trim_start_matches("ok").trim_start());
                return Ok(());
            }
            Ok(reply) => {
                eprintln!("{}", reply.trim_start_matches("erreur").trim_start());
                std::process::exit(1);
            }
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }
    let cli = match parse_cli() {
        Ok(cli) => cli,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };

    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }

    let loaded = match &cli.config {
        Some(path) => Config::load_from(path),
        None => Config::load(),
    };

    if cli.check_config {
        return match loaded {
            Ok(_) => {
                println!("configuration valide");
                Ok(())
            }
            Err(err) => {
                eprintln!("configuration invalide : {err}");
                std::process::exit(1);
            }
        };
    }

    let config = loaded.unwrap_or_else(|err| {
        tracing::error!(%err, "configuration invalide, valeurs par défaut utilisées");
        Config::default()
    });
    i18n::apply(&config);

    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!(
            "waystep : XDG_RUNTIME_DIR n'est pas défini (ouvrez une session via logind ou seatd)"
        );
        std::process::exit(1);
    }

    let mut event_loop: EventLoop<'static, CalloopData> = EventLoop::try_new()?;

    let display: Display<Waystep> = Display::new()?;
    let mut data = Waystep::new(&mut event_loop, display, config);

    let backend = cli.backend.unwrap_or_else(|| {
        let nested =
            std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
        if nested {
            Backend::Winit
        } else {
            Backend::Tty
        }
    });
    tracing::info!(?backend, "démarrage");
    match backend {
        Backend::Winit => crate::winit::init_winit(&mut event_loop, &mut data)?,
        Backend::Tty => {
            if let Err(err) = crate::udev::init_udev(&mut event_loop, &mut data) {
                eprintln!("waystep : {err}");
                std::process::exit(1);
            }
        }
    }

    data.startup = Some(cli.command.clone());
    data.config_file = cli.config.clone();
    ipc::listen(&mut event_loop, &mut data);
    let xwayland_available = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join("Xwayland").is_file()));
    if data.config.xwayland && xwayland_available {
        crate::xwayland::start(&mut event_loop, &mut data);
    } else {
        if data.config.xwayland {
            tracing::info!("Xwayland introuvable : pas d'applications X11");
        }
        data.launch_startup_programs();
    }

    event_loop.run(None, &mut data, move |data| {
        crate::udev::after_dispatch(data);
        data.refresh_toplevels();
        data.output_management_refresh();
        if backend == Backend::Tty {
            data.space.refresh();
            data.popups.cleanup();
        }
        // Les événements destinés aux clients partent sans attendre la trame suivante.
        let _ = data.display_handle.flush_clients();
    })?;

    if let Some(path) = data.ipc_path.take() {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}
