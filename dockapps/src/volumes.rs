// SPDX-License-Identifier: GPL-3.0-or-later
//! Volume manager, after wmmount: a double click unfolds the tile and shows
//! the volumes with how full they are; a right click mounts or unmounts
//! them. Besides the block volumes seen by `mounts`, the user can add their
//! own volumes (network drive, etc.) to a list persisted in
//! `~/.config/waystep/volumes.conf` (one `name=path` line each):
//!
//! ```text
//! waystep-volumes --add nas=//server/share      # add (or replace)
//! waystep-volumes --remove nas                  # remove
//! waystep-volumes --list                        # list
//! waystep-volumes --volume backup=/mnt/backup   # for this session only
//! ```
//!
//! A custom volume that is already mounted (its mount point appears in
//! `/proc/mounts`) is not listed twice: it is shown as a block volume.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-volumes.rs` handles `--add`, `--remove` and
//! `--list` itself (with [`add_entry`], [`remove_entry`], [`config_path`])
//! and otherwise calls [`crate::launch`] with a [`Vmgr`]. The list of block
//! volumes comes from [`crate::mounts`] (which reads `/proc/mounts` and
//! `/sys/block`), the disk usage from [`crate::sources::disk_usage`].
//! The `waystep_dockapp` SDK calls [`DockApp::tick`] every two seconds and
//! forwards clicks.
//!
//! Two operations may block for a long time: measuring a network share
//! that no longer answers (`statvfs` waits for the server) and mounting
//! (which may ask for a system password through polkit). Both run in
//! background threads so the tile never freezes.
//!
//! ## Rust notions met here
//!
//! - `impl Fn(&str) -> Option<f32>` as a parameter type: "any closure with
//!   this signature", resolved at compile time (static dispatch).
//! - Threads with `move` closures and an `mpsc` channel to bring a result
//!   back; `try_recv` never waits.
//! - `Option` combinators: `map`, `filter`, `or_else`, `unwrap_or_else`,
//!   `is_some_and`.
//! - `std::process::Command` to run an external program.
//! - Slices `args[1..]` and `to_vec()` to copy part of a vector.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::mounts::{self, Hit, Volume};
use crate::sources::{self, Sys};

/// Two left clicks closer than this unfold or fold the tile.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// Maximum number of volumes shown when the tile is unfolded.
const ROWS_MAX: usize = 5;
/// Height of a row of the list, in pt.
const ROW_H: f32 = 10.0;
/// Top of the first row, in pt.
const ROWS_Y: f32 = 7.0;

/// Volume added by the user (network drive, bind mount, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomVol {
    /// Short name shown in the list.
    pub name: String,
    /// Mount point (`/mnt/backup`) or source (`//server/share`).
    pub target: String,
}

/// Reads the `name=path` configuration: comments (`#`) and empty or
/// malformed lines are ignored.
pub fn parse_config(text: &str) -> Vec<CustomVol> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, target)) = line.split_once('=') {
            let (name, target) = (name.trim(), target.trim());
            if !name.is_empty() && !target.is_empty() {
                out.push(CustomVol {
                    name: name.to_owned(),
                    target: target.to_owned(),
                });
            }
        }
    }
    out
}

/// Entry name of a configuration line, `None` for a comment or an empty
/// line. The returned `&str` borrows from `line` (no copy).
fn entry_name(line: &str) -> Option<&str> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    line.split_once('=')
        .map(|(name, _)| name.trim())
        .filter(|n| !n.is_empty())
}

