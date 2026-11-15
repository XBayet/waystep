// SPDX-License-Identifier: GPL-3.0-or-later
//! Planche de toutes les dock-apps sur des données factices :
//! `cargo run -p waystep-dockapps --example gallery -- <dossier>` écrit
//! `dockapps-1x.png` et `dockapps-2x.png`.
//!
//! # Rôle
//!
//! Un *exemple* Cargo (dossier `examples/`) est un petit programme compilé à
//! la demande, hors de la bibliothèque et des binaires installés. Celui-ci
//! sert à vérifier d'un coup d'œil le rendu de toutes les dock-apps, à 1× et
//! à 2×, sans compositeur Wayland : on appelle directement leurs méthodes
//! `draw` (ou `draw_at`, qui prend un instant fixé) dans des images en
//! mémoire, puis on assemble les tuiles en une planche PNG.
//!
//! Pour obtenir des graphes remplis et des valeurs stables, le programme
//! fabrique un faux `/proc` et un faux `/sys` dans un dossier temporaire
//! (même principe que les tests, voir `Sys::at`), puis simule une minute de
//! relevés en réécrivant les fichiers entre deux `tick`. Les dock-apps qui
//! dépendent du réseau ou du matériel audio (météo, volume, messagerie,
//! fréquence) sont créées avec un constructeur `preset` qui fixe leurs
//! valeurs.
//!
//! # Notions Rust rencontrées ici
//!
//! - `unwrap()` partout : dans un outil de développement, une erreur doit
//!   arrêter le programme avec un message, sans gestion plus fine.
//! - Fermeture `shot` qui reçoit une autre fermeture `&mut dyn FnMut(...)` :
//!   `dyn` désigne un trait manipulé derrière une référence (répartition
//!   dynamique), ce qui permet de passer des fermetures de types différents
//!   au même paramètre.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::NaiveDate;
use waystep_dockapp::{
    tiny_skia::{Color, Pixmap, PixmapPaint, Transform},
    DockApp, TextRenderer,
};
use waystep_dockapps::{
    binclock::BinClock,
    bubble::Bubble,
    calc::Calc,
    calclock::CalClock,
    cpufreq::{CpuFreq, Freqs},
    fire::Fire,
    fishtime::FishTime,
    fortune::Fortune,
    gauge::Gauge,
    globe::Globe,
    life::Life,
    mail::{Mail, MailCounts},
    matrix::Matrix,
    mixer::{Mixer, Volume},
    monitors::{BatteryApp, Cpu, Disk, Load, Memory, Net, Temperature},
    moon::MoonApp,
    mounts::{Mounts, Volume as MountVolume},
    netmon::{NetMon, State},
    puzzle::Puzzle,
    smpmon::SmpMon,
    sources::Sys,
    sun::{Place, SunApp},
    sysmon::SysMon,
    time::{Clock, Date},
    timer::Timer,
    top::Top,
    tz::Tz,
    volumes::{CustomVol, Vmgr},
    wave::Wave,
    weather::{Report, Weather},
    Lang,
};
use waystep_render::{tile, Theme, TileContent};

/// Écrit un fichier du faux système, en créant ses dossiers parents.
fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// `/proc/stat` pour 8 cœurs après `step` relevés d'une charge qui ondule.
///
/// Chaque relevé ajoute 100 ticks par cœur, dont une part occupée qui suit
/// une sinusoïde, décalée et plus ou moins ample selon le cœur : les jauges
/// par cœur et le graphe montrent ainsi des niveaux variés. Les compteurs
/// sont recalculés depuis zéro à chaque appel, ce qui garde la fonction sans
/// état.
fn stat(step: u64) -> String {
    let mut busy = [0u64; 8];
    for s in 0..=step {
        for (core, b) in busy.iter_mut().enumerate() {
            let wave =
                ((s as f64 / 6.0 + core as f64).sin() * 0.5 + 0.5) * (0.25 + core as f64 * 0.09);
            *b += (wave * 100.0) as u64;
        }
    }
    let total = (step + 1) * 100;
    let line = |name: &str, busy: u64, total: u64| {
        format!("{name} {busy} 0 0 {} 0 0 0 0 0 0\n", total - busy)
    };
    let mut out = line("cpu ", busy.iter().sum(), total * 8);
    for (i, b) in busy.iter().enumerate() {
        out += &line(&format!("cpu{i}"), *b, total);
    }
    out
}

/// `/proc/<pid>/stat` factice : état, `utime` (champ 14), `stime` (15) et
/// `rss` (24) aux bons indices.
fn pid_stat(comm: &str, utime: u64, stime: u64, rss_pages: u64) -> String {
    let mut fields: Vec<String> = vec!["0".into(); 22];
    fields[0] = "S".into();
    fields[11] = utime.to_string();
    fields[12] = stime.to_string();
    fields[21] = rss_pages.to_string();
    format!("999 ({comm}) {}\n", fields.join(" "))
}

