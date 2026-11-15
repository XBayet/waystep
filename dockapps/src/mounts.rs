// SPDX-License-Identifier: GPL-3.0-or-later
//! Volumes, d'après wmmount : le dock se déroule en une liste de volumes —
//! partitions montées avec leur taux d'occupation, partitions présentes mais
//! non montées — et un clic droit sur un volume le monte ou le démonte via
//! `udisksctl` (sans privilèges).

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Painter},
    Align, DockApp, TextRenderer,
};

use crate::sources::{self, Sys};

/// Systèmes de fichiers fictifs, exclus de la liste des volumes.
const PSEUDO: [&str; 15] = [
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
];

/// Volumes affichés au maximum quand le dock est déroulé.
const ROWS_MAX: usize = 5;
const ROW_H: f32 = 10.0;
const ROWS_Y: f32 = 7.0;

/// Volume monté (point de montage connu) ou partition non montée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// Fichier de périphérique (`/dev/sda1`) ou source (`serveur:/export`).
    pub device: String,
    /// Point de montage, vide si la partition n'est pas montée.
    pub target: String,
    pub fstype: String,
}

impl Volume {
    pub fn mounted(&self) -> bool {
        !self.target.is_empty()
    }

    /// Nom court affiché : point de montage (ou périphérique si non monté).
    pub fn label(&self) -> &str {
        if self.mounted() {
            &self.target
        } else {
            &self.device
        }
    }
}

/// Volumes réels de `/proc/mounts`, pseudo-systèmes de fichiers exclus.
pub fn parse_mounts(text: &str) -> Vec<Volume> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let (Some(device), Some(target), Some(fstype)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if PSEUDO
            .iter()
            .any(|p| fstype == *p || fstype.starts_with("cgroup"))
        {
            continue;
        }
        out.push(Volume {
            device: device.to_owned(),
            target: target.to_owned(),
            fstype: fstype.to_owned(),
        });
    }
    out
}

/// Partitions blocs (`/dev/…`) d'après `/sys/block` : une entrée de disque
/// qui contient un fichier `dev` est une partition.
pub fn partitions(sys: &Sys) -> Vec<String> {
    let mut out = Vec::new();
    for disk in sys.list("sys/block") {
        for entry in sys.list(&format!("sys/block/{disk}")) {
            if sys.read(&format!("sys/block/{disk}/{entry}/dev")).is_some() {
                out.push(format!("/dev/{entry}"));
            }
        }
    }
    out.sort();
    out
}

/// Volumes à afficher : montés d'abord (ordre de `/proc/mounts`), puis les
/// partitions non montées.
pub fn volumes(sys: &Sys) -> Vec<Volume> {
    let mut out = sys
        .read("proc/mounts")
        .map_or_else(Vec::new, |t| parse_mounts(&t));
    for part in partitions(sys) {
        if !out.iter().any(|v| v.device == part) {
            out.push(Volume {
                device: part,
                target: String::new(),
                fstype: String::new(),
            });
        }
    }
    out
}

/// Arguments `udisksctl` pour (dé)monter un volume.
pub fn udisks_args(device: &str, mounted: bool) -> Vec<String> {
    if mounted {
        vec!["unmount".into(), "-b".into(), device.into()]
    } else {
        vec!["mount".into(), "-b".into(), device.into()]
    }
}

/// Ligne affichée du dock (tests, galerie).
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    /// Taux d'occupation, `None` si inconnu (partition non montée).
    pub fraction: Option<f32>,
    pub mounted: bool,
}

/// Dock des volumes, déroulant.
pub struct Mounts {
    text: TextRenderer,
    sys: Sys,
    volumes: Vec<Volume>,
    fractions: Vec<Option<f32>>,
    selected: usize,
    expanded: bool,
}

impl Mounts {
    pub fn new(sys: Sys) -> Self {
        let mut app = Mounts {
            text: TextRenderer::new(),
            sys,
            volumes: Vec::new(),
            fractions: Vec::new(),
            selected: 0,
            expanded: false,
        };
        app.refresh();
        app
    }