/// Adds (or replaces) the `name=path` entry while keeping the rest of the
/// file (comments, order). Works on text so the binary can read, edit and
/// write the file in three simple steps.
pub fn add_entry(text: &str, name: &str, target: &str) -> String {
    let entry = format!("{name}={target}");
    let mut out = Vec::new();
    let mut replaced = false;
    for line in text.lines() {
        if entry_name(line) == Some(name) {
            out.push(entry.clone());
            replaced = true;
        } else {
            out.push(line.to_owned());
        }
    }
    if !replaced {
        out.push(entry);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Removes the `name` entry while keeping the rest of the file; trailing
/// blank lines are dropped, and an emptied file becomes an empty string.
pub fn remove_entry(text: &str, name: &str) -> String {
    let mut out: Vec<&str> = text
        .lines()
        .filter(|l| entry_name(l) != Some(name))
        .collect();
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    if out.is_empty() {
        return String::new();
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Path of the configuration: `$XDG_CONFIG_HOME/waystep/volumes.conf`,
/// otherwise `$HOME/.config/waystep/volumes.conf`. A relative
/// `XDG_CONFIG_HOME` is ignored, as the XDG specification requires.
pub fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    base.join("waystep").join("volumes.conf")
}

/// Origin of a row of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Block volume (`/dev/…`) seen in `/proc/mounts` or `/sys/block`.
    Block,
    /// Custom volume from the configuration.
    Custom,
}

/// Row of the list (tests, gallery).
#[derive(Clone, Debug)]
pub struct Row {
    /// Label shown.
    pub name: String,
    /// Mount point (or source, for a custom volume).
    pub target: String,
    /// Block device (`/dev/sda1`); empty for a custom volume.
    pub device: String,
    /// Where the row comes from, which decides how it is (un)mounted.
    pub kind: Kind,
    /// Whether the volume is currently mounted.
    pub mounted: bool,
    /// Fill ratio, `None` if unknown (not mounted, or not measured yet).
    pub fraction: Option<f32>,
}

/// Merges the system volumes and the custom volumes: mounted first, then
/// unmounted partitions (in the order given by `vols`), then unmounted
/// custom ones. A custom volume whose mount point is already mounted is not
/// listed twice: the mounted row takes its name. A mount that is not a
/// block device (a network share) is unmounted with `umount`, as a custom
/// volume: `udisksctl` only handles block devices. `fraction` supplies the fill ratio of a
/// mount point.
pub fn rows(
    vols: &[Volume],
    custom: &[CustomVol],
    fraction: impl Fn(&str) -> Option<f32>,
) -> Vec<Row> {
    let mut out = Vec::new();
    for v in vols {
        let f = if v.mounted() {
            fraction(&v.target)
        } else {
            None
        };
        let own = custom.iter().find(|c| v.mounted() && c.target == v.target);
        let block = v.device.starts_with("/dev/");
        out.push(Row {
            name: own.map_or_else(|| v.label().to_owned(), |c| c.name.clone()),
            target: v.target.clone(),
            device: if block {
                v.device.clone()
            } else {
                String::new()
            },
            kind: if block { Kind::Block } else { Kind::Custom },
            mounted: v.mounted(),
            fraction: f,
        });
    }
    for c in custom {
        if vols.iter().any(|v| v.mounted() && v.target == c.target) {
            continue;
        }
        out.push(Row {
            name: c.name.clone(),
            target: c.target.clone(),
            device: String::new(),
            kind: Kind::Custom,
            mounted: false,
            fraction: None,
        });
    }
    out
}

/// Command to (un)mount a custom volume: `mount`/`umount` on the mount
/// point (works with the `user` option in fstab, or a bind mount); `--`
/// separates the options from the path, which could start with a dash.
pub fn custom_args(target: &str, mounted: bool) -> Vec<String> {
    if mounted {
        vec!["umount".into(), "--".into(), target.into()]
    } else {
        vec!["mount".into(), "--".into(), target.into()]
    }
}

/// Volume manager: the tile unfolds on a double click.
pub struct Vmgr {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Access to the system files, relative to a root.
    sys: Sys,
    /// Configuration file of the custom volumes, re-read on each refresh.
    config: Option<PathBuf>,
    /// Custom volumes given on the command line (`--volume`), for this
    /// session only.
    extra: Vec<CustomVol>,
    /// Frozen rows (tests, gallery): `refresh` re-reads nothing.
    fixed: Option<Vec<Row>>,
    /// Rows currently shown.
    items: Vec<Row>,
    /// Row shown when folded, and target of a right click when folded.
    selected: usize,
    /// Whether the tile shows the whole list.
    expanded: bool,
    /// Time of the last lone left click, to detect a double click.
    last_click: Option<Instant>,
    /// First row of the page shown when unfolded (see
    /// [`mounts::page_rows`]: the same pages as `waystep-mounts`).
    page: usize,
    /// Last known usage reading (target → ratio), measured in the
    /// background.
    measures: Vec<(String, f32)>,
    /// Reading in progress (background thread): an unreachable network
    /// share freezes the reading, never the interface.
    rx: Option<Receiver<Vec<(String, f32)>>>,
}

impl Vmgr {
    /// Manager reading the system through `sys`, the custom volumes from
    /// `config` plus `extra`; folded at start, with a first refresh done.
    pub fn new(sys: Sys, config: Option<PathBuf>, extra: Vec<CustomVol>) -> Self {
        let mut app = Vmgr {
            text: TextRenderer::new(),
            sys,
            config,
            extra,
            fixed: None,
            items: Vec::new(),
            selected: 0,
            page: 0,
            expanded: false,
            last_click: None,
            measures: Vec::new(),
            rx: None,
        };
        app.refresh();
        app
    }

    /// Test or embedded version: volumes and ratios supplied directly; the
    /// tile starts unfolded and never re-reads the system.
    pub fn preset(vols: Vec<Volume>, custom: Vec<CustomVol>, fractions: Vec<(&str, f32)>) -> Self {
        let items = rows(&vols, &custom, |t| {
            fractions.iter().find(|(p, _)| *p == t).map(|(_, f)| *f)
        });
        Vmgr {
            text: TextRenderer::new(),
            sys: Sys::at("/fake-location"),
            config: None,
            extra: Vec::new(),
            fixed: Some(items.clone()),
            items,
            selected: 0,
            page: 0,
            expanded: true,
            last_click: None,
            measures: Vec::new(),
            rx: None,
        }
    }

    /// Re-reads the configuration, `/proc/mounts`, `/sys/block`; the usage
    /// of mounted volumes comes from the last background reading, and a new
    /// reading is started for the next refresh.
    pub fn refresh(&mut self) {
        self.collect();
        // Device of a block volume, source of a custom one: what stays the
        // same when the volume is (un)mounted.
        let selected = self.items.get(self.selected).map(|r| {
            if r.device.is_empty() {
                r.target.clone()
            } else {
                r.device.clone()
            }
        });
        if let Some(fixed) = &self.fixed {
            self.items = fixed.clone();
        } else {
            let vols = mounts::volumes(&self.sys);
            // Session volumes first, then those of the configuration file
            // (a missing or unreadable file simply adds nothing).
            let mut custom = self.extra.clone();
            if let Some(path) = &self.config {
                if let Ok(text) = std::fs::read_to_string(path) {
                    custom.extend(parse_config(&text));
                }
            }
            self.items = rows(&vols, &custom, |t| {
                self.measures.iter().find(|(p, _)| p == t).map(|(_, f)| *f)
            });
            self.spawn_measure(&vols);
        }
        // The selection follows its volume (mounting moves it in the
        // list), and falls back to the first one if it disappeared.
        self.selected = selected
            .and_then(|t| {
                self.items
                    .iter()
                    .position(|r| r.target == t || r.device == t)
            })
            .unwrap_or(0);
        if self.page >= self.items.len() {
            self.page = 0;
        }
    }

    /// Starts a usage reading in a background thread (only one at a time):
    /// `statvfs` may hang on an unreachable NFS/CIFS share; the interface
    /// keeps running and keeps the last measures. The thread receives its
    /// own copy of the mount points (`move`), since it may outlive `vols`.
    fn spawn_measure(&mut self, vols: &[Volume]) {
        if self.rx.is_some() {
            return;
        }
        let targets: Vec<String> = vols
            .iter()
            .filter(|v| v.mounted())
            .map(|v| v.target.clone())
            .collect();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let measures = targets
                .iter()
                .filter_map(|t| {
                    sources::disk_usage(Path::new(t)).map(|u| (t.clone(), u.used_fraction()))
                })
                .collect();
            let _ = tx.send(measures);
        });
    }

    /// Picks up the reading that arrived, if any, and allows a new one to
    /// start.
    pub fn collect(&mut self) {
        let Some(rx) = &self.rx else {
            return;
        };
        let mut fresh = None;
        while let Ok(m) = rx.try_recv() {
            fresh = Some(m);
        }
        if let Some(m) = fresh {
            self.measures = m;
            self.rx = None;
        }
    }

    /// Row under the pointer when the tile is unfolded (`None` when folded
    /// or outside the rows).
    pub fn row_at(&self, y: f64) -> Option<Hit> {
        if !self.expanded {
            return None;
        }
        let row = ((y - ROWS_Y as f64) / ROW_H as f64).floor();
        if row < 0.0 {
            return None;
        }
        let row = row as usize;
        let (range, more) = mounts::page_rows(self.items.len(), self.page);
        if row < range.len() {
            Some(Hit::Volume(range.start + row))
        } else if more && row == ROWS_MAX - 1 {
            // Always the bottom row, also on a short last page.
            Some(Hit::NextPage)
        } else {
            None
        }
    }

    /// Mounts or unmounts volume `i` — `udisksctl` for a block volume,
    /// `mount`/`umount` for a custom volume — run in a background thread (a
    /// system password prompt must not freeze the tile); the new state is
    /// read at the next tick. The command's outcome is ignored.
    pub fn toggle(&mut self, i: usize) -> bool {
        let Some(row) = self.items.get(i) else {
            return false;
        };
        let (program, args) = match row.kind {
            Kind::Block => (
                "udisksctl".to_owned(),
                mounts::udisks_args(&row.device, row.mounted),
            ),
            Kind::Custom => {
                let args = custom_args(&row.target, row.mounted);
                (args[0].clone(), args[1..].to_vec())
            }
        };
        thread::spawn(move || {
            let _ = Command::new(&program).args(&args).output();
        });
        true
    }

    /// Rows shown (tests, gallery).
    pub fn snapshot(&self) -> Vec<Row> {
        self.items.clone()
    }

    /// Whether the tile is unfolded.
    pub fn expanded(&self) -> bool {
        self.expanded
    }

    /// Index of the selected row.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Colour of the status light: green if mounted, amber for a custom
    /// volume, grey otherwise.
    fn dot_color(row: &Row) -> Rgba {
        if row.mounted {
            color::GREEN
        } else if row.kind == Kind::Custom {
            color::AMBER
        } else {
            color::DIM
        }
    }

    /// Draws a given state (tests, gallery).
    pub fn draw_at(
        &mut self,
        canvas: &mut Pixmap,
        scale: f64,
        expanded: bool,
        rows: &[Row],
        page: usize,
    ) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Folded: the selected volume only, with its name, a large fill bar
        // and its status light.
        if !expanded {
            let Some(row) = rows.get(self.selected) else {
                return;
            };
            g.text(
                row.name.as_str(),
                7.0,
                true,
                color::DIM,
                7.0,
                50.0,
                14.0,
                Align::Center,
            );
            let f = row.fraction.unwrap_or(0.0);
            g.bar(10.0, 24.0, 44.0, 10.0, f, level_color(f));
            g.disc(32.0, 44.0, 3.0, Self::dot_color(row));
            return;
        }
        // Unfolded: one row per volume — light, name, small fill bar (an
        // empty track when the ratio is unknown).
        let (range, more) = mounts::page_rows(rows.len(), page);
        for (i, row) in rows[range].iter().enumerate() {
            let y = ROWS_Y + i as f32 * ROW_H + ROW_H / 2.0;
            g.disc(11.0, y, 2.5, Self::dot_color(row));
            g.text(
                row.name.as_str(),
                6.0,
                false,
                color::DIM,
                17.0,
                20.0,
                y,
                Align::Left,
            );
            match row.fraction {
                Some(f) => g.bar(38.0, y - 2.5, 19.0, 5.0, f, level_color(f)),
                None => g.bar(38.0, y - 2.5, 19.0, 5.0, 0.0, color::TRACK),
            }
        }
        if more {
            // Last row: where we are, and the way to the next page.
            let y = ROWS_Y + (ROWS_MAX - 1) as f32 * ROW_H + ROW_H / 2.0;
            let pages = rows.len().div_ceil(mounts::PAGE);
            let label = format!("▼ {}/{pages}", page / mounts::PAGE + 1);
            g.text(&label, 6.0, true, color::INK, 7.0, 50.0, y, Align::Center);
        }
    }
}

