// SPDX-License-Identifier: GPL-3.0-or-later
//! Contact sheet of every dock-app on fake data:
//! `cargo run -p waystep-dockapps --example gallery -- <directory>` writes
//! `dockapps-1x.png` and `dockapps-2x.png`.
//!
//! # Role
//!
//! A Cargo *example* (`examples/` directory) is a small program compiled on
//! demand, outside the library and the installed binaries. This one is used
//! to check at a glance the rendering of every dock-app, at 1× and at 2×,
//! without a Wayland compositor: their `draw` methods (or `draw_at`, which
//! takes a fixed instant) are called directly on in-memory images, then the
//! tiles are assembled into a PNG contact sheet.
//!
//! To get filled graphs and stable values, the program builds a fake
//! `/proc` and a fake `/sys` in a temporary directory (same principle as
//! the tests, see `Sys::at`), then simulates one minute of samples by
//! rewriting the files between two `tick`s. The dock-apps that depend on the
//! network or on audio hardware (weather, volume, mail, frequency) are
//! created with a `preset` constructor that fixes their values.
//!
//! # Rust notions met here
//!
//! - `unwrap()` everywhere: in a development tool, an error should stop
//!   the program with a message, with no finer handling.
//! - The `shot` closure receives another closure as `&mut dyn FnMut(...)`:
//!   `dyn` denotes a trait used behind a reference (dynamic dispatch),
//!   which makes it possible to pass closures of different types to the
//!   same parameter.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::NaiveDate;
use waystep_dockapp::{
    tiny_skia::{Color, Pixmap, PixmapPaint, Transform},
    widgets::INNER,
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
    leds::{CnsLock, LedSet},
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
    tray::{draw_tray, row_layout, IconPix, TrayHost, TrayIcon, TrayStatus},
    tz::Tz,
    volumes::{CustomVol, Vmgr},
    wave::Wave,
    weather::{Report, Weather},
    Lang,
};
use waystep_render::{tile, Theme, TileContent};

/// Writes a file of the fake system, creating its parent directories.
fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// `/proc/stat` for 8 cores after `step` samples of an oscillating load.
///
/// Each sample adds 100 ticks per core, a busy share of which follows a
/// sine wave, shifted and more or less wide depending on the core: the
/// per-core gauges and the graph thus show varied levels. The counters are
/// recomputed from zero on each call, which keeps the function
/// stateless.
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

/// Fake `/proc/<pid>/stat`: state, `utime` (field 14), `stime` (15) and
/// `rss` (24) at the right indexes.
fn pid_stat(comm: &str, utime: u64, stime: u64, rss_pages: u64) -> String {
    let mut fields: Vec<String> = vec!["0".into(); 22];
    fields[0] = "S".into();
    fields[11] = utime.to_string();
    fields[12] = stime.to_string();
    fields[21] = rss_pages.to_string();
    format!("999 ({comm}) {}\n", fields.join(" "))
}

