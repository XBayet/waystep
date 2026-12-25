// SPDX-License-Identifier: GPL-3.0-or-later
//! Waystep — a Wayland compositor in the spirit of Window Maker.
//!
//! Two backends: nested (`winit`) and console (`tty`). The foundation is derived
//! from the `smallvil` example and anvil's `udev` backend (Smithay, MIT, see NOTICE).
//!
//! # Role of this file
//!
//! This is the program's entry point (`fn main`). It reads the command line,
//! handles the subcommands that do not start a session (`waystep msg …`,
//! `waystep import-wmaker`, `--check-config`), loads the configuration,
//! builds the compositor state, picks a backend, then runs the event loop
//! until the session ends.
//!
//! # What a Wayland compositor is
//!
//! Under Wayland, the *compositor* is both the display server and the window
//! manager. Applications (the *clients*) connect to it through a Unix socket
//! (`$XDG_RUNTIME_DIR/wayland-N`) and send it *requests* defined by
//! *protocols* (xdg-shell for windows, wl_seat for keyboard and mouse…). The
//! compositor sends them back *events* ("here is a key press", "resize
//! yourself"), assembles the image of all windows and displays it. Waystep
//! relies on the Smithay library, which provides the building blocks
//! (protocols, rendering, input).
//!
//! # Overall architecture
//!
//! - **calloop event loop.** The whole compositor runs in a single thread,
//!   around a `calloop::EventLoop`. *Sources* are registered on it (the
//!   Wayland listening socket, client requests, keyboard and mouse input,
//!   screen vblanks, timers, the command channel…). When a source is ready,
//!   the loop calls its closure with mutable access to the central state.
//!   No locks and no concurrency: only one handler runs at a time.
//! - **Central state `Waystep`** (`state.rs`). A single structure holds
//!   everything: Smithay protocol states, the `Space` (the plane on which
//!   windows are placed), seat, configuration, dock, menus, workspaces… The
//!   loop passes it to every handler (alias [`CalloopData`]). Other modules
//!   add methods to this type through `impl Waystep { … }` blocks spread over
//!   several files.
//! - **Backends.** `winit.rs`: nested mode, Waystep shows up in a window of
//!   an existing session, rendering paced by a timer. `udev.rs`: console
//!   (TTY) mode, Waystep drives the screen itself through DRM/KMS and the
//!   devices through libinput, via a libseat session; rendering follows each
//!   screen's vblanks.
//!
//! # The modules
//!
//! - Protocols: `handlers/` (implementations of Smithay traits: surfaces,
//!   xdg-shell, layer-shell, seat, clipboard, locking, idle…), `dockapp.rs`
//!   (`waystep-dockapp-v1` protocol), `screencopy.rs` (screenshots),
//!   `toplevels.rs` (taskbars), `output_management.rs` (screen settings),
//!   `xwayland.rs` (X11 applications).
//! - Windows: `shell.rs` (frames, shade, miniaturization, click targets),
//!   `layout.rs` (usable area, placement, maximization), `workspace.rs`
//!   (virtual workspaces), `focus.rs` (focus target), `edges.rs` (edge
//!   snapping), `grabs/` (moving and resizing with the mouse).
//! - Window Maker interface: `dock.rs`, `rows.rs` (Clip and drawers),
//!   `appicons.rs`, `menu.rs`, `switcher.rs` (Alt-Tab), `hover.rs` (focus
//!   follows mouse, hot corners, balloons), `apps.rs` (`.desktop` files).
//! - Input and display: `input.rs` (keyboard, mouse), `binds.rs` (shortcuts),
//!   `cursor.rs` (Xcursor cursor), `render.rs` (elements to draw),
//!   `outputs.rs` (output rotation, resolution).
//! - Misc: `ipc.rs` (command channel, hot reload), `i18n.rs` (language).
//!
//! The other crates of the repository provide the KDL configuration
//! (`waystep_config`), the software rendering of decorations and text
//! (`waystep_render`, with tiny-skia), translations, the GTK4 preferences and
//! the dock-apps.
//!
//! # Rust notions met here
//!
//! - `mod x;` declares a module: its code is in `x.rs` (or `x/mod.rs`). An
//!   item is visible outside its module only if it is marked `pub`.
//! - `Result<T, E>` and `Option<T>` replace exceptions and null pointers;
//!   the `?` operator immediately returns the error (or `None`) to the
//!   caller.
//! - `match` compares a value against patterns; the compiler checks that
//!   every case is covered.
//! - Closures `|x| …` are anonymous functions; `move` makes them take
//!   ownership of the captured variables.

