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
/// exclude (cgroup and fuse variants are matched by prefix). `fuseblk` is
/// kept: it is a real disk partition mounted through FUSE (NTFS with
/// ntfs-3g, exFAT), unlike the virtual `fuse.*` file systems (gvfs,
/// portals, sshfs…).
fn internal(fstype: &str, device: &str) -> bool {
    PSEUDO.contains(&fstype)
        || fstype.starts_with("cgroup")
        || (fstype.starts_with("fuse") && fstype != "fuseblk")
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
/// another way. So are partitions that udev knows hold no file system to
/// mount (swap, Windows reserved and metadata partitions, RAID or LVM
/// members): its database (`/run/udev/data/b<major>:<minor>`) says
/// `ID_FS_USAGE=filesystem` for the others. Without udev data, the
/// partition is kept. The result is sorted for a stable order.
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
            let Some(dev) = sys.read(&format!("sys/block/{disk}/{entry}/dev")) else {
                continue;
            };
            let mountable = sys
                .read(&format!("run/udev/data/b{}", dev.trim()))
                .is_none_or(|data| data.lines().any(|l| l == "E:ID_FS_USAGE=filesystem"));
            if mountable {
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
    /// First volume of the page shown when unrolled (a multiple of
    /// [`PAGE`] when the volumes need several pages).
    page: usize,
}

/// What a click on the unrolled list hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// The volume of this index.
    Volume(usize),
    /// The last row, "▼": the next page.
    NextPage,
}

/// Volumes per page when they do not all fit: the last row of the list
/// then leads to the next page.
pub const PAGE: usize = ROWS_MAX - 1;

