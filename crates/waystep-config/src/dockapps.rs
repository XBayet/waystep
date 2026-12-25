// SPDX-License-Identifier: GPL-3.0-or-later
//! The dock-apps a user can add to the dock: Waystep's own (a catalog with
//! their description) and Window Maker's X11 dock-apps found installed.
//!
//! Shared by the compositor (the root menu's "Dock-apps" submenu, which
//! adds or removes one with a click) and `waystep-prefs` (Dock page), and
//! by the dock-apps themselves (`--help` prints their catalog line).
//!
//! The descriptions are English; the interfaces translate them through
//! `waystep_i18n::tr`, whose table has a row for each.

use std::path::{Path, PathBuf};

/// Waystep's dock-apps: command and description (lower-case start, ends
/// with a period: it follows "name: " in `--help`).
pub const NATIVE: &[(&str, &str)] = &[
    ("waystep-battery", "battery level and state."),
    ("waystep-binclock", "binary clock; a click switches between columns (one digit per column) and rows (pure binary)."),
    ("waystep-bubble", "memory and swap in a bottle, CPU activity bubbles, a duck on the surface."),
    ("waystep-calc", "four-operation calculator; a click on the display clears it."),
    ("waystep-calclock", "large framed analog dial, readable date below."),
    ("waystep-clock", "clock; a click switches between digits and hands."),
    ("waystep-cnslock", "state of the num lock, caps lock and scroll lock keys (three lamps), followed through Waystep's events; a left click on a lamp switches that lock."),
    ("waystep-cpu", "CPU usage; a click shows one gauge per core."),
    ("waystep-cpufreq", "current CPU frequency, minimum and maximum range."),
    ("waystep-date", "calendar page; a click shows the month grid."),
    ("waystep-disk", "disk usage; a click goes to the next mount point."),
    ("waystep-docker", "SNI notification area: application icons, in a horizontal row in registration order."),
    ("waystep-fire", "animated fire, no text nor external data."),
    ("waystep-fishtime", "analog clock surrounded by fish swimming behind the dial."),
    ("waystep-fortune", "sentences drawn from a classic fortune file; a left click shows another one."),
    ("waystep-gauge", "needle gauge of a value read from a file (load average by default)."),
    ("waystep-globe", "the Earth seen above the local time zone, continents lit by the Sun where it is day."),
    ("waystep-life", "Conway's game of life; left click restarts a random soup, right click pauses."),
    ("waystep-load", "load average over 1, 5 and 15 minutes."),
    ("waystep-mail", "unread messages of an mbox or a Maildir; a click checks the mailbox."),
    ("waystep-matrix", "digital rain of glyphs falling in columns; a click restarts the columns."),
    ("waystep-mem", "memory and swap used."),
    ("waystep-mixer", "system volume; left click to mute, right/middle click to adjust."),
    ("waystep-moon", "Moon phase; a click switches between illumination and age of the lunation."),
    ("waystep-mounts", "mounted volumes with their usage and partitions to mount; the tile unfolds on a left click, a right click on a volume mounts or unmounts it."),
    ("waystep-net", "network throughput; a click goes to the next interface."),
    ("waystep-netmon", "one row per host, its name beside a light: green when reachable, red otherwise (TCP connection); a click checks again."),
    ("waystep-puzzle", "shuffled 4×4 sliding puzzle, move count in the hole; a click on a tile next to the hole slides it, a right click starts a new game."),
    ("waystep-smpmon", "a vertical gauge per core, memory and swap at the bottom."),
    ("waystep-sun", "today's sunrise and sunset, on an arc of sky."),
    ("waystep-sysmon", "uptime, memory, swap, interrupts and load average."),
    ("waystep-temp", "CPU temperature."),
    ("waystep-timer", "stopwatch, or countdown with --minutes/--seconds; left click start/pause, right click reset."),
    ("waystep-top", "the three processes that use the most; a click switches CPU/memory."),
    ("waystep-tz", "time in up to four time zones, summer time included (UTC, New York, Tokyo and the local zone by default)."),
    ("waystep-volumes", "volume manager: double click to unfold the list (fill ratio per volume), right click to mount/unmount; custom volumes (network drive…) are managed with --add/--remove/--list."),
    ("waystep-wave", "Wi-Fi signal quality (graph and gauge); a click goes to the next interface."),
    ("waystep-weather", "today's weather (open-meteo); a click refreshes the readings."),
    ("waystep-wmsystemtray", "SNI notification area: application icons, in a vertical grid (two columns by default)."),
    ("waystep-wmsystray", "compact SNI notification area: every application icon, shrunk to fit in the tile."),
];

/// Window Maker dock-apps (X11, run through XWayland) recognized by name
/// when installed. A list rather than every `wm*` program: `wmctrl` or
/// `wmname` are not dock-apps.
pub const X11: &[&str] = &[
    "bubblemon",
    "wmCalClock",
    "wmMatrix",
    "wmMoonClock",
    "wmbattery",
    "wmbiff",
    "wmbutton",
    "wmcalc",
    "wmcalclock",
    "wmclock",
    "wmclockmon",
    "wmcpufreq",
    "wmcpuload",
    "wmcube",
    "wmdate",
    "wmdiskmon",
    "wmfire",
    "wmfishtime",
    "wmforecast",
    "wmfsm",
    "wmglobe",
    "wmgtemp",
    "wmix",
    "wmlife",
    "wmload",
    "wmmatrix",
    "wmmemload",
    "wmmixer",
    "wmmon",
    "wmmoonclock",
    "wmnd",
    "wmnet",
    "wmpuzzle",
    "wmshutdown",
    "wmsmpmon",
    "wmsun",
    "wmsysmon",
    "wmsystemtray",
    "wmsystray",
    "wmtime",
    "wmtimer",
    "wmtop",
    "wmtz",
    "wmwave",
    "wmweather",
    "wmweather+",
];

