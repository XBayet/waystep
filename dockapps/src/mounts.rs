// SPDX-License-Identifier: GPL-3.0-or-later
//! Volumes, d'après wmmount : le dock se déroule en une liste de volumes —
//! partitions montées avec leur taux d'occupation, partitions présentes mais
//! non montées — et un clic droit sur un volume le monte ou le démonte via
//! `udisksctl` (sans privilèges).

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

/// Systèmes de fichiers fictifs ou internes, exclus de la liste des volumes :
/// pseudo-systèmes du noyau, superpositions et images montées en boucle
/// (les dizaines de /snap d'Ubuntu, les conteneurs overlay, fuse…).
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

/// Décode les échappements octaux de `/proc/mounts` (`\040` = espace,
/// `\011` = tabulation, `\012` = saut de ligne, `\134` = antislash) ;
/// chaque octet UTF-8 non ASCII est échappé séparément, le décodage se fait
/// donc octet par octet avant la conversion en texte.
pub fn unescape(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_owned();
    }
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

/// Un fstype ou un périphérique est un montage interne à exclure.
fn internal(fstype: &str, device: &str) -> bool {
    PSEUDO.contains(&fstype)
        || fstype.starts_with("cgroup")
        || fstype.starts_with("fuse")
        || device.starts_with("/dev/loop")
}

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

/// Partitions blocs (`/dev/…`) d'après `/sys/block` : une entrée de disque
/// qui contient un fichier `dev` est une partition. Les disques en boucle,
/// mémoire et cartes de périphériques (dm) sont exclus : ce sont des
/// montages internes ou des volumes déjà représentés autrement.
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

/// Périphériques physiques sous-jacents aux cartes de périphériques (dm) :
/// un volume chiffré y apparaît deux fois (conteneur et volume déchiffré),
/// on ne garde que le volume déchiffré.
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

/// Volumes à afficher : montés d'abord (ordre de `/proc/mounts`), puis les
/// partitions non montées (conteneurs chiffrés et disques en boucle exclus).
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

/// Résultat d'un relevé d'occupation : les cibles mesurées, puis les taux
/// dans le même ordre (le réalignement se fait par cible dans [`Mounts::collect`]).
type Measure = (Vec<String>, Vec<Option<f32>>);

/// Dock des volumes, déroulant.
pub struct Mounts {
    text: TextRenderer,
    sys: Sys,
    volumes: Vec<Volume>,
    fractions: Vec<Option<f32>>,
    selected: usize,
    expanded: bool,
    /// Relevé d'occupation en cours (fil de fond) : un partage réseau
    /// injoignable fige le relevé, jamais l'interface. Le fil renvoie les
    /// cibles mesurées avec les taux, pour réaligner même si la liste des
    /// volumes a changé entre-temps.
    rx: Option<Receiver<Measure>>,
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
            rx: None,
        };
        app.refresh();
        app
    }

    /// Relit les volumes et lance le relevé d'occupation en fil de fond.
    pub fn refresh(&mut self) {
        let vols = volumes(&self.sys);
        // Garde les dernières mesures connues, le temps du relevé.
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

    /// Lance un relevé d'occupation en fil de fond (un seul à la fois) :
    /// `statvfs` peut rester bloqué sur un partage NFS/CIFS injoignable,
    /// l'interface continue de vivre et garde les dernières mesures.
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
            // Les cibles accompagnent les taux : `collect` réaligne par
            // cible, pas par position, si la liste a changé entre-temps.
            let _ = tx.send((targets, fractions));
        });
    }

    /// Récupère le relevé arrivé, s'il y en a un.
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
                        // Le taux de ce volume est celui mesuré pour sa
                        // cible, quel que soit l'ordre d'arrivée.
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

    /// Version de test ou d'embarquement : volumes fournis directement.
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

    /// Monte ou démonte le volume `i` via `udisksctl`, lancé en fil de fond
    /// (une demande de mot de passe système ne doit pas figer le dock) ;
    /// l'état est relu au tic suivant.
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
        self.collect();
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

    /// Le relevé arrivé du fil de fond est réaligné par cible, pas par
    /// position : si la liste des volumes a changé pendant le relevé (un
    /// volume monté ou démonté entre-temps), chaque taux reste celui de
    /// son point de montage.
    #[test]
    fn collect_realigns_fractions_by_target() {
        let (tx, rx) = mpsc::channel();
        // Le fil a mesuré "/b" d'abord, "/a" ensuite (ordre différent de la
        // liste des volumes) ; le volume "/c" a été démonté entre-temps.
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