/// Rows of the unrolled list for `count` volumes from `page`: the volumes
/// of the page, and whether a "next page" row ends the list.
pub fn page_rows(count: usize, page: usize) -> (std::ops::Range<usize>, bool) {
    if count <= ROWS_MAX {
        (0..count, false)
    } else {
        let start = page.min(count - 1);
        (start..(start + PAGE).min(count), true)
    }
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
            page: 0,
        };
        app.refresh();
        app
    }

    /// Re-reads the volumes and starts the usage reading in a background
    /// thread.
    pub fn refresh(&mut self) {
        let vols = volumes(&self.sys);
        // The selection follows its device: mounting moves a volume from
        // the end of the list to the mounted ones.
        let device = self.volumes.get(self.selected).map(|v| v.device.clone());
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
        self.selected = device
            .and_then(|d| self.volumes.iter().position(|v| v.device == d))
            .unwrap_or(0);
        if self.page >= self.volumes.len() {
            self.page = 0;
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
            sys: Sys::at("/fake-location"),
            volumes,
            fractions,
            selected: 0,
            expanded: true,
            rx: None,
            page: 0,
        }
    }

    /// Row under the pointer when the tile is unrolled (`None` when rolled
    /// up or outside the rows).
    pub fn row_at(&self, y: f64) -> Option<Hit> {
        if !self.expanded {
            return None;
        }
        let row = ((y - ROWS_Y as f64) / ROW_H as f64).floor();
        if row < 0.0 {
            return None;
        }
        let row = row as usize;
        let (range, more) = page_rows(self.volumes.len(), self.page);
        if row < range.len() {
            Some(Hit::Volume(range.start + row))
        } else if more && row == ROWS_MAX - 1 {
            // Always the bottom row, also on a short last page.
            Some(Hit::NextPage)
        } else {
            None
        }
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
    pub fn draw_at(
        &mut self,
        canvas: &mut Pixmap,
        scale: f64,
        expanded: bool,
        rows: &[Row],
        selected: usize,
        page: usize,
    ) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Rolled up: the selected volume with its name, a large usage bar
        // and a status light (green = mounted). A right click acts on it,
        // so it must be the one shown.
        if !expanded {
            let Some(row) = rows.get(selected).or(rows.first()) else {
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
        let (range, more) = page_rows(rows.len(), page);
        for (i, row) in rows[range].iter().enumerate() {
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
        if more {
            // Last row: where we are, and the way to the next page.
            let y = ROWS_Y + (ROWS_MAX - 1) as f32 * ROW_H + ROW_H / 2.0;
            let pages = rows.len().div_ceil(PAGE);
            let label = format!("▼ {}/{pages}", page / PAGE + 1);
            g.text(&label, 6.0, true, color::INK, 7.0, 50.0, y, Align::Center);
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
                match (self.expanded, self.row_at(y)) {
                    (true, Some(Hit::NextPage)) => {
                        // Stays unrolled, on the next page (back to the
                        // first after the last).
                        self.page += PAGE;
                        if self.page >= self.volumes.len() {
                            self.page = 0;
                        }
                    }
                    (true, hit) => {
                        if let Some(Hit::Volume(i)) = hit {
                            self.selected = i;
                        }
                        self.expanded = false;
                    }
                    (false, _) => {
                        self.expanded = true;
                        // Open on the page of the selected volume.
                        self.page = if self.volumes.len() > ROWS_MAX {
                            self.selected / PAGE * PAGE
                        } else {
                            0
                        };
                    }
                }
                true
            }
            // Right: (un)mount the row under the pointer, or the selected
            // volume when rolled up.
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
        let (expanded, rows) = (self.expanded, self.snapshot());
        let (selected, page) = (self.selected, self.page);
        self.draw_at(canvas, scale, expanded, &rows, selected, page);
    }
}

// Unit tests, compiled only by `cargo test`. `MOUNTS` mixes real volumes
// with every kind of internal mount that must be filtered out.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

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
    fn fuseblk_partitions_are_real_volumes() {
        let v = parse_mounts(concat!(
            "/dev/nvme0n1p3 /mnt/Windows fuseblk rw 0 0\n",
            "gvfsd-fuse /run/user/1000/gvfs fuse.gvfsd-fuse rw 0 0\n",
            "portal /run/user/1000/doc fuse.portal rw 0 0\n",
            "fusectl /sys/fs/fuse/connections fusectl rw 0 0\n",
        ));
        let targets: Vec<&str> = v.iter().map(|x| x.target.as_str()).collect();
        assert_eq!(targets, ["/mnt/Windows"], "NTFS through ntfs-3g is a disk");
    }

    #[test]
    fn octal_escapes_are_decoded() {
        assert_eq!(unescape("My\\040Disk"), "My Disk");
        assert_eq!(unescape("a\\134b"), "a\\b");
        assert_eq!(unescape("déjà\\303\\251"), "déjàé", "escaped UTF-8 bytes");
        assert_eq!(unescape("no escape"), "no escape");
        assert_eq!(unescape("lone backslash\\ here"), "lone backslash\\ here");
    }

    #[test]
    fn internal_mounts_and_loop_devices_are_excluded() {
        let v = parse_mounts(MOUNTS);
        assert!(
            v.iter()
                .all(|x| x.fstype != "squashfs" && x.fstype != "overlay"),
            "neither /snap nor docker in the list"
        );
    }

    #[test]
    fn encrypted_volumes_are_not_duplicated() {
        let sys = sys_with_partitions();
        let v = volumes(&sys);
        let devices: Vec<&str> = v.iter().map(|x| x.device.as_str()).collect();
        assert!(
            !devices.contains(&"/dev/sdc1"),
            "encrypted container hidden behind its decrypted volume"
        );
        assert!(!devices.contains(&"/dev/loop0"), "loop excluded");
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
        assert_eq!(v.len(), 5, "encrypted container and loops excluded");
        assert!(v[0].mounted() && v[0].target == "/");
        assert!(v[1].mounted() && v[1].target == "/home");
        assert!(v[2].mounted() && v[2].target == "/mnt/nfs");
        assert!(v[3].mounted() && v[3].target == "/mnt/point monté");
        assert_eq!(v[4].device, "/dev/sdb1");
        assert!(!v[4].mounted());
        assert_eq!(v[4].label(), "/dev/sdb1", "not mounted: device shown");
        assert_eq!(v[0].label(), "/", "mounted: mount point shown");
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
        assert_eq!(app.row_at(12.0), Some(Hit::Volume(0)));
        assert_eq!(app.row_at(22.0), Some(Hit::Volume(1)));
        assert_eq!(app.row_at(60.0), None, "beyond the lines");
        assert_eq!(app.row_at(3.0), None, "above the lines");
        app.on_click(0.0, 22.0, 0x110);
        assert!(!app.expanded(), "folded after selection");
        assert_eq!(app.selected(), 1);
        app.on_click(0.0, 0.0, 0x110);
        assert!(app.expanded(), "unfolded at the next click");
    }

    fn volume(device: &str, target: &str) -> Volume {
        Volume {
            device: device.into(),
            target: target.into(),
            fstype: if target.is_empty() { "" } else { "ext4" }.into(),
        }
    }

    #[test]
    fn folded_shows_the_selected_volume() {
        // "/" (40 % used) then an unmounted volume. After selecting the
        // second, the folded tile shows it, not "/": its big bar is empty.
        let mut app = Mounts::preset(
            vec![volume("/dev/sda1", "/"), volume("/dev/sdb1", "")],
            vec![Some(0.4), None],
        );
        app.on_click(0.0, 22.0, 0x110);
        assert_eq!(app.selected(), 1);
        let rows = app.snapshot();
        let mut p = Pixmap::new(64, 64).unwrap();
        app.draw_at(&mut p, 1.0, false, &rows, app.selected(), 0);
        let track = (color::TRACK.0, color::TRACK.1, color::TRACK.2);
        // Left part of the big bar: empty for /dev/sdb1, filled for "/".
        assert_eq!(rgb(&p, 12, 29), track, "empty bar of the unmounted volume");
        app.draw_at(&mut p, 1.0, false, &rows, 0, 0);
        assert_ne!(rgb(&p, 12, 29), track, "filled bar of /");
    }

    #[test]
    fn long_lists_are_paged() {
        // Nine volumes: pages of four, the fifth row leads on.
        let vols: Vec<Volume> = (0..9).map(|i| volume(&format!("/dev/sd{i}"), "")).collect();
        let mut app = Mounts::preset(vols, vec![None; 9]);
        assert_eq!(page_rows(9, 0), (0..4, true));
        assert_eq!(page_rows(9, 8), (8..9, true));
        assert_eq!(page_rows(3, 0), (0..3, false));
        assert_eq!(app.row_at(12.0), Some(Hit::Volume(0)));
        assert_eq!(app.row_at(52.0), Some(Hit::NextPage));
        app.on_click(0.0, 52.0, 0x110);
        assert!(app.expanded(), "the next page stays unrolled");
        assert_eq!(app.row_at(12.0), Some(Hit::Volume(4)));
        app.on_click(0.0, 52.0, 0x110);
        assert_eq!(app.row_at(12.0), Some(Hit::Volume(8)));
        assert_eq!(app.row_at(22.0), None, "last page: one volume");
        assert_eq!(app.row_at(52.0), Some(Hit::NextPage));
        app.on_click(0.0, 52.0, 0x110);
        assert_eq!(
            app.row_at(12.0),
            Some(Hit::Volume(0)),
            "back to the first page"
        );
        // Select the 7th volume, fold, unfold: its page comes back.
        app.on_click(0.0, 52.0, 0x110);
        app.on_click(0.0, 32.0, 0x110);
        assert_eq!(app.selected(), 6);
        app.on_click(0.0, 0.0, 0x110);
        assert_eq!(app.row_at(12.0), Some(Hit::Volume(4)));
    }

    #[test]
    fn partitions_without_a_file_system_are_left_out() {
        let sys = crate::testutil::fixture(
            "mountsudev",
            &[
                ("sys/block/sda/sda2/dev", "8:2\n"),
                (
                    "run/udev/data/b8:2",
                    "E:ID_FS_TYPE=swap\nE:ID_FS_USAGE=other\n",
                ),
                ("sys/block/nvme0n1/nvme0n1p2/dev", "259:3\n"),
                (
                    "run/udev/data/b259:3",
                    "E:ID_PART_ENTRY_NAME=Microsoft reserved\n",
                ),
                ("sys/block/nvme0n1/nvme0n1p3/dev", "259:4\n"),
                (
                    "run/udev/data/b259:4",
                    "E:ID_FS_TYPE=ntfs\nE:ID_FS_USAGE=filesystem\n",
                ),
                // No udev data: kept.
                ("sys/block/sdb/sdb1/dev", "8:17\n"),
            ],
        );
        assert_eq!(partitions(&sys), ["/dev/nvme0n1p3", "/dev/sdb1"]);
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
            sys: Sys::at("/fake-location"),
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
            page: 0,
        };
        app.collect();
        let rows = app.snapshot();
        assert_eq!(rows[0].fraction, Some(0.2), "ratio of /a");
        assert_eq!(rows[1].fraction, Some(0.7), "ratio of /b");
        assert_eq!(rows[2].fraction, None, "not mounted");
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
            app.draw_at(&mut p, scale, true, &rows, 0, 0);
            app.draw_at(&mut p, scale, false, &rows, 1, 0);
            assert_eq!(p.width(), px);
        }
    }
}