// Crate-level attribute: allows `if let` whose pattern cannot fail, which
// the compiler would otherwise flag with a warning.
#![allow(irrefutable_let_patterns)]

// Declaration of the crate's modules (one file or folder each). Without
// `pub`, they stay private to the compositor crate.
mod appicons;
mod apps;
mod attributes;
mod binds;
mod cursor;
mod dock;
mod dockapp;
mod edges;
mod environment;
mod focus;
mod grabs;
mod handlers;
mod hover;
mod i18n;
mod input;
mod ipc;
mod keymove;
mod layout;
mod menu;
mod output_management;
mod outputs;
mod pipemenu;
mod render;
mod rows;
mod screencopy;
mod session;
mod shell;
mod state;
mod switcher;
mod toplevels;
mod udev;
mod winit;
mod workspace;
mod workspaces_edit;
mod xwayland;

// `use` brings names into scope; `pub use` re-exports them, so that other
// modules can write `crate::Waystep` instead of `crate::state::Waystep`.
use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
pub use state::Waystep;
use waystep_config::Config;

/// Event loop data: the compositor state itself (some Smithay modules, such
/// as ext-idle-notify, require it).
///
/// `type` creates an alias: `CalloopData` and `Waystep` are the same type.
/// The name only reminds that this is what every calloop loop handler
/// receives.
pub type CalloopData = Waystep;

/// Text of `--help`. A `&str` constant is a string baked into the
/// executable; the `\` at the end of the first line removes the leading
/// newline.
const USAGE: &str = "\
Usage: waystep [OPTIONS]

Options:
      --backend <winit|tty>  Nested (window) or full screen on a console.
                             Default: winit if a graphical session exists
                             (WAYLAND_DISPLAY or DISPLAY), tty otherwise.
  -c, --command <PROG>   Run PROG at startup instead of the terminal and autostart
      --config <FILE>    Use this KDL configuration file
      --check-config     Check the configuration and exit

  waystep msg <command>  Send a command to the running session
                         (reload, config-path, version, toggle-lock num|caps|scroll,
                         dock-image FILE: the dock as a PNG file)
  waystep import-wmaker  Import Window Maker settings (see --help there)
  waystep export-wmaker  Export the settings as Window Maker files
  -h, --help             Show this help
  -V, --version          Show the version";

/// Chosen backend: a window inside an existing session (`Winit`) or a screen
/// driven directly from a console (`Tty`).
///
/// `#[derive(…)]` asks the compiler to write trait implementations itself:
/// copying (`Clone`, `Copy`), comparison (`PartialEq`, `Eq`, needed for
/// `backend == Backend::Tty`) and debug printing (`Debug`, used by
/// `?backend` in the logs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Backend {
    Winit,
    Tty,
}

/// Command-line options, once parsed. An `Option<T>` is `None` when the
/// option was not given.
struct Cli {
    backend: Option<Backend>,
    command: Option<String>,
    config: Option<std::path::PathBuf>,
    check_config: bool,
}

