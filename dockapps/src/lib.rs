// SPDX-License-Identifier: GPL-3.0-or-later
//! Waystep's native dock-apps.
//!
//! Rust rewrites of the most useful Window Maker dock-apps
//! (<https://www.dockapps.net/>), drawn as vector graphics so they stay sharp
//! from 1× to 3×. Each `waystep-*` binary of this crate launches one of them.
//!
//! # Place in the whole
//!
//! This file is the root of the library (the `waystep_dockapps` "crate").
//! It contains almost no logic: it declares the modules, re-exports
//! [`Lang`] and provides [`launch`], the function that every small program in
//! `src/bin/` calls. The real work is split as follows:
//!
//! - `sources` reads `/proc` and `/sys` (the raw measurements of the Linux kernel);
//! - `monitors`, `sysmon`, `top`, `cpufreq`… turn those measurements into
//!   drawn tiles;
//! - `i18n` picks the language of the labels;
//! - the `waystep-dockapp` crate (the SDK) handles everything Wayland:
//!   connection to the compositor, image buffers, scale, clicks.
//!
//! Wayland reminder: the *compositor* (here Waystep) displays the windows and
//! dispatches the events; each dock-app is a separate *client*, a
//! process that sends it images of its tile through a dedicated protocol
//! (`waystep-dockapp-v1`).
//!
//! # Rust notions met here
//!
//! - `pub mod x;` declares a module whose code lives in `src/x.rs`; `pub`
//!   makes it visible outside the crate (to the binaries, which are separate
//!   crates), `pub(crate)` restricts it to this crate.
//! - `pub use` re-exports a name so one can write
//!   `waystep_dockapps::Lang` instead of `waystep_dockapps::i18n::Lang`.
//! - Generics and traits in the signature of [`launch`].
//! - `#[cfg(test)]`: code compiled only for `cargo test`.

pub mod binclock;
pub mod bubble;
pub mod calc;
pub mod calclock;
pub mod cpufreq;
pub mod fire;
pub mod fishtime;
pub mod fortune;
pub mod gauge;
pub mod globe;
pub mod i18n;
pub mod leds;
pub mod life;
pub mod mail;
pub mod matrix;
pub mod mixer;
pub mod monitors;
pub mod moon;
pub mod mounts;
pub mod netmon;
pub mod puzzle;
pub mod smpmon;
pub mod sources;
pub mod sun;
pub mod sysmon;
pub mod time;
pub mod timer;
pub mod top;
pub mod tray;
pub mod tz;
pub mod volumes;
pub mod wave;
pub mod weather;

pub use i18n::Lang;