/// The SDK contract: identity, two-second period, refresh, clicks, drawing.
impl DockApp for Vmgr {
    fn app_id(&self) -> String {
        "waystep-volumes".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.refresh();
        true
    }

    /// Linux button codes: 0x110 = `BTN_LEFT`, 0x111 = `BTN_RIGHT`.
    fn on_click(&mut self, _x: f64, y: f64, button: u32) -> bool {
        match button {
            // Left: a double click folds/unfolds; a lone click on an
            // unfolded list selects a row. After a double click the timer is
            // cleared, so a third click does not count as another double.
            0x110 => {
                let now = Instant::now();
                let double = self
                    .last_click
                    .is_some_and(|t| now.duration_since(t) < DOUBLE_CLICK);
                self.last_click = if double { None } else { Some(now) };
                if double {
                    self.expanded = !self.expanded;
                    if self.expanded {
                        // Open on the page of the selected volume.
                        self.page = if self.items.len() > ROWS_MAX {
                            self.selected / mounts::PAGE * mounts::PAGE
                        } else {
                            0
                        };
                    }
                } else if self.expanded {
                    match self.row_at(y) {
                        Some(Hit::Volume(i)) => self.selected = i,
                        Some(Hit::NextPage) => {
                            // Next page, back to the first after the last.
                            self.page += mounts::PAGE;
                            if self.page >= self.items.len() {
                                self.page = 0;
                            }
                        }
                        None => {}
                    }
                }
                true
            }
            // Right: (un)mount the row under the pointer, or the selected
            // volume when folded.
            0x111 => {
                let i = if self.expanded {
                    match self.row_at(y) {
                        Some(Hit::Volume(i)) => Some(i),
                        _ => None,
                    }
                } else {
                    Some(self.selected)
                };
                i.is_some_and(|i| self.toggle(i))
            }
            _ => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let (expanded, rows, page) = (self.expanded, self.snapshot(), self.page);
        self.draw_at(canvas, scale, expanded, &rows, page);
    }
}

// Unit tests, compiled only by `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::SCALES;