/// Builds the fake system, feeds and draws every dock-app, and writes one
/// PNG contact sheet per scale.
fn main() {
    // Step 1: output directory (first argument, otherwise the current
    // directory), fake file system and fixed language.
    let out = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    let root = std::env::temp_dir().join(format!("waystep-gallery-{}", std::process::id()));
    let sys = Sys::at(&root);
    let lang = Lang::Fr;

    // Step 2: initial content of the fake `/proc` and fake `/sys`.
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

    // Step 3: simulate 60 one-second samples to fill the histories (CPU,
    // load, network, temperature). Network counters are accumulated by
    // hand, as the kernel would do.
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
    // Second CPU monitor, switched by a simulated click to the "one gauge
    // per core" view. `0x110` is the Linux code of the left button.
    let mut cores = Cpu::new(sys.clone());
    write(&root, "proc/stat", &stat(61));
    cores.tick();
    cores.on_click(0.0, 0.0, 0x110);

    // Step 4: dock-apps without history. A nonexistent `vide` directory
    // gives the "no battery" and "no sensor" variants.
    let mut mem = Memory::new(sys.clone());
    let mut disk = Disk::new(vec![PathBuf::from("/")], lang);
    let mut battery = BatteryApp::new(sys.clone(), lang);
    let mut no_battery = BatteryApp::new(Sys::at(root.join("empty")), lang);
    let mut no_temp = Temperature::new(Sys::at(root.join("empty")), lang);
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
    // System monitor and top: two process samples are needed to get a CPU
    // share, hence the two `tick`s separated by an update of the
    // counters.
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
    // Fixed rows rather than the defaults, whose fourth row is the local
    // time zone of the machine.
    let mut tz = Tz::new(
        [
            "UTC=UTC",
            "New York=America/New_York",
            "Tokyo=Asia/Tokyo",
            "Paris=Europe/Paris",
        ]
        .iter()
        .filter_map(|z| waystep_dockapps::tz::parse_zone(z))
        .collect(),
    );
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
            "A program is not fixed, it is rewritten.".into(),
            "Any sufficiently advanced technology is indistinguishable from magic.".into(),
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
    let mut gauge = Gauge::new(sys.clone(), None, None, 0.0, 4.0);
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
    let mut globe = Globe::centred_on((48.85, 2.35));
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
    // System tray: two dummy icons (a normal application,
    // one requesting attention), drawn from flat pixels.
    let flat_icon = |argb: [u8; 4]| IconPix {
        w: 1,
        h: 1,
        argb: argb.to_vec(),
    };
    let tray_icons = vec![
        TrayIcon {
            id: "org.example.mail/org/MailItem".into(),
            title: "Email".into(),
            status: TrayStatus::Active,
            tooltip: Some("3 unread".into()),
            icon: Some(flat_icon([255, 60, 120, 220])),
        },
        TrayIcon {
            id: "org.example.chat/org/ChatItem".into(),
            title: "Mail".into(),
            status: TrayStatus::NeedsAttention,
            tooltip: Some("new message".into()),
            icon: Some(flat_icon([255, 240, 170, 40])),
        },
    ];
    let tray_host = TrayHost::preset(tray_icons.clone(), lang);
    let mut tray_text = TextRenderer::new();
    // Keyboard lock LEDs (cnslock): Num and Caps on, Scroll off.
    let mut cnslock = CnsLock::preset(
        LedSet {
            num: true,
            caps: true,
            scroll: false,
        },
        lang,
    );
    let mut cnslock_empty = CnsLock::disconnected(lang);
    for key in [
        waystep_dockapps::calc::Button::D(1),
        waystep_dockapps::calc::Button::D(2),
        waystep_dockapps::calc::Button::Plus,
    ] {
        calc.press(key);
    }

    // Step 5: clocks, dates, Moon and Sun are drawn at a fixed instant, so
    // that the sheet is identical from one run to the next.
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

    // Step 6: for each scale, draw every dock-app into a tile of the default
    // theme (the same background as in the dock), then assemble the tiles
    // into an 8-column sheet and save it as PNG.
    let theme = Theme::default();
    let mut text = TextRenderer::new();
    for scale in [1.0, 2.0] {
        let size = (64.0 * scale) as u32;
        let mut tiles: Vec<Pixmap> = Vec::new();
        // `shot` draws the content into a transparent image, lays it over an
        // empty tile and stores the result in `tiles`. It captures `tiles`,
        // `text` and `theme` by borrow; as long as it exists, those variables
        // cannot be used elsewhere, hence the assembly after the last
        // call.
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
        shot(&mut |p| tz.draw_at(p, scale, moment.and_utc()));
        shot(&mut |p| puzzle.draw(p, scale));
        shot(&mut |p| calc.draw(p, scale));
        shot(&mut |p| fire.draw(p, scale));
        shot(&mut |p| fishtime.draw_at(p, scale, moment));
        shot(&mut |p| fortune.draw(p, scale));
        shot(&mut |p| bubble.draw(p, scale));
        shot(&mut |p| cnslock.draw(p, scale));
        shot(&mut |p| cnslock_empty.draw(p, scale));
        shot(&mut |p| wave.draw(p, scale));
        shot(&mut |p| life.draw(p, scale));
        shot(&mut |p| matrix.draw(p, scale));
        shot(&mut |p| gauge.draw(p, scale));
        shot(&mut |p| netmon.draw(p, scale));
        shot(&mut |p| calclock.draw_at(p, scale, moment));
        shot(&mut |p| smpmon.draw(p, scale));
        shot(&mut |p| globe.draw_at(p, scale, moment.and_utc()));
        shot(&mut |p| mounts.draw(p, scale));
        shot(&mut |p| vmgr.draw(p, scale));
        shot(&mut |p| {
            let icons = tray_host.icons();
            let cells = row_layout(icons.iter().filter(|i| i.visible()).count(), INNER, 18.0);
            draw_tray(p, scale, &mut tray_text, icons, &cells, lang.no_tray());
        });

        // Lay the tiles out on a grid with a `gap` margin around each one,
        // over a neutral background.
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
    // Clean up the fake system; an error here has no consequence
    // (`let _ =` explicitly ignores the result).
    let _ = std::fs::remove_dir_all(&root);
}