/// Common entry point of the `waystep-*` binaries: prints the help on
/// `--help`, otherwise builds the dock-app from its arguments and the
/// language, then runs it until Waystep removes it.
///
/// Parameters:
/// - `name`, `usage`: texts of the help (`--help`, with the description of
///   the catalog `waystep_config::dockapps::NATIVE`) and prefix of the
///   error messages;
/// - `build`: closure (anonymous function, written `|args, lang| …` at the
///   call site) that receives the command-line arguments and the
///   language, and returns the dock-app ready to run. Each binary thus only
///   has to say *how to build* its application; the rest is shared.
///
/// Rust notions in the signature:
/// - `<A: waystep_dockapp::DockApp + 'static>`: `launch` is *generic* over
///   the type `A` of the dock-app; the bound (the `DockApp` *trait*)
///   guarantees that `A` knows how to draw itself, react to clicks, etc. The
///   compiler generates one version of `launch` per concrete type, at no
///   run-time cost. `'static` means that `A` holds no borrowed reference with
///   a limited lifetime: it can live as long as the program.
/// - `&str`: *borrowed* string (read-only, no copy); the caller
///   remains its owner.
/// - `impl FnOnce(&[String], Lang) -> A`: "any closure callable once" with
///   these parameters. `FnOnce` is enough because the application is built
///   only once.
///
/// If the Wayland connection fails (no compositor, missing protocol), the
/// message is written to standard error and the process exits with
/// code 1.
pub fn launch<A: waystep_dockapp::DockApp + 'static>(
    name: &str,
    usage: &str,
    build: impl FnOnce(&[String], Lang) -> A,
) {
    // Step 1: get the arguments, without the program name (`skip(1)`).
    // `std::env::args()` is an iterator; `collect()` materializes it into a
    // vector (`Vec<String>`, a growable array of owned strings).
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Step 2: `--help`/`-h` anywhere prints the help and exits without
    // connecting to the compositor. `{name}` inside `println!` inserts the
    // variable of the same name (formatting macro).
    if args.iter().any(|a| a == "--help" || a == "-h") {
        // The description comes from the catalog shared with the
        // compositor and the preferences (`waystep_config::dockapps`).
        let about = waystep_config::dockapps::about(name).unwrap_or("dock-app.");
        println!("{name}: {about}\nUsage: {usage}\n       {name} --preview FILE  (one tile as a PNG file)");
        return;
    }
    // `--preview FILE`: one tile drawn into a PNG file, without the
    // compositor (`waystep_dockapp::preview`); the other arguments still
    // build the dock-app.
    if let Some(at) = args.iter().position(|a| a == "--preview") {
        let Some(path) = args.get(at + 1).map(std::path::PathBuf::from) else {
            eprintln!("{name}: --preview needs a file");
            std::process::exit(2);
        };
        args.drain(at..at + 2);
        if let Err(err) = waystep_dockapp::preview(build(&args, Lang::from_env()), &path) {
            eprintln!("{name}: {err}");
            std::process::exit(1);
        }
        return;
    }
    // Step 3: build the application then hand it to the SDK, which only
    // returns when it closes. `run` returns a `Result` (success `Ok` or
    // error `Err`); `if let Err(err) = …` handles only the error case.
    if let Err(err) = waystep_dockapp::run(build(&args, Lang::from_env())) {
        eprintln!("{name}: {err}");
        std::process::exit(1);
    }
}

/// Helpers shared by the tests of the various modules: fake `/proc`/`/sys`
/// tree and rendering of a tile into an in-memory image.
///
/// `#[cfg(test)]` excludes this module from the normal library; `pub(crate)`
/// makes it reachable from the tests of the crate's other files, but no
/// further.
#[cfg(test)]
pub(crate) mod testutil {
    use std::sync::atomic::{AtomicU64, Ordering};

    use waystep_dockapp::{tiny_skia::Pixmap, DockApp};

    use crate::sources::Sys;

    /// Tested scales: integer, fractional, HiDPI.
    pub const SCALES: [f64; 3] = [1.0, 1.5, 2.0];

    /// Fixture counter: two parallel tests must never share the same
    /// directory, even under the same name.
    static FIXTURE_N: AtomicU64 = AtomicU64::new(0);

    /// Fake `/proc` and `/sys` tree in a temporary directory.
    ///
    /// `files` maps relative paths (e.g. `proc/stat`) to their content.
    /// The directory is named after the test and the PID so that tests run in
    /// parallel do not step on each other; it is emptied first. The returned
    /// value, [`Sys`], is the same root that the dock-apps read: the tests
    /// therefore exercise the real reading code.
    /// `unwrap()` stops the test immediately if a write fails.
    pub fn fixture(name: &str, files: &[(&str, &str)]) -> Sys {
        let n = FIXTURE_N.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("waystep-sys-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (path, content) in files {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        Sys::at(root)
    }

    /// Draws a dock-app into a 64 pt tile at the given scale.
    ///
    /// Mirrors what the SDK does: an image `64 × scale` pixels on a side,
    /// then a call to `draw`. `&mut impl DockApp` accepts a mutable borrow of
    /// any type that implements the trait.
    pub fn render(app: &mut impl DockApp, scale: f64) -> Pixmap {
        let px = (64.0 * scale).round() as u32;
        let mut p = Pixmap::new(px, px).unwrap();
        app.draw(&mut p, scale);
        p
    }

    /// Color (red, green, blue) of pixel `(x, y)`, without alpha.
    pub fn rgb(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let c = p.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    }
}