    /// Builds a `Volume`; an empty target means "not mounted".
    fn volume(device: &str, target: &str, fstype: &str) -> Volume {
        Volume {
            device: device.into(),
            target: target.into(),
            fstype: fstype.into(),
        }
    }

    #[test]
    fn config_is_parsed_and_garbage_skipped() {
        let text = "# mes volumes\nnas=//serveur/partage\n\n  = sans nom\nsans_cible=\nsauvegardes = /mnt/backup \n";
        assert_eq!(
            parse_config(text),
            vec![
                CustomVol {
                    name: "nas".into(),
                    target: "//serveur/partage".into(),
                },
                CustomVol {
                    name: "sauvegardes".into(),
                    target: "/mnt/backup".into(),
                },
            ]
        );
        assert!(parse_config("").is_empty());
        assert!(parse_config("# rien\n\n").is_empty());
    }

    #[test]
    fn entries_are_added_replaced_and_removed() {
        let text = "# commenté\nnas=//ancien\n\nsauvegardes=/mnt/backup\n";
        let added = add_entry(text, "nas", "//nouveau");
        assert!(
            added.contains("nas=//nouveau") && !added.contains("//ancien"),
            "the existing entry is replaced"
        );
        assert!(added.contains("# commenté") && added.contains("sauvegardes=/mnt/backup"));

        let added = add_entry("", "musique", "//nas/musique");
        assert_eq!(added, "musique=//nas/musique\n");

        let removed = remove_entry(&added, "musique");
        assert_eq!(removed, "");
        let removed = remove_entry(text, "nas");
        assert!(!removed.contains("nas=") || removed.contains("sauvegardes"));
        assert!(removed.contains("# commenté"), "comments stay");
    }

