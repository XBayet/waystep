// SPDX-License-Identifier: GPL-3.0-or-later
//! Waystep — compositeur Wayland dans l'esprit de Window Maker.
//!
//! Deux backends : imbriqué (`winit`) et console (`tty`). Le socle dérive de
//! l'exemple `smallvil` et du backend `udev` d'anvil (Smithay, MIT, voir NOTICE).

#![allow(irrefutable_let_patterns)]

mod appicons;
mod apps;
mod binds;
mod cursor;
mod dock;
mod dockapp;
mod edges;
mod focus;
mod grabs;
mod handlers;
mod hover;
mod i18n;
mod input;
mod ipc;
mod layout;
mod menu;
mod output_management;
mod outputs;
mod render;
mod rows;
mod screencopy;
mod shell;
mod state;
mod switcher;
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

const IMPORT_USAGE: &str = "\
usage : waystep import-wmaker [--dry-run] [--config FICHIER] [DOSSIER]

Reprend les réglages de Window Maker (DOSSIER, par défaut ~/GNUstep/Defaults :
WindowMaker, WMRootMenu, WMState) dans waystep.kdl et state.kdl. La
configuration existante est d'abord copiée en waystep.kdl.avant-import.
--dry-run affiche le résultat sans rien écrire.";

/// `waystep import-wmaker` : lit les réglages GNUstep et les écrit dans la
/// configuration de Waystep (et `state.kdl` pour le dock).
fn import_wmaker(args: &[String], reload: bool) -> Result<(), String> {
    use waystep_config::{wmaker, ConfigEditor, State};
    let (mut dry_run, mut config, mut dir) = (false, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" | "-n" => dry_run = true,
            "--config" | "-C" => {
                config = Some(std::path::PathBuf::from(it.next().ok_or(IMPORT_USAGE)?))
            }
            "-h" | "--help" => {
                println!("{IMPORT_USAGE}");
                return Ok(());
            }
            d if !d.starts_with('-') && dir.is_none() => dir = Some(std::path::PathBuf::from(d)),
            _ => return Err(IMPORT_USAGE.into()),
        }
    }
    let dir = dir
        .or_else(wmaker::defaults_dir)
        .ok_or("dossier GNUstep introuvable (HOME non défini)")?;
    if !wmaker::present(&dir) {
        return Err(format!(
            "aucun réglage Window Maker dans {} (WindowMaker, WMRootMenu, WMState)",
            dir.display()
        ));
    }
    let import = wmaker::import(&dir).map_err(|e| e.to_string())?;
    let path = config
        .or_else(Config::user_path)
        .ok_or("chemin de la configuration introuvable")?;
    let mut editor = ConfigEditor::open(&path).map_err(|e| e.to_string())?;
    let state_path = State::path_for(&path);
    let mut state = State::load(&state_path).map_err(|e| e.to_string())?;
    import
        .apply(&mut editor, &mut state)
        .map_err(|e| e.to_string())?;
    print!("{}", import.report());
    if dry_run {
        println!("\n--- {} ---\n{}", path.display(), editor.text());
        println!("--- {} ---\n{}", state_path.display(), state.to_kdl());
        return Ok(());
    }
    if path.exists() {
        let backup = path.with_extension("kdl.avant-import");
        std::fs::copy(&path, &backup).map_err(|e| format!("copie de sauvegarde : {e}"))?;
        println!("sauvegarde : {}", backup.display());
    }
    editor.save().map_err(|e| e.to_string())?;
    state.save(&state_path).map_err(|e| e.to_string())?;
    println!(
        "écrit : {}\nécrit : {}",
        path.display(),
        state_path.display()
    );
    // Session en cours : elle relit la configuration.
    if reload && ipc::send("reload").is_ok_and(|r| r.starts_with("ok")) {
        println!("appliqué à la session en cours");
    }
    Ok(())
}

/// Sans configuration Waystep mais avec des réglages Window Maker : import
/// automatique, une seule fois (la configuration écrite l'empêche ensuite).
fn first_launch_import() {
    use waystep_config::wmaker;
    let (Some(config), Some(dir)) = (Config::user_path(), wmaker::defaults_dir()) else {
        return;
    };
    if config.exists() || !wmaker::present(&dir) {
        return;
    }
    match import_wmaker(&[dir.to_string_lossy().into_owned()], false) {
        Ok(()) => eprintln!(
            "waystep : réglages de Window Maker repris de {}",
            dir.display()
        ),
        Err(err) => eprintln!("waystep : import des réglages Window Maker impossible : {err}"),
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
    // `waystep import-wmaker` : reprise des réglages de Window Maker.
    if args.first().map(String::as_str) == Some("import-wmaker") {
        match import_wmaker(&args[1..], true) {
            Ok(()) => return Ok(()),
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

    // Premier lancement d'un ancien utilisateur de Window Maker : ses
    // réglages sont repris (ses fichiers GNUstep restent intacts).
    if cli.config.is_none() && !cli.check_config {
        first_launch_import();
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
    data.load_persisted_state();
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
