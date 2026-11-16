// SPDX-License-Identifier: GPL-3.0-or-later
//! Volumes, after wmmount: the tile unrolls into a list of volumes —
//! mounted partitions with their usage, partitions present but not
//! mounted — and a right click on a volume mounts or unmounts it through
//! `udisksctl` (without privileges).
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-mounts.rs` calls [`crate::launch`] with a
//! [`Mounts`]. This module also serves as a library for
//! [`crate::volumes`], which reuses [`volumes`], [`Volume`] and
//! [`udisks_args`] and adds user-defined volumes on top.
//!
//! Where the data comes from (all Linux kernel interfaces, read through
//! [`Sys`] so tests can supply fake files):
//! - `/proc/mounts`: one line per mounted file system (device, mount point,
//!   type, options), with special characters escaped in octal;
//! - `/sys/block/<disk>/<partition>/dev`: the partitions the kernel knows,
//!   mounted or not;
//! - `/sys/block/dm-*/slaves`: the devices hidden behind device-mapper
//!   volumes (LUKS encryption, LVM).
//!
//! Mounting goes through `udisksctl`, the command-line client of the
//! udisks daemon, which lets a desktop user mount removable disks without
//! root (polkit may ask for a password). Both the mount command and the
//! usage measurement (`statvfs`, which may hang on a dead network share)
//! run in background threads, so the tile never freezes.
//!
//! ## Rust notions met here
//!
//! - let-else with a tuple of `Option`s: take three fields or skip the line.
//! - Byte-level string handling (`as_bytes`, `u8::from_str_radix`,
//!   `String::from_utf8_lossy`) where `char` iteration would be wrong.
//! - `type` aliases to name a complex type (`Measure`).
//! - `Option<Option<f32>>` flattened with `.copied().flatten()`.
//! - Threads with `move` closures and an `mpsc` channel.
//! - `concat!`: a macro joining string literals at compile time.

use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter},
    Align, DockApp, TextRenderer,
};

use crate::sources::{self, Sys};

/// Virtual or internal file systems, excluded from the list of volumes:
/// kernel pseudo-file systems, overlays and loop-mounted images (Ubuntu's
/// dozens of /snap mounts, overlay containers, fuse…).
const PSEUDO: [&str; 20] = [
    "proc",
    "sysfs",
    "devtmpfs",
    "tmpfs",
    "devpts",
    "securityfs",
    "debugfs",
    "tracefs",
    "configfs",
    "pstore",
    "bpf",
    "autofs",
    "hugetlbfs",
    "mqueue",
    "efivarfs",
    "overlay",
    "squashfs",
    "ramfs",
    "fusectl",
    "binfmt_misc",
];

/// Decodes the octal escapes of `/proc/mounts` (`\040` = space, `\011` =
/// tab, `\012` = newline, `\134` = backslash); each non-ASCII UTF-8 byte
/// is escaped separately, so decoding is done byte by byte before the
/// conversion to text.
pub fn unescape(s: &str) -> String {
    // Fast path: nothing to decode, return a plain copy.
    if !s.contains('\\') {
        return s.to_owned();
    }
    // A backslash followed by exactly three octal digits becomes one byte;
    // anything else is copied unchanged. Invalid UTF-8 in the result is
    // replaced by U+FFFD rather than causing an error.
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 4 <= bytes.len()
            && bytes[i + 1..i + 4]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 4], 8) {
                out.push(b);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a file system type or device denotes an internal mount to
/// exclude (cgroup and fuse variants are matched by prefix).
fn internal(fstype: &str, device: &str) -> bool {
    PSEUDO.contains(&fstype)
        || fstype.starts_with("cgroup")
        || fstype.starts_with("fuse")
        || device.starts_with("/dev/loop")
}

/// Maximum number of volumes shown when the tile is unrolled.
const ROWS_MAX: usize = 5;
/// Height of a row of the list, in pt.
const ROW_H: f32 = 10.0;
/// Top of the first row, in pt.
const ROWS_Y: f32 = 7.0;

/// Mounted volume (mount point known) or unmounted partition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// Device file (`/dev/sda1`) or source (`server:/export`).
    pub device: String,
    /// Mount point, empty if the partition is not mounted.
    pub target: String,
    /// File system type (`ext4`, `nfs4`…), empty if not mounted.
    pub fstype: String,
}

impl Volume {
    /// Whether the volume is mounted (it has a mount point).
    pub fn mounted(&self) -> bool {
        !self.target.is_empty()
    }

    /// Short name shown: the mount point (or the device if not mounted).
    pub fn label(&self) -> &str {
        if self.mounted() {
            &self.target
        } else {
            &self.device
        }
    }
}

/// Real volumes of `/proc/mounts`, pseudo-file systems excluded. Each line
/// reads `device mount-point type options dump pass`; only the first three
/// fields are used.
pub fn parse_mounts(text: &str) -> Vec<Volume> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let (Some(device), Some(target), Some(fstype)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if internal(fstype, device) {
            continue;
        }
        out.push(Volume {
            device: unescape(device),
            target: unescape(target),
            fstype: fstype.to_owned(),
        });
    }
    out
}

/// Block partitions (`/dev/…`) from `/sys/block`: an entry of a disk that
/// contains a `dev` file is a partition. Loop, RAM and device-mapper (dm)
/// disks are excluded: they are internal mounts or volumes already shown
/// another way. The result is sorted for a stable order.
pub fn partitions(sys: &Sys) -> Vec<String> {
    let mut out = Vec::new();
    for disk in sys.list("sys/block") {
        if disk.starts_with("loop")
            || disk.starts_with("ram")
            || disk.starts_with("zram")
            || disk.starts_with("dm-")
        {
            continue;
        }
        for entry in sys.list(&format!("sys/block/{disk}")) {
            if sys.read(&format!("sys/block/{disk}/{entry}/dev")).is_some() {
                out.push(format!("/dev/{entry}"));
            }
        }
    }
    out.sort();
    out
}

/// Physical devices underlying device-mapper (dm) volumes: an encrypted
/// volume appears twice (container and decrypted volume), and only the
/// decrypted one is kept.
fn dm_slaves(sys: &Sys) -> Vec<String> {
    let mut out = Vec::new();
    for disk in sys.list("sys/block") {
        if disk.starts_with("dm-") {
            for slave in sys.list(&format!("sys/block/{disk}/slaves")) {
                out.push(format!("/dev/{slave}"));
            }
        }
    }
    out
}

/// Volumes to show: mounted first (in `/proc/mounts` order), then the
/// unmounted partitions (encrypted containers and loop disks excluded). A
/// missing `/proc/mounts` gives an empty start (`map_or_else`).
pub fn volumes(sys: &Sys) -> Vec<Volume> {
    let mut out = sys
        .read("proc/mounts")
        .map_or_else(Vec::new, |t| parse_mounts(&t));
    let slaves = dm_slaves(sys);
    for part in partitions(sys) {
        if !out.iter().any(|v| v.device == part) && !slaves.contains(&part) {
            out.push(Volume {
                device: part,
                target: String::new(),
                fstype: String::new(),
            });
        }
    }
    out
}

/// `udisksctl` arguments to (un)mount a volume (`-b` = by block device).
pub fn udisks_args(device: &str, mounted: bool) -> Vec<String> {
    if mounted {
        vec!["unmount".into(), "-b".into(), device.into()]
    } else {
        vec!["mount".into(), "-b".into(), device.into()]
    }
}

/// Row shown on the tile (tests, gallery).
#[derive(Clone, Debug)]
pub struct Row {
    /// Label: mount point or device.
    pub name: String,
    /// Usage ratio, `None` if unknown (unmounted partition).
    pub fraction: Option<f32>,
    /// Whether the volume is mounted.
    pub mounted: bool,
}

/// Result of a usage reading: the measured targets, then the ratios in
/// the same order (realignment by target is done in [`Mounts::collect`]).
type Measure = (Vec<String>, Vec<Option<f32>>);

/// Unrolling volumes tile.
pub struct Mounts {
    /// Text rasterizer required by `Painter`.
    text: TextRenderer,
    /// Access to the system files, relative to a root.
    sys: Sys,
    /// Volumes found at the last refresh.
    volumes: Vec<Volume>,
    /// Usage of each volume, same order as `volumes`.
    fractions: Vec<Option<f32>>,
    /// Volume chosen in the list; target of a right click when rolled up.
    selected: usize,
    /// Whether the list is unrolled.
    expanded: bool,
    /// Usage reading in progress (background thread): an unreachable
    /// network share freezes the reading, never the interface. The thread
    /// sends the measured targets back with the ratios, to realign them
    /// even if the list of volumes changed meanwhile.
    rx: Option<Receiver<Measure>>,
}

impl Mounts {
    /// Tile reading the system through `sys`, rolled up, with a first
    /// refresh done.
    pub fn new(sys: Sys) -> Self {
        let mut app = Mounts {
            text: TextRenderer::new(),
            sys,
            volumes: Vec::new(),
            fractions: Vec::new(),
            selected: 0,
            expanded: false,
            rx: None,
        };
        app.refresh();
        app
    }

    /// Re-reads the volumes and starts the usage reading in a background
    /// thread.
    pub fn refresh(&mut self) {
        let vols = volumes(&self.sys);
        // Keep the last known measures while the reading runs, matching
        // old and new volumes by mount point.
        self.fractions = vols
            .iter()
            .map(|v| {
                self.volumes
                    .iter()
                    .position(|o| o.mounted() && o.target == v.target)
                    .and_then(|i| self.fractions.get(i).copied().flatten())
            })
            .collect();
        self.volumes = vols;
        self.spawn_measure();
        if self.selected >= self.volumes.len() {
            self.selected = 0;
        }
    }

    /// Starts a usage reading in a background thread (only one at a time):
    /// `statvfs` may hang on an unreachable NFS/CIFS share; the interface
    /// keeps running and keeps the last measures.
    fn spawn_measure(&mut self) {
        if self.rx.is_some() {
            return;
        }
        let targets: Vec<String> = self
            .volumes
            .iter()
            .filter(|v| v.mounted())
            .map(|v| v.target.clone())
            .collect();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let fractions = targets
                .iter()
                .map(|t| sources::disk_usage(Path::new(t)).map(|u| u.used_fraction()))
                .collect();
            // The targets travel with the ratios: `collect` realigns by
            // target, not by position, in case the list changed meanwhile.
            let _ = tx.send((targets, fractions));
        });
    }

    /// Picks up the reading that arrived, if any (keeping only the most
    /// recent), and allows a new one to start.
    pub fn collect(&mut self) {
        let Some(rx) = &self.rx else {
            return;
        };
        let mut fresh = None;
        while let Ok(f) = rx.try_recv() {
            fresh = Some(f);
        }
        if let Some((targets, fresh)) = fresh {
            self.rx = None;
            self.fractions = self
                .volumes
                .iter()
                .map(|v| {
                    if v.mounted() {
                        // This volume's ratio is the one measured for its
                        // target, whatever the order of arrival.
                        targets
                            .iter()
                            .position(|t| *t == v.target)
                            .and_then(|i| fresh.get(i).copied().flatten())
                    } else {
                        None
                    }
                })
                .collect();
        }
    }

    /// Test or embedded version: volumes supplied directly; starts
    /// unrolled. The fake system root makes any later refresh find nothing.
    pub fn preset(volumes: Vec<Volume>, fractions: Vec<Option<f32>>) -> Self {
        Mounts {
            text: TextRenderer::new(),
            sys: Sys::at("/emplacement-factice"),
            volumes,
            fractions,
            selected: 0,
            expanded: true,
            rx: None,
        }
    }

    /// Row under the pointer when the tile is unrolled (`None` when rolled
    /// up or outside the rows).
    pub fn row_at(&self, y: f64) -> Option<usize> {
        if !self.expanded {
            return None;
        }
        let i = ((y - ROWS_Y as f64) / ROW_H as f64).floor();
        if !(0.0..self.volumes.len().min(ROWS_MAX) as f64).contains(&i) {
            return None;
        }
        Some(i as usize)
    }

    /// Mounts or unmounts volume `i` via `udisksctl`, run in a background
    /// thread (a system password prompt must not freeze the tile); the new
    /// state is read at the next tick. The command's outcome is ignored.
    pub fn toggle(&mut self, i: usize) -> bool {
        let Some(v) = self.volumes.get(i) else {
            return false;
        };
        let args = udisks_args(&v.device, v.mounted());
        thread::spawn(move || {
            let _ = Command::new("udisksctl").args(&args).output();
        });
        true
    }

    /// Rows shown (tests, gallery).
    pub fn snapshot(&self) -> Vec<Row> {
        self.volumes
            .iter()
            .enumerate()
            .map(|(i, v)| Row {
                name: v.label().to_owned(),
                fraction: self.fractions.get(i).copied().flatten(),
                mounted: v.mounted(),
            })
            .collect()
    }

    /// Whether the list is unrolled.
    pub fn expanded(&self) -> bool {
        self.expanded
    }

    /// Index of the selected volume.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Draws a given state (tests, gallery).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, expanded: bool, rows: &[Row]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Rolled up: one volume with its name, a large usage bar and a
        // status light (green = mounted).
        if !expanded {
            let Some(row) = rows.first() else {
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
            g.disc(
                32.0,
                44.0,
                3.0,
                if row.mounted {
                    color::GREEN
                } else {
                    color::DIM
                },
            );
            return;
        }
        // Unrolled: one row per volume — light, name, small usage bar (an
        // empty track when the ratio is unknown).
        for (i, row) in rows.iter().take(ROWS_MAX).enumerate() {
            let y = ROWS_Y + i as f32 * ROW_H + ROW_H / 2.0;
            g.disc(
                11.0,
                y,
                2.5,
                if row.mounted {
                    color::GREEN
                } else {
                    color::DIM
                },
            );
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
    }
}

/// The SDK contract: identity, two-second period, refresh, clicks, drawing.
impl DockApp for Mounts {
    fn app_id(&self) -> String {
        "waystep-mounts".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.collect();
        self.refresh();
        true
    }

    /// Linux button codes: 0x110 = `BTN_LEFT`, 0x111 = `BTN_RIGHT`.
    fn on_click(&mut self, _x: f64, y: f64, button: u32) -> bool {
        match button {
            // Left: unroll; when unrolled, select the row clicked and roll
            // up again.
            0x110 => {
                if self.expanded {
                    if let Some(i) = self.row_at(y) {
                        self.selected = i;
                    }
                    self.expanded = false;
                } else {
                    self.expanded = true;
                }
                true
            }
            // Right: (un)mount the row under the pointer, or the selected
            // volume when rolled up.
            0x111 => {
                let i = if self.expanded {
                    self.row_at(y)
                } else {
                    Some(self.selected)
                };
                i.is_some_and(|i| self.toggle(i))
            }
            _ => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let (expanded, rows) = (self.expanded, self.snapshot());
        self.draw_at(canvas, scale, expanded, &rows);
    }
}

// Unit tests, compiled only by `cargo test`. `MOUNTS` mixes real volumes
// with every kind of internal mount that must be filtered out.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::SCALES;

    const MOUNTS: &str = concat!(
        "/dev/sda1 / ext4 rw 0 0\n",
        "proc /proc proc rw 0 0\n",
        "sysfs /sys sysfs rw 0 0\n",
        "tmpfs /run tmpfs rw 0 0\n",
        "cgroup2 /sys/fs/cgroup cgroup2 rw 0 0\n",
        "/dev/sda2 /home btrfs rw 0 0\n",
        "serveur:/export /mnt/nfs nfs4 rw 0 0\n",
        "/dev/sda4 /mnt/point\\040monté ext4 rw 0 0\n",
        "/dev/loop5 /snap/core20/2105 squashfs ro 0 0\n",
        "overlay /var/lib/docker/merged overlay rw 0 0\n",
    );

    /// Fake system root: the mounts above, plus `/sys/block` with an
    /// unmounted partition (sdb1), an encrypted container behind `dm-0`
    /// (sdc1) and a loop device.
    fn sys_with_partitions() -> Sys {
        crate::testutil::fixture(
            "mounts",
            &[
                ("proc/mounts", MOUNTS),
                ("sys/block/sda/sda1/dev", "8:1\n"),
                ("sys/block/sda/sda2/dev", "8:2\n"),
                ("sys/block/sdb/sdb1/dev", "8:17\n"),
                ("sys/block/sdb/sdb", ""),
                ("sys/block/sdc/sdc1/dev", "8:33\n"),
                ("sys/block/dm-0/slaves/sdc1", ""),
                ("sys/block/loop0/loop0/dev", "7:0\n"),
            ],
        )
    }

    #[test]
    fn mounts_are_parsed_and_pseudo_filesystems_excluded() {
        let v = parse_mounts(MOUNTS);
        let targets: Vec<&str> = v.iter().map(|x| x.target.as_str()).collect();
        assert_eq!(targets, vec!["/", "/home", "/mnt/nfs", "/mnt/point monté"]);
        assert_eq!(v[0].device, "/dev/sda1");
        assert_eq!(v[2].fstype, "nfs4");
        assert!(parse_mounts("").is_empty());
    }

    #[test]
    fn octal_escapes_are_decoded() {
        assert_eq!(unescape("My\\040Disk"), "My Disk");
        assert_eq!(unescape("a\\134b"), "a\\b");
        assert_eq!(unescape("déjà\\303\\251"), "déjàé", "octets UTF-8 échappés");
        assert_eq!(unescape("sans échappement"), "sans échappement");
        assert_eq!(unescape("antislash\\ isolé"), "antislash\\ isolé");
    }

    #[test]
    fn internal_mounts_and_loop_devices_are_excluded() {
        let v = parse_mounts(MOUNTS);
        assert!(
            v.iter()
                .all(|x| x.fstype != "squashfs" && x.fstype != "overlay"),
            "ni /snap ni docker dans la liste"
        );
    }

    #[test]
    fn encrypted_volumes_are_not_duplicated() {
        let sys = sys_with_partitions();
        let v = volumes(&sys);
        let devices: Vec<&str> = v.iter().map(|x| x.device.as_str()).collect();
        assert!(
            !devices.contains(&"/dev/sdc1"),
            "conteneur chiffré caché derrière son volume déchiffré"
        );
        assert!(!devices.contains(&"/dev/loop0"), "boucle exclue");
        assert_eq!(
            partitions(&sys),
            vec!["/dev/sda1", "/dev/sda2", "/dev/sdb1", "/dev/sdc1"]
        );
    }

    #[test]
    fn partitions_come_from_sys_block() {
        let sys = sys_with_partitions();
        assert_eq!(
            partitions(&sys),
            vec!["/dev/sda1", "/dev/sda2", "/dev/sdb1", "/dev/sdc1"]
        );
    }

    #[test]
    fn volumes_list_mounted_first_then_unmounted() {
        let sys = sys_with_partitions();
        let v = volumes(&sys);
        assert_eq!(v.len(), 5, "conteneur chiffré et boucles exclus");
        assert!(v[0].mounted() && v[0].target == "/");
        assert!(v[1].mounted() && v[1].target == "/home");
        assert!(v[2].mounted() && v[2].target == "/mnt/nfs");
        assert!(v[3].mounted() && v[3].target == "/mnt/point monté");
        assert_eq!(v[4].device, "/dev/sdb1");
        assert!(!v[4].mounted());
        assert_eq!(
            v[4].label(),
            "/dev/sdb1",
            "non monté : périphérique affiché"
        );
        assert_eq!(v[0].label(), "/", "monté : point de montage affiché");
    }

    #[test]
    fn udisks_args_follow_the_state() {
        assert_eq!(
            udisks_args("/dev/sdb1", false),
            vec!["mount", "-b", "/dev/sdb1"]
        );
        assert_eq!(
            udisks_args("/dev/sdb1", true),
            vec!["unmount", "-b", "/dev/sdb1"]
        );
    }

    #[test]
    fn click_selects_a_row_and_unrolls() {
        let mut app = Mounts::preset(
            vec![
                Volume {
                    device: "/dev/sda1".into(),
                    target: "/".into(),
                    fstype: "ext4".into(),
                },
                Volume {
                    device: "/dev/sdb1".into(),
                    target: String::new(),
                    fstype: String::new(),
                },
            ],
            vec![Some(0.4), None],
        );
        assert!(app.expanded());
        assert_eq!(app.row_at(12.0), Some(0));
        assert_eq!(app.row_at(22.0), Some(1));
        assert_eq!(app.row_at(60.0), None, "au-delà des lignes");
        assert_eq!(app.row_at(3.0), None, "au-dessus des lignes");
        app.on_click(0.0, 22.0, 0x110);
        assert!(!app.expanded(), "replié après sélection");
        assert_eq!(app.selected(), 1);
        app.on_click(0.0, 0.0, 0x110);
        assert!(app.expanded(), "déroulé au clic suivant");
    }

    #[test]
    fn snapshot_shows_names_fractions_and_states() {
        let app = Mounts::preset(
            vec![
                Volume {
                    device: "/dev/sda1".into(),
                    target: "/".into(),
                    fstype: "ext4".into(),
                },
                Volume {
                    device: "/dev/sdb1".into(),
                    target: String::new(),
                    fstype: String::new(),
                },
            ],
            vec![Some(0.4), None],
        );
        let rows = app.snapshot();
        assert_eq!(rows[0].name, "/");
        assert_eq!(rows[0].fraction, Some(0.4));
        assert!(rows[0].mounted);
        assert_eq!(rows[1].name, "/dev/sdb1");
        assert_eq!(rows[1].fraction, None);
        assert!(!rows[1].mounted);
    }

    /// The reading coming from the background thread is realigned by
    /// target, not by position: if the list of volumes changed during the
    /// reading (a volume mounted or unmounted meanwhile), each ratio stays
    /// that of its own mount point.
    #[test]
    fn collect_realigns_fractions_by_target() {
        let (tx, rx) = mpsc::channel();
        // The thread measured "/b" first, then "/a" (an order different
        // from the list of volumes); volume "/c" was unmounted meanwhile.
        tx.send((
            vec!["/b".to_owned(), "/a".to_owned()],
            vec![Some(0.7), Some(0.2)],
        ))
        .unwrap();
        let mut app = Mounts {
            text: TextRenderer::new(),
            sys: Sys::at("/emplacement-factice"),
            volumes: vec![
                Volume {
                    device: "/dev/sda1".into(),
                    target: "/a".into(),
                    fstype: "ext4".into(),
                },
                Volume {
                    device: "/dev/sdb1".into(),
                    target: "/b".into(),
                    fstype: "ext4".into(),
                },
                Volume {
                    device: "/dev/sdc1".into(),
                    target: String::new(),
                    fstype: String::new(),
                },
            ],
            fractions: vec![None, None, None],
            selected: 0,
            expanded: true,
            rx: Some(rx),
        };
        app.collect();
        let rows = app.snapshot();
        assert_eq!(rows[0].fraction, Some(0.2), "taux de /a");
        assert_eq!(rows[1].fraction, Some(0.7), "taux de /b");
        assert_eq!(rows[2].fraction, None, "non monté");
        assert!(!rows[2].mounted);
    }
    #[test]
    fn draws_at_every_scale() {
        let mut app = Mounts::preset(
            vec![
                Volume {
                    device: "/dev/sda1".into(),
                    target: "/".into(),
                    fstype: "ext4".into(),
                },
                Volume {
                    device: "/dev/sdb1".into(),
                    target: String::new(),
                    fstype: String::new(),
                },
            ],
            vec![Some(0.4), None],
        );
        let rows = app.snapshot();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, true, &rows);
            app.draw_at(&mut p, scale, false, &rows);
            assert_eq!(p.width(), px);
        }
    }
}