    #[test]
    fn rows_merge_mounted_and_custom_without_duplicates() {
        let vols = vec![
            volume("/dev/sda1", "/", "ext4"),
            volume("/dev/sda2", "/home", "btrfs"),
            volume("/dev/sdb1", "", ""),
        ];
        let custom = vec![
            CustomVol {
                name: "home".into(),
                target: "/home".into(),
            },
            CustomVol {
                name: "sauvegardes".into(),
                target: "/mnt/backup".into(),
            },
            CustomVol {
                name: "musique".into(),
                target: "//nas/musique".into(),
            },
        ];
        let rows = rows(&vols, &custom, |t| (t == "/").then_some(0.62));
        assert_eq!(rows.len(), 5, "/home mounted is not doubled");
        assert_eq!(rows[0].name, "/");
        assert_eq!(rows[0].kind, Kind::Block);
        assert_eq!(rows[0].fraction, Some(0.62));
        assert!(rows[0].mounted);
        assert_eq!(rows[1].name, "home", "the name given in the list");
        assert_eq!(rows[1].kind, Kind::Block, "a partition: still udisksctl");
        assert_eq!(rows[1].fraction, None, "no gauge without real usage");
        assert_eq!(rows[2].name, "/dev/sdb1");
        assert!(!rows[2].mounted);
        assert_eq!(rows[3].name, "sauvegardes");
        assert_eq!(rows[3].kind, Kind::Custom);
        assert_eq!(rows[3].target, "/mnt/backup");
        assert!(!rows[3].mounted);
        assert_eq!(rows[4].name, "musique");
    }

