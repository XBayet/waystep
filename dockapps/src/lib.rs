// SPDX-License-Identifier: GPL-3.0-or-later
//! Dock-apps natives de Waystep.
//!
//! Réécritures en Rust des dock-apps les plus utiles de Window Maker
//! (<https://www.dockapps.net/>), dessinées en vectoriel pour rester nettes
//! de 1× à 3×. Chaque binaire `waystep-*` de ce crate en lance une.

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
pub mod tz;
pub mod volumes;
pub mod wave;
pub mod weather;

pub use i18n::Lang;

/// Point d'entrée commun des binaires `waystep-*` : affiche l'aide sur
/// `--help`, sinon construit la dock-app à partir de ses arguments et de la
/// langue, puis la fait tourner jusqu'à ce que Waystep la retire.
pub fn launch<A: waystep_dockapp::DockApp + 'static>(
    name: &str,
    about: &str,
    usage: &str,
    build: impl FnOnce(&[String], Lang) -> A,
) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{name} : {about}\nUsage : {usage}");
        return;
    }
    if let Err(err) = waystep_dockapp::run(build(&args, Lang::from_env())) {
        eprintln!("{name} : {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::sync::atomic::{AtomicU64, Ordering};

    use waystep_dockapp::{tiny_skia::Pixmap, DockApp};

    use crate::sources::Sys;

    /// Scales testés : entier, fractionnaire, HiDPI.
    pub const SCALES: [f64; 3] = [1.0, 1.5, 2.0];

    /// Compteur de fixtures : deux tests parallèles ne doivent jamais
    /// partager le même dossier, même sous le même nom.
    static FIXTURE_N: AtomicU64 = AtomicU64::new(0);

    /// Arborescence `/proc` et `/sys` factice dans un dossier temporaire.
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

    /// Dessine une dock-app dans une tuile de 64 pt au scale donné.
    pub fn render(app: &mut impl DockApp, scale: f64) -> Pixmap {
        let px = (64.0 * scale).round() as u32;
        let mut p = Pixmap::new(px, px).unwrap();
        app.draw(&mut p, scale);
        p
    }

    pub fn rgb(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let c = p.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    }
}