/// Programs named `waystep-…` that are not dock-apps.
const NOT_DOCKAPPS: &[&str] = &[
    "waystep-prefs",
    "waystep-testclient",
    "waystep-wssound",
    "waystep-session",
];

/// Description of a Waystep dock-app, from [`NATIVE`].
pub fn about(command: &str) -> Option<&'static str> {
    NATIVE.iter().find(|(c, _)| *c == command).map(|(_, a)| *a)
}

/// An installed dock-app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    /// Program name, as written in a `dockapp` line.
    pub command: String,
    /// Description from the catalog (English), for Waystep's own ones.
    pub about: Option<&'static str>,
    /// A Window Maker (X11) dock-app.
    pub x11: bool,
}

/// Dock-apps installed in `own` (the folder of the running Waystep
/// program, so that a build run from its folder offers its own dock-apps)
/// and in the `PATH`: Waystep's first (any executable `waystep-…` that is
/// not one of its other tools, so that third-party native dock-apps
/// appear too), then the X11 ones of [`X11`], each list sorted by name.
pub fn installed(own: Option<&Path>) -> Vec<Available> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = own
        .map(Path::to_path_buf)
        .into_iter()
        .chain(std::env::split_paths(&path))
        .collect();
    scan(&dirs)
}

/// Whether `path` is an executable file.
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Whether the dock-app `program` (first word of a `dockapp` line) can be
/// started the way the compositor starts it: an executable path, or a
/// bare name found in `own` (folder of the running Waystep program) or in
/// the `PATH`. A typo, or a build folder's `waystep-clock.d` dependency
/// list, gives `false`.
pub fn runnable(program: &str, own: Option<&Path>) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = own
        .map(Path::to_path_buf)
        .into_iter()
        .chain(std::env::split_paths(&path))
        .collect();
    runnable_in(program, &dirs)
}

/// [`runnable`] over the folders `dirs`.
pub fn runnable_in(program: &str, dirs: &[PathBuf]) -> bool {
    if program.is_empty() {
        return false;
    }
    if program.contains('/') {
        return executable(Path::new(program));
    }
    dirs.iter().any(|d| executable(&d.join(program)))
}

/// [`installed`] over the folders `dirs`.
pub fn scan(dirs: &[PathBuf]) -> Vec<Available> {
    let mut names: Vec<String> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        // Executable files only: a build folder also holds
        // `waystep-clock.d` dependency lists.
        .filter(|e| executable(&e.path()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            (n.starts_with("waystep-") && !n.contains('.') && !NOT_DOCKAPPS.contains(&n.as_str()))
                || X11.contains(&n.as_str())
        })
        .collect();
    names.sort();
    names.dedup();
    let (native, x11): (Vec<String>, Vec<String>) =
        names.into_iter().partition(|n| n.starts_with("waystep-"));
    native
        .into_iter()
        .map(|command| Available {
            about: about(&command),
            command,
            x11: false,
        })
        .chain(x11.into_iter().map(|command| Available {
            command,
            about: None,
            x11: true,
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_sorted_and_described() {
        let names: Vec<&str> = NATIVE.iter().map(|(c, _)| *c).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        for (c, a) in NATIVE {
            assert!(c.starts_with("waystep-"), "{c}");
            assert!(a.ends_with('.') && !a.is_empty(), "{c}");
        }
        assert_eq!(about("waystep-clock"), Some(NATIVE[5].1));
        assert_eq!(about("wmclock"), None);
    }

    #[test]
    fn finds_native_and_x11_executables() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("waystep-dockapps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = |name: &str, mode: u32| {
            let p = dir.join(name);
            std::fs::write(&p, b"").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        exe("waystep-clock", 0o755);
        exe("waystep-clock.d", 0o644);
        exe("waystep-prefs", 0o755);
        exe("waystep-thirdparty", 0o755);
        exe("waystep-notexec", 0o644);
        exe("wmclock", 0o755);
        exe("wmctrl", 0o755);
        let found = scan(&[dir.clone(), dir.clone()]);
        let names: Vec<(&str, bool, bool)> = found
            .iter()
            .map(|a| (a.command.as_str(), a.about.is_some(), a.x11))
            .collect();
        assert_eq!(
            names,
            [
                ("waystep-clock", true, false),
                ("waystep-thirdparty", false, false),
                ("wmclock", false, true),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_executable_dockapps_are_runnable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("waystep-runnable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, mode) in [("waystep-binclock", 0o755), ("waystep-binclock.d", 0o644)] {
            let p = dir.join(name);
            std::fs::write(&p, b"").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let dirs = [dir.clone()];
        assert!(runnable_in("waystep-binclock", &dirs));
        // The build folder's dependency list next to it is not a program.
        assert!(!runnable_in("waystep-binclock.d", &dirs));
        assert!(!runnable_in("waystep-nosuchapp", &dirs));
        assert!(!runnable_in("", &dirs));
        let full = dir.join("waystep-binclock");
        assert!(runnable_in(full.to_str().unwrap(), &[]));
        assert!(!runnable_in(
            dir.join("waystep-binclock.d").to_str().unwrap(),
            &[]
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