    /// Relit les volumes et mesure l'occupation des montés.
    pub fn refresh(&mut self) {
        self.volumes = volumes(&self.sys);
        self.fractions = self
            .volumes
            .iter()
            .map(|v| {
                if v.mounted() {
                    sources::disk_usage(Path::new(&v.target)).map(|u| u.used_fraction())
                } else {
                    None
                }
            })
            .collect();
        if self.selected >= self.volumes.len() {
            self.selected = 0;
        }
    }

    /// Version de test ou d'embarquement : volumes fournis directement.
    pub fn preset(volumes: Vec<Volume>, fractions: Vec<Option<f32>>) -> Self {
        Mounts {
            text: TextRenderer::new(),
            sys: Sys::at("/emplacement-factice"),
            volumes,
            fractions,
            selected: 0,
            expanded: true,
        }
    }

    /// Ligne sous le curseur quand le dock est déroulé.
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

    /// Monte ou démonte le volume `i` via `udisksctl`, puis relit l'état.
    pub fn toggle(&mut self, i: usize) -> bool {
        let Some(v) = self.volumes.get(i) else {
            return false;
        };
        let args = udisks_args(&v.device, v.mounted());
        let ok = Command::new("udisksctl")
            .args(&args)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        self.refresh();
        ok
    }

    /// État affiché (tests, galerie).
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

    pub fn expanded(&self) -> bool {
        self.expanded
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Dessin d'un état donné (tests, galerie).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, expanded: bool, rows: &[Row]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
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

impl DockApp for Mounts {
    fn app_id(&self) -> String {
        "waystep-mounts".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.refresh();
        true
    }

    fn on_click(&mut self, _x: f64, y: f64, button: u32) -> bool {
        match button {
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
            0x111 => {
                let i = if self.expanded {
                    self.row_at(y)
                } else {
                    Some(self.selected)
                };
                i.map_or(false, |i| self.toggle(i))
            }
            _ => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let (expanded, rows) = (self.expanded, self.snapshot());
        self.draw_at(canvas, scale, expanded, &rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{render, SCALES};

    const MOUNTS: &str = "/dev/sda1 / ext4 rw 0 0\nproc /proc proc rw 0 0\nsysfs /sys sysfs rw 0 0\ntmpfs /run tmpfs rw 0 0\ncgroup2 /sys/fs/cgroup cgroup2 rw 0 0\n/dev/sda2 /home btrfs rw 0 0\nserveur:/export /mnt/nfs nfs4 rw 0 0\n";

    fn sys_with_partitions() -> Sys {
        crate::testutil::fixture(
            "mounts",
            &[
                ("proc/mounts", MOUNTS),
                ("sys/block/sda/sda1/dev", "8:1\n"),
                ("sys/block/sda/sda2/dev", "8:2\n"),
                ("sys/block/sdb/sdb1/dev", "8:17\n"),
                ("sys/block/sdb/sdb", ""),
            ],
        )
    }

    #[test]
    fn mounts_are_parsed_and_pseudo_filesystems_excluded() {
        let v = parse_mounts(MOUNTS);
        let targets: Vec<&str> = v.iter().map(|x| x.target.as_str()).collect();
        assert_eq!(targets, vec!["/", "/home", "/mnt/nfs"]);
        assert_eq!(v[0].device, "/dev/sda1");
        assert_eq!(v[2].fstype, "nfs4");
        assert!(parse_mounts("").is_empty());
    }

    #[test]
    fn partitions_come_from_sys_block() {
        let sys = sys_with_partitions();
        assert_eq!(
            partitions(&sys),
            vec!["/dev/sda1", "/dev/sda2", "/dev/sdb1"]
        );
    }

    #[test]
    fn volumes_list_mounted_first_then_unmounted() {
        let sys = sys_with_partitions();
        let v = volumes(&sys);
        assert_eq!(v.len(), 4);
        assert!(v[0].mounted() && v[0].target == "/");
        assert!(v[1].mounted() && v[1].target == "/home");
        assert!(v[2].mounted() && v[2].target == "/mnt/nfs");
        assert_eq!(v[3].device, "/dev/sdb1");
        assert!(!v[3].mounted());
        assert_eq!(
            v[3].label(),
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