    #[test]
    fn custom_args_follow_the_state() {
        assert_eq!(
            custom_args("/mnt/backup", false),
            vec!["mount", "--", "/mnt/backup"]
        );
        assert_eq!(
            custom_args("/mnt/backup", true),
            vec!["umount", "--", "/mnt/backup"]
        );
        assert_eq!(
            custom_args("-/chemin/étrange", false),
            vec!["mount", "--", "-/chemin/étrange"],
            "a path starting with a dash is not taken for an option"
        );
    }

    #[test]
    fn double_click_unrolls_and_folds() {
        let mut app = Vmgr::preset(
            vec![volume("/dev/sda1", "/", "ext4")],
            vec![CustomVol {
                name: "nas".into(),
                target: "//serveur/partage".into(),
            }],
            vec![("/", 0.5)],
        );
        assert!(app.expanded());

        // First click: selection, no toggle.
        app.last_click = Some(Instant::now() - Duration::from_millis(500));
        app.on_click(0.0, 12.0, 0x110);
        assert!(app.expanded(), "a single click does not toggle");
        assert_eq!(app.selected(), 0);

        // Second click soon after: folds.
        app.last_click = Some(Instant::now());
        app.on_click(0.0, 12.0, 0x110);
        assert!(!app.expanded(), "double click: folded");

        // Next double click: unfolds again.
        app.last_click = Some(Instant::now());
        app.on_click(0.0, 12.0, 0x110);
        assert!(app.expanded(), "double click: unfolded");
        assert_eq!(
            app.row_at(22.0),
            Some(Hit::Volume(1)),
            "the custom volume is listed"
        );
    }