fn main() {
    // Étape 1 : dossier de sortie (premier argument, sinon le dossier
    // courant), faux système de fichiers et langue fixée.
    let out = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    let root = std::env::temp_dir().join(format!("waystep-gallery-{}", std::process::id()));
    let sys = Sys::at(&root);
    let lang = Lang::Fr;

    // Étape 2 : contenu initial du faux `/proc` et du faux `/sys`.
    write(&root, "proc/stat", &stat(0));
    write(&root, "proc/loadavg", "0.40 0.90 0.70 2/345 1\n");
    write(&root, "proc/meminfo", "MemTotal: 32000000 kB\nMemAvailable: 11800000 kB\nSwapTotal: 8000000 kB\nSwapFree: 7040000 kB\n");
    write(
        &root,
        "proc/net/dev",
        "h\nh\n  lo: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\nenp5s0: 0 1 0 0 0 0 0 0 0 1 0 0 0 0 0 0\n",
    );
    write(&root, "sys/class/power_supply/BAT0/type", "Battery\n");
    write(&root, "sys/class/power_supply/BAT0/capacity", "64\n");
    write(&root, "sys/class/power_supply/BAT0/status", "Charging\n");
    write(&root, "sys/class/hwmon/hwmon0/name", "k10temp\n");
    write(&root, "sys/class/hwmon/hwmon0/temp1_label", "Tctl\n");
    write(&root, "sys/class/hwmon/hwmon0/temp1_input", "45000\n");
    write(&root, "proc/uptime", "189735.24 712304.55\n");
    write(
        &root,
        "proc/net/wireless",
        "Inter-|   Receive  |  Transmit\n face |0000 0000 0000 0000 0000 0000\n wlan0: 0000   55.  -48.  -256.      0      0      0      0      0      0\n",
    );

    // Étape 3 : simuler 60 relevés d'une seconde pour remplir les
    // historiques (processeur, charge, réseau, température). Les compteurs
    // réseau sont cumulés à la main, comme le ferait le noyau.
    let mut cpu = Cpu::new(sys.clone());
    let mut load = Load::new(sys.clone());
    let mut net = Net::new(sys.clone(), None, lang);
    let mut temp = Temperature::new(sys.clone(), lang);
    let (mut rx, mut tx) = (0u64, 0u64);
    for step in 1..=60u64 {
        let wave = (step as f64 / 7.0).sin() * 0.5 + 0.5;
        write(&root, "proc/stat", &stat(step));
        cpu.tick();
        write(
            &root,
            "proc/loadavg",
            &format!("{:.2} 0.90 0.70 2/345 1\n", 0.4 + wave * 2.6),
        );
        load.tick();
        rx += (wave * 2_400_000.0) as u64 + 30_000;
        tx += ((1.0 - wave) * 300_000.0) as u64 + 8_000;
        write(&root, "proc/net/dev", &format!("h\nh\n  lo: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\nenp5s0: {rx} 1 0 0 0 0 0 0 {tx} 1 0 0 0 0 0 0\n"));
        net.update(1.0);
        write(
            &root,
            "sys/class/hwmon/hwmon0/temp1_input",
            &format!("{}\n", 45_000 + (wave * 33_000.0) as u64),
        );
        temp.tick();
    }
    // Deuxième moniteur processeur, basculé par un clic simulé en vue
    // « une jauge par cœur ». `0x110` est le code Linux du bouton gauche.
    let mut cores = Cpu::new(sys.clone());
    write(&root, "proc/stat", &stat(61));
    cores.tick();
    cores.on_click(0.0, 0.0, 0x110);

    // Étape 4 : dock-apps sans historique. Un dossier `vide` inexistant
    // donne les variantes « sans batterie » et « sans sonde ».
    let mut mem = Memory::new(sys.clone());
    let mut disk = Disk::new(vec![PathBuf::from("/")], lang);
    let mut battery = BatteryApp::new(sys.clone(), lang);
    let mut no_battery = BatteryApp::new(Sys::at(root.join("vide")), lang);
    let mut no_temp = Temperature::new(Sys::at(root.join("vide")), lang);
    let mut moon = MoonApp::new();
    let mut sun = SunApp::new(Place::default());
    let mut mixer = Mixer::preset(Volume {
        percent: 64,
        muted: false,
    });
    let mut weather = Weather::preset(
        Report {
            temp: 12.4,
            code: 61,
            max: 14.2,
            min: 6.8,
        },
        "Paris",
    );
    // Moniteur système et top : il faut deux relevés de processus pour
    // obtenir une part de processeur, d'où les deux `tick` séparés par une
    // mise à jour des compteurs.
    let mut sysmon = SysMon::new(sys.clone());
    sysmon.tick();
    write(
        &root,
        "proc/1234/stat",
        &pid_stat("firefox", 1_200, 300, 1_450_000),
    );
    write(
        &root,
        "proc/1235/stat",
        &pid_stat("waystep", 400, 150, 900_000),
    );
    let mut top = Top::new(sys.clone());
    top.tick();
    write(&root, "proc/stat", &stat(62));
    write(
        &root,
        "proc/1234/stat",
        &pid_stat("firefox", 2_400, 600, 1_450_000),
    );
    write(
        &root,
        "proc/1235/stat",
        &pid_stat("waystep", 440, 160, 900_000),
    );
    top.tick();
    let mut timer = Timer::countdown(Duration::from_secs(300));
    let mut mail = Mail::preset(MailCounts {
        unread: 3,
        total: 12,
    });
    let mut cpufreq = CpuFreq::preset(Freqs {
        cur: 3_650_000,
        min: 2_200_000,
        max: 4_600_000,
    });
    let mut tz = Tz::new(waystep_dockapps::tz::default_zones());
    let mut puzzle =
        Puzzle::from_grid([7, 4, 11, 2, 1, 9, 14, 8, 5, 13, 3, 6, 12, 10, 15, 0]).unwrap();
    let mut calc = Calc::new();
    let mut fire = Fire::new();
    for _ in 0..30 {
        fire.tick();
    }
    let mut fishtime = FishTime::new();
    let mut fortune = Fortune::preset(
        vec![
            "Un programme ne se corrige pas, il se réécrit.".into(),
            "Toute technologie suffisamment avancée se confond avec la magie.".into(),
        ],
        lang,
    );
    let mut bubble = Bubble::new(sys.clone());
    for _ in 0..8 {
        bubble.tick();
    }
    let mut wave = Wave::new(sys.clone(), None);
    for _ in 0..20 {
        wave.tick();
    }
    let mut life = Life::new();
    for _ in 0..12 {
        life.tick();
    }
    let mut matrix = Matrix::new();
    for _ in 0..20 {
        matrix.tick();
    }
    let mut gauge = Gauge::new(sys.clone(), None, 0.0, 4.0);
    let mut netmon = NetMon::preset(vec![
        State::Up,
        State::Up,
        State::Down,
        State::Up,
        State::Unknown,
        State::Up,
    ]);
    let mut calclock = CalClock::new(lang);
    let mut smpmon = SmpMon::new(sys.clone());
    for _ in 0..2 {
        smpmon.tick();
    }
    let mut globe = Globe::new();
    let mut mounts = Mounts::preset(
        vec![
            MountVolume {
                device: "/dev/sda1".into(),
                target: "/".into(),
                fstype: "ext4".into(),
            },
            MountVolume {
                device: "/dev/sda2".into(),
                target: "/home".into(),
                fstype: "btrfs".into(),
            },
            MountVolume {
                device: "/dev/sdb1".into(),
                target: String::new(),
                fstype: String::new(),
            },
        ],
        vec![Some(0.62), Some(0.91), None],
    );
    let mut vmgr = Vmgr::preset(
        vec![MountVolume {
            device: "/dev/sda1".into(),
            target: "/".into(),
            fstype: "ext4".into(),
        }],
        vec![
            CustomVol {
                name: "nas".into(),
                target: "//serveur/partage".into(),
            },
            CustomVol {
                name: "sauvegardes".into(),
                target: "/mnt/backup".into(),
            },
        ],
        vec![("/", 0.62)],
    );
    for key in [
        waystep_dockapps::calc::Button::D(1),
        waystep_dockapps::calc::Button::D(2),
        waystep_dockapps::calc::Button::Plus,
    ] {
        calc.press(key);
    }

    // Étape 5 : horloges, dates, Lune et Soleil sont dessinés à un instant
    // fixe, pour que la planche soit identique d'une exécution à l'autre.
    let moment = NaiveDate::from_ymd_opt(2026, 11, 5)
        .unwrap()
        .and_hms_opt(10, 8, 37)
        .unwrap();
    let mut digital = Clock::new(false, lang);
    let mut analog = Clock::new(true, lang);
    let mut binclock = BinClock::new(false);
    let mut binclock_rows = BinClock::new(true);
    let mut date = Date::new(lang);
    let mut month = Date::new(lang);
    month.month_view = true;

    // Étape 6 : pour chaque scale, dessiner chaque dock-app dans une tuile
    // du thème par défaut (le même fond que dans le dock), puis assembler
    // les tuiles en planche de 8 colonnes et l'enregistrer en PNG.
    let theme = Theme::default();
    let mut text = TextRenderer::new();
    for scale in [1.0, 2.0] {
        let size = (64.0 * scale) as u32;
        let mut tiles: Vec<Pixmap> = Vec::new();
        // `shot` dessine le contenu dans une image transparente, le pose sur
        // une tuile vide et range le résultat dans `tiles`. Elle capture
        // `tiles`, `text` et `theme` par emprunt ; tant qu'elle existe, ces
        // variables ne sont pas utilisables ailleurs, d'où l'assemblage après
        // le dernier appel.
        let mut shot = |draw: &mut dyn FnMut(&mut Pixmap)| {
            let mut content = Pixmap::new(size, size).unwrap();
            draw(&mut content);
            let mut t = tile(&theme, &mut text, scale, TileContent::Empty);
            t.draw_pixmap(
                0,
                0,
                content.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
            tiles.push(t);
        };
        shot(&mut |p| digital.draw_at(p, scale, moment));
        shot(&mut |p| analog.draw_at(p, scale, moment));
        shot(&mut |p| binclock.draw_at(p, scale, moment.time()));
        shot(&mut |p| binclock_rows.draw_at(p, scale, moment.time()));
        shot(&mut |p| date.draw_at(p, scale, moment.date()));
        shot(&mut |p| month.draw_at(p, scale, moment.date()));
        shot(&mut |p| cpu.draw(p, scale));
        shot(&mut |p| cores.draw(p, scale));
        shot(&mut |p| mem.draw(p, scale));
        shot(&mut |p| load.draw(p, scale));
        shot(&mut |p| disk.draw(p, scale));
        shot(&mut |p| net.draw(p, scale));
        shot(&mut |p| battery.draw(p, scale));
        shot(&mut |p| no_battery.draw(p, scale));
        shot(&mut |p| temp.draw(p, scale));
        shot(&mut |p| no_temp.draw(p, scale));
        shot(&mut |p| moon.draw_at(p, scale, moment));
        shot(&mut |p| sun.draw_at(p, scale, moment));
        shot(&mut |p| mixer.draw(p, scale));
        shot(&mut |p| weather.draw(p, scale));
        shot(&mut |p| sysmon.draw(p, scale));
        shot(&mut |p| top.draw(p, scale));
        shot(&mut |p| timer.draw_at(p, scale, Duration::from_secs(205)));
        shot(&mut |p| mail.draw(p, scale));
        shot(&mut |p| cpufreq.draw(p, scale));
        shot(&mut |p| tz.draw_at(p, scale, moment));
        shot(&mut |p| puzzle.draw(p, scale));
        shot(&mut |p| calc.draw(p, scale));
        shot(&mut |p| fire.draw(p, scale));
        shot(&mut |p| fishtime.draw_at(p, scale, moment));
        shot(&mut |p| fortune.draw(p, scale));
        shot(&mut |p| bubble.draw(p, scale));
        shot(&mut |p| wave.draw(p, scale));
        shot(&mut |p| life.draw(p, scale));
        shot(&mut |p| matrix.draw(p, scale));
        shot(&mut |p| gauge.draw(p, scale));
        shot(&mut |p| netmon.draw(p, scale));
        shot(&mut |p| calclock.draw_at(p, scale, moment));
        shot(&mut |p| smpmon.draw(p, scale));
        shot(&mut |p| globe.draw_at(p, scale, moment));
        shot(&mut |p| mounts.draw(p, scale));
        shot(&mut |p| vmgr.draw(p, scale));

        let per_row = 8;
        let rows = tiles.len().div_ceil(per_row) as u32;
        let gap = (6.0 * scale) as u32;
        let mut sheet = Pixmap::new(
            per_row as u32 * (size + gap) + gap,
            rows * (size + gap) + gap,
        )
        .unwrap();
        sheet.fill(Color::from_rgba8(84, 89, 110, 255));
        for (i, t) in tiles.iter().enumerate() {
            let (col, row) = ((i % per_row) as u32, (i / per_row) as u32);
            sheet.draw_pixmap(
                (gap + col * (size + gap)) as i32,
                (gap + row * (size + gap)) as i32,
                t.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        let path = out.join(format!("dockapps-{scale}x.png"));
        sheet.save_png(&path).unwrap();
        println!("{}", path.display());
    }
    // Nettoyage du faux système ; une erreur ici est sans conséquence
    // (`let _ =` ignore explicitement le résultat).
    let _ = std::fs::remove_dir_all(&root);
}