/// Reads the program arguments (except the `msg` and `import-wmaker`
/// subcommands, handled earlier in `main`). `--help` and `--version` print
/// their text and exit right away. An unknown or incomplete option yields an
/// `Err` holding the message to display.
fn parse_cli() -> Result<Cli, String> {
    // `let mut`: a variable is mutable only if declared so. `args` is an
    // iterator; `skip(1)` skips the program name and `args.next()` consumes
    // the next argument (an option's value).
    let mut cli = Cli {
        backend: None,
        command: None,
        config: None,
        check_config: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        // `ok_or` turns a `None` (missing value) into an error, which `?`
        // immediately returns to the caller.
        match arg.as_str() {
            "-c" | "--command" => {
                cli.command = Some(args.next().ok_or("--command expects a program")?);
            }
            "--config" => {
                cli.config = Some(args.next().ok_or("--config expects a path")?.into());
            }
            "--check-config" => cli.check_config = true,
            "--backend" => {
                cli.backend = Some(match args.next().as_deref() {
                    Some("winit") => Backend::Winit,
                    Some("tty") => Backend::Tty,
                    _ => return Err("--backend expects winit or tty".into()),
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
            other => return Err(format!("unknown option: {other}\n\n{USAGE}")),
        }
    }
    Ok(cli)
}

/// Launches a dock-app: a program shipped with Waystep is looked up first
/// next to the `waystep` executable (handy during development), then in the
/// PATH.
///
/// `&[String]` is a *borrowed slice*: the function reads the list without
/// taking ownership of it, the caller keeps it. Returns the PID, or `None`
/// if the command is empty or fails to start. Called at startup by
/// `launch_startup_programs` (`state.rs`).
pub fn spawn_dockapp(cmd: &[String]) -> Option<u32> {
    // Local path: only for a bare name (no `/`), and only if a file with
    // that name exists next to the executable. The
    // `then / flatten / and_then / filter` chain links steps that can each
    // yield `None`; the first `None` stops everything.
    let (prog, args) = cmd.split_first()?;
    let local = (!prog.contains('/'))
        .then(|| std::env::current_exe().ok())
        .flatten()
        .and_then(|exe| exe.parent().map(|d| d.join(prog)))
        // An executable file only: a build folder also holds
        // `waystep-clock.d` dependency lists.
        .filter(|p| waystep_config::dockapps::runnable_in(&p.to_string_lossy(), &[]))
        // The folder next to the executable is only trusted when the
        // user owns it and nobody else can write to it (same rule as for
        // the `PATH` promotion, see `environment::safe_for_path`).
        .filter(|p| crate::environment::safe_for_path(p.parent().unwrap_or(p)));
    let mut full = vec![local.map_or_else(|| prog.clone(), |p| p.to_string_lossy().into_owned())];
    full.extend(args.iter().cloned());
    spawn(&full)
}

/// Launches a command (program then arguments) without waiting for it to
/// finish. Returns the PID of the launched process.
///
/// The compositor must never block: we never call `wait()` inside the event
/// loop. A separate thread waits for the process to end; the `move || …`
/// closure transfers ownership of `child` to it, so `child` can no longer be
/// used here afterwards.
pub fn spawn(cmd: &[String]) -> Option<u32> {
    let (prog, args) = cmd.split_first()?;
    match std::process::Command::new(prog).args(args).spawn() {
        // Reap the process when it ends so that no zombie is left behind.
        Ok(mut child) => {
            let pid = child.id();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            // Event for the sound daemon (wssound) and any other
            // subscriber of the event stream.
            crate::ipc::emit("app-start");
            Some(pid)
        }
        Err(err) => {
            tracing::warn!(%prog, %err, "cannot launch");
            None
        }
    }
}

const IMPORT_USAGE: &str = "\
usage: waystep import-wmaker [--dry-run] [--config FILE] [DIRECTORY]

Imports the Window Maker settings (DIRECTORY, by default ~/GNUstep/Defaults:
WindowMaker, WMRootMenu, WMState) into waystep.kdl and state.kdl. The
existing configuration is first copied to waystep.kdl.before-import.
--dry-run shows the result without writing anything.";

const EXPORT_USAGE: &str = "\
usage: waystep export-wmaker [--dry-run] [--config FILE] [DIRECTORY]\n\nWrites Waystep's settings in Window Maker format into DIRECTORY (by\ndefault ~/GNUstep/Defaults): WMState (dock, dock-apps, workspaces, Clip)\nand WMWindowAttributes (per-application attributes). Existing files\nare merged: what Waystep does not manage (per-application icons, dock\ntiles and settings) is kept, and deletions made in Waystep are not\nexported; a \".before-export\" copy is kept before merging. --dry-run\nshows the result without writing anything.";

/// `waystep export-wmaker`: the reverse of `import_wmaker` — writes
/// Waystep's settings as Window Maker files (`WMState`,
/// `WMWindowAttributes`) into a GNUstep folder, so a Window Maker session
/// can pick them up, and so the round trip (import, export, import) can be
/// checked by hand.
///
/// Same options as the import: `--dry-run`/`-n` shows the texts without
/// writing, `--config`/`-C` chooses the configuration file, the positional
/// argument is the destination folder (by default `~/GNUstep/Defaults`).
fn export_wmaker(args: &[String]) -> Result<(), String> {
    use waystep_config::{wmaker, wmexport, Config, State};
    let (mut dry_run, mut config, mut dir) = (false, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" | "-n" => dry_run = true,
            "--config" | "-C" => {
                config = Some(std::path::PathBuf::from(it.next().ok_or(EXPORT_USAGE)?))
            }
            "-h" | "--help" => {
                println!("{EXPORT_USAGE}");
                return Ok(());
            }
            d if !d.starts_with('-') && dir.is_none() => dir = Some(std::path::PathBuf::from(d)),
            _ => return Err(EXPORT_USAGE.into()),
        }
    }
    let dir = dir
        .or_else(wmaker::defaults_dir)
        .ok_or("GNUstep directory not found (HOME not set)")?;
    let path = config
        .or_else(Config::user_path)
        .ok_or("configuration path not found")?;
    // Reading of Waystep's settings: the configuration, then the state
    // (which takes precedence for the dock). A missing configuration file
    // gives the default one: exporting a fresh installation is allowed.
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            waystep_config::DEFAULT_CONFIG.to_owned()
        }
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    let cfg = Config::parse(&text).map_err(|e| e.to_string())?;
    let state = State::load(&State::path_for(&path)).map_err(|e| e.to_string())?;
    // Everything is built in memory first: the report and the dry-run
    // show the result before anything is written.
    let export = wmexport::build(&cfg, &state);
    print!("{}", export.report());
    if dry_run {
        println!(
            "--- {} ---\n{}",
            dir.join("WMState").display(),
            export.wm_state
        );
        println!(
            "--- {} ---\n{}",
            dir.join("WMWindowAttributes").display(),
            export.wm_window_attributes
        );
        return Ok(());
    }
    // Backup of the Window Maker files being replaced, then writing.
    for name in ["WMState", "WMWindowAttributes"] {
        let existing = dir.join(name);
        if existing.exists() {
            let backup = existing.with_extension("before-export");
            std::fs::copy(&existing, &backup).map_err(|e| format!("backup copy: {e}"))?;
            println!("backup: {}", backup.display());
        }
    }
    let files = wmexport::write(&dir, &export).map_err(|e| e.to_string())?;
    for f in files {
        println!("written: {}", f.display());
    }
    Ok(())
}

/// `waystep import-wmaker`: reads the GNUstep settings and writes them into
/// Waystep's configuration (and `state.kdl` for the dock).
///
/// `reload` is `true` when the import is requested by hand: a running
/// session is then asked to re-read its configuration through the command
/// channel. On first launch (`first_launch_import`), no session exists yet,
/// hence `false`. `Result<(), String>`: nothing to return on success, a
/// message on failure.
fn import_wmaker(args: &[String], reload: bool) -> Result<(), String> {
    // Step 1: read the options. The `d if …` pattern is a *guard*: the
    // first argument that does not start with `-` is the folder.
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
    // Step 2: GNUstep folder (by default ~/GNUstep/Defaults) and reading of
    // the Window Maker settings. `map_err` converts the library's error into
    // a `String` so that `?` can propagate it.
    let dir = dir
        .or_else(wmaker::defaults_dir)
        .ok_or("GNUstep directory not found (HOME not set)")?;
    if !wmaker::present(&dir) {
        return Err(format!(
            "no Window Maker settings in {} (WindowMaker, WMRootMenu, WMState)",
            dir.display()
        ));
    }
    let import = wmaker::import(&dir).map_err(|e| e.to_string())?;
    // Step 3: apply to Waystep's files, in memory only. `ConfigEditor` edits
    // the existing KDL text (keeping its comments); `State` holds
    // `state.kdl` (dock, dock-apps).
    let path = config
        .or_else(Config::user_path)
        .ok_or("configuration path not found")?;
    let mut editor = ConfigEditor::open(&path).map_err(|e| e.to_string())?;
    let state_path = State::path_for(&path);
    let mut state = State::load(&state_path).map_err(|e| e.to_string())?;
    import
        .apply(&mut editor, &mut state)
        .map_err(|e| e.to_string())?;
    // Step 4: report, then either display (`--dry-run`), or back up the old
    // configuration and write both files.
    print!("{}", import.report());
    if dry_run {
        println!("\n--- {} ---\n{}", path.display(), editor.text());
        println!("--- {} ---\n{}", state_path.display(), state.to_kdl());
        return Ok(());
    }
    if path.exists() {
        let backup = path.with_extension("kdl.before-import");
        std::fs::copy(&path, &backup).map_err(|e| format!("backup copy: {e}"))?;
        println!("backup: {}", backup.display());
    }
    editor.save().map_err(|e| e.to_string())?;
    state.save(&state_path).map_err(|e| e.to_string())?;
    println!(
        "written: {}\nwritten: {}",
        path.display(),
        state_path.display()
    );
    // Running session: it re-reads the configuration.
    if reload && ipc::send("reload").is_ok_and(|r| r.starts_with("ok")) {
        println!("applied to the running session");
    }
    Ok(())
}

/// No Waystep configuration but Window Maker settings present: automatic
/// import, only once (the written configuration prevents it afterwards). A
/// failure does not prevent startup: it is only reported.
fn first_launch_import() {
    // `let … else`: if the pattern does not match (one of the two paths is
    // unknown), the `else` block must leave the function.
    use waystep_config::wmaker;
    let (Some(config), Some(dir)) = (Config::user_path(), wmaker::defaults_dir()) else {
        return;
    };
    if config.exists() || !wmaker::present(&dir) {
        return;
    }
    match import_wmaker(&[dir.to_string_lossy().into_owned()], false) {
        Ok(()) => eprintln!(
            "waystep: Window Maker settings imported from {}",
            dir.display()
        ),
        Err(err) => eprintln!("waystep: cannot import the Window Maker settings: {err}"),
    }
}

/// Entry point. Sequence: session-less subcommands, options, logging,
/// configuration, `Waystep` state, backend, startup programs, then the event
/// loop until shutdown (`loop_signal.stop()`).
///
/// `Box<dyn std::error::Error>`: "any error type", allocated on the heap.
/// This allows using `?` on errors of different types (calloop, Wayland,
/// winit) in the same function.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Step 1: subcommands that do not start a compositor.
    // `waystep msg reload`: command channel client.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("msg") {
        let command = args[1..].join(" ");
        if command.is_empty() {
            eprintln!(
                "usage: waystep msg reload|config-path|version|toggle-lock LOCK|dock-image FILE"
            );
            std::process::exit(2);
        }
        match ipc::send(&command) {
            Ok(reply) if reply.starts_with("ok") => {
                println!("{}", reply.trim_start_matches("ok").trim_start());
                return Ok(());
            }
            Ok(reply) => {
                eprintln!("{}", reply.trim_start_matches("error").trim_start());
                std::process::exit(1);
            }
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }
    // `waystep import-wmaker`: import of Window Maker settings.
    if args.first().map(String::as_str) == Some("import-wmaker") {
        match import_wmaker(&args[1..], true) {
            Ok(()) => return Ok(()),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }
    // `waystep export-wmaker`: export of Waystep's settings as Window
    // Maker files.
    if args.first().map(String::as_str) == Some("export-wmaker") {
        match export_wmaker(&args[1..]) {
            Ok(()) => return Ok(()),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }
    // Step 2: compositor options, then logging. `tracing` writes the log
    // messages; their level is set by the `RUST_LOG` environment variable
    // (otherwise, default setting).
    let cli = match parse_cli() {
        Ok(cli) => cli,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };

    // Logs go to stderr, so that `waystep 2> waystep.log` captures them;
    // colors only when stderr is a terminal, so that the file stays plain.
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let logs = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(ansi);
    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        logs.with_env_filter(env_filter).init();
    } else {
        logs.init();
    }

    // First launch by a former Window Maker user: their settings are
    // imported (their GNUstep files stay untouched).
    if cli.config.is_none() && !cli.check_config {
        first_launch_import();
    }

    // Step 3: KDL configuration. With `--check-config`, we stop at the
    // verdict. Otherwise, an invalid configuration does not block the
    // session: we start with the default values.
    let loaded = match &cli.config {
        Some(path) => Config::load_from(path),
        None => Config::load(),
    };

    if cli.check_config {
        return match loaded {
            Ok(_) => {
                println!("configuration valid");
                Ok(())
            }
            Err(err) => {
                eprintln!("invalid configuration: {err}");
                std::process::exit(1);
            }
        };
    }

    let config = loaded.unwrap_or_else(|err| {
        tracing::error!(%err, "invalid configuration, defaults used");
        Config::default()
    });
    i18n::apply(&config);

    // The Wayland socket is created in `XDG_RUNTIME_DIR` (a per-user folder
    // provided by the session manager): without it, no client could
    // connect.
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!("waystep: XDG_RUNTIME_DIR is not set (open a session through logind or seatd)");
        std::process::exit(1);
    }
    // `waystep-prefs` and the dock-apps of the same build, even when run
    // from a build folder that is not in the PATH.
    environment::add_own_folder_to_path();

    // Step 4: event loop, `Display` object (the Wayland server itself, which
    // keeps the list of clients and their objects) and central state.
    // `'static` is a *lifetime*: the sources registered in the loop hold no
    // temporary reference and may live as long as the program.
    let mut event_loop: EventLoop<'static, CalloopData> = EventLoop::try_new()?;

    let display: Display<Waystep> = Display::new()?;
    // Room for the events of a client that does not read its socket for a
    // while (see `CLIENT_BUFFER_SIZE`).
    display
        .handle()
        .set_default_max_buffer_size(state::CLIENT_BUFFER_SIZE);
    let mut data = Waystep::new(&mut event_loop, display, config);

    // Step 5: choose and initialize the backend. Without `--backend`, the
    // presence of WAYLAND_DISPLAY or DISPLAY signals an already open
    // graphical session: we show up in a window there. Each backend creates
    // its outputs (screens) and registers its own sources in the loop.
    let backend = cli.backend.unwrap_or_else(|| {
        let nested =
            std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
        if nested {
            Backend::Winit
        } else {
            Backend::Tty
        }
    });
    tracing::info!(?backend, "starting");
    match backend {
        Backend::Winit => crate::winit::init_winit(&mut event_loop, &mut data)?,
        Backend::Tty => {
            if let Err(err) = crate::udev::init_udev(&mut event_loop, &mut data) {
                eprintln!("waystep: {err}");
                std::process::exit(1);
            }
        }
    }

    // Step 6: persistent state (dock, `state.kdl`), command channel, then
    // XWayland. Startup programs wait for XWayland to be ready (`xwayland.rs`
    // launches them then, at the latest after 5 s), so that `DISPLAY` is set
    // in their environment; without XWayland, they start right away.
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
            tracing::info!("Xwayland not found: no X11 applications");
        }
        data.launch_startup_programs();
    }

    // Step 7: main loop. `run` waits for a source to be ready, calls its
    // handler, then the closure below after each iteration: work to do once
    // events are processed (console switch, taskbars, screen settings
    // clients, cleanup of the space and popups in TTY mode). It returns when
    // a handler calls `loop_signal.stop()`.
    event_loop.run(None, &mut data, move |data| {
        crate::udev::after_dispatch(data);
        data.refresh_toplevels();
        data.output_management_refresh();
        if backend == Backend::Tty {
            data.space.refresh();
            data.popups.cleanup();
        }
        // Events meant for clients leave without waiting for the next frame.
        let _ = data.display_handle.flush_clients();
    })?;

    // Step 8: end of session, the sound of shutdown, then the command
    // channel socket is removed.
    crate::ipc::emit("shutdown");
    if let Some(path) = data.ipc_path.take() {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}