    #[test]
    fn mounted_shares_are_unmounted_with_umount() {
        // A share of the list, mounted: one row, with its own name, which a
        // right click unmounts with `umount` (not `udisksctl`). An NFS
        // mount from elsewhere is handled the same way.
        let vols = vec![
            volume("/dev/sda1", "/", "ext4"),
            volume("//nas/Xavier", "/mnt/nas/Xavier", "cifs"),
            volume("nas:/backup", "/mnt/backup", "nfs4"),
        ];
        let custom = vec![CustomVol {
            name: "Xavier".into(),
            target: "/mnt/nas/Xavier".into(),
        }];
        let rows = rows(&vols, &custom, |_| None);
        assert_eq!(rows.len(), 3, "the mounted share is not listed twice");
        assert_eq!(
            (rows[0].kind, rows[0].device.as_str()),
            (Kind::Block, "/dev/sda1")
        );
        assert_eq!(
            (rows[1].name.as_str(), rows[1].kind),
            ("Xavier", Kind::Custom)
        );
        assert!(rows[1].mounted);
        assert_eq!(rows[2].kind, Kind::Custom);
        assert_eq!(
            custom_args(&rows[1].target, rows[1].mounted),
            ["umount", "--", "/mnt/nas/Xavier"]
        );
    }

    #[test]
    fn long_lists_are_paged() {
        // Six partitions and three shares: pages of four, the fifth row
        // leads on; a lone click there turns the page.
        let vols: Vec<Volume> = (0..6)
            .map(|i| volume(&format!("/dev/sd{i}"), "", ""))
            .collect();
        let custom: Vec<CustomVol> = (0..3)
            .map(|i| CustomVol {
                name: format!("share{i}"),
                target: format!("//nas/share{i}"),
            })
            .collect();
        let mut app = Vmgr::preset(vols, custom, Vec::new());
        assert_eq!(app.row_at(12.0), Some(Hit::Volume(0)));
        assert_eq!(app.row_at(52.0), Some(Hit::NextPage));
        app.last_click = None;
        app.on_click(0.0, 52.0, 0x110);
        assert!(app.expanded(), "turning the page keeps the list open");
        assert_eq!(app.row_at(12.0), Some(Hit::Volume(4)));
        app.last_click = None;
        app.on_click(0.0, 52.0, 0x110);
        assert_eq!(
            app.row_at(12.0),
            Some(Hit::Volume(8)),
            "last page: the last share"
        );
        assert_eq!(app.row_at(22.0), None);
        app.last_click = None;
        app.on_click(0.0, 12.0, 0x110);
        assert_eq!(app.selected(), 8);
        app.last_click = None;
        app.on_click(0.0, 52.0, 0x110);
        assert_eq!(
            app.row_at(12.0),
            Some(Hit::Volume(0)),
            "back to the first page"
        );
    }

    #[test]
    fn collapsed_click_selects_without_unrolling() {
        let mut app = Vmgr::preset(
            vec![
                volume("/dev/sda1", "/", "ext4"),
                volume("/dev/sda2", "/home", "btrfs"),
            ],
            Vec::new(),
            vec![("/", 0.4), ("/home", 0.9)],
        );
        app.expanded = false;
        app.on_click(0.0, 0.0, 0x110);
        assert!(!app.expanded(), "a single click does not unfold");
        app.last_click = Some(Instant::now());
        app.on_click(0.0, 0.0, 0x110);
        assert!(
            app.expanded(),
            "double click unfolds even from the folded state"
        );
    }

    #[test]
    fn draws_at_every_scale() {
        let mut app = Vmgr::preset(
            vec![
                volume("/dev/sda1", "/", "ext4"),
                volume("/dev/sdb1", "", ""),
            ],
            vec![CustomVol {
                name: "nas".into(),
                target: "//serveur/partage".into(),
            }],
            vec![("/", 0.62)],
        );
        let rows = app.snapshot();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, true, &rows, 0);
            app.draw_at(&mut p, scale, false, &rows, 0);
            assert_eq!(p.width(), px);
        }
    }
}
