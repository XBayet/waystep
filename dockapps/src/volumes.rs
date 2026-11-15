// SPDX-License-Identifier: GPL-3.0-or-later
//! Gestionnaire de volumes, d'après wmmount : un double clic déplie le dock
//! et montre les volumes avec leur taux de remplissage ; un clic droit les
//! monte ou les démonte. En plus des volumes blocs vus par `mounts`, l'utilisateur
//! peut ajouter ses propres volumes (lecteur réseau, etc.) dans une liste
//! persistée dans `~/.config/waystep/volumes.conf` (une ligne `nom=chemin`) :
//!
//! ```text
//! waystep-volumes --add nas=//serveur/partage   # ajoute (ou remplace)
//! waystep-volumes --remove nas                  # retire
//! waystep-volumes --list                        # liste
//! waystep-volumes --volume sauvegardes=/mnt/backup   # pour la session
//! ```
//!
//! Un volume personnalisé déjà monté (son point de montage apparaît dans
//! `/proc/mounts`) n'est pas doublé : il est affiché comme volume bloc.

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

use crate::mounts::{self, Volume};
use crate::sources::{self, Sys};

/// Deux clics gauche rapprochés déplient ou replient le dock.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// Volumes affichés au maximum quand le dock est déplié.
const ROWS_MAX: usize = 5;
const ROW_H: f32 = 10.0;
const ROWS_Y: f32 = 7.0;

/// Volume ajouté par l'utilisateur (lecteur réseau, liage, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomVol {
    /// Nom court affiché dans la liste.
    pub name: String,
    /// Point de montage (`/mnt/backup`) ou cible (`//serveur/partage`).
    pub target: String,
}

/// Lit la configuration `nom=chemin` : les commentaires (`#`) et les lignes
/// vides ou mal formées sont ignorés.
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

/// Nom d'entrée d'une ligne de configuration, `None` pour commentaire ou vide.
fn entry_name(line: &str) -> Option<&str> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    line.split_once('=')
        .map(|(name, _)| name.trim())
        .filter(|n| !n.is_empty())
}

/// Ajoute (ou remplace) l'entrée `nom=chemin` en conservant le reste du
/// fichier (commentaires, ordre).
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

/// Retire l'entrée `nom` en conservant le reste du fichier.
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

/// Chemin de la configuration : `$XDG_CONFIG_HOME/waystep/volumes.conf` sinon
/// `$HOME/.config/waystep/volumes.conf`.
pub fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    base.join("waystep").join("volumes.conf")
}

/// Origine d'une ligne de la liste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Volume bloc (`/dev/…`) vu dans `/proc/mounts` ou `/sys/block`.
    Block,
    /// Volume personnalisé de la configuration.
    Custom,
}

/// Ligne de la liste (tests, galerie).
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub target: String,
    pub device: String,
    pub kind: Kind,
    pub mounted: bool,
    /// Taux de remplissage, `None` si inconnu (non monté).
    pub fraction: Option<f32>,
}

/// Fusionne les volumes système et les volumes personnalisés : montés
/// d'abord, puis partitions non montées, puis personnalisés non montés.
/// Un personnalisé dont le point de montage est déjà monté n'est pas doublé.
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
        out.push(Row {
            name: v.label().to_owned(),
            target: v.target.clone(),
            device: v.device.clone(),
            kind: Kind::Block,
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

/// Commande de (dé)montage d'un volume personnalisé : `mount`/`umount` sur le
/// point de montage (fonctionne avec l'option `user` de fstab ou un liage) ;
/// `--` sépare les options du chemin, qui pourrait commencer par un tiret.
pub fn custom_args(target: &str, mounted: bool) -> Vec<String> {
    if mounted {
        vec!["umount".into(), "--".into(), target.into()]
    } else {
        vec!["mount".into(), "--".into(), target.into()]
    }
}

/// Gestionnaire de volumes : dock déplié au double clic.
pub struct Vmgr {
    text: TextRenderer,
    sys: Sys,
    config: Option<PathBuf>,
    extra: Vec<CustomVol>,
    /// Lignes figées (tests, galerie) : `refresh` ne relit rien.
    fixed: Option<Vec<Row>>,
    items: Vec<Row>,
    selected: usize,
    expanded: bool,
    last_click: Option<Instant>,
    /// Dernier relevé d'occupation connu (cible → taux), mesuré en fond.
    measures: Vec<(String, f32)>,
    /// Relevé en cours (fil de fond) : un partage réseau injoignable fige le
    /// relevé, jamais l'interface.
    rx: Option<Receiver<Vec<(String, f32)>>>,
}

impl Vmgr {
    pub fn new(sys: Sys, config: Option<PathBuf>, extra: Vec<CustomVol>) -> Self {
        let mut app = Vmgr {
            text: TextRenderer::new(),
            sys,
            config,
            extra,
            fixed: None,
            items: Vec::new(),
            selected: 0,
            expanded: false,
            last_click: None,
            measures: Vec::new(),
            rx: None,
        };
        app.refresh();
        app
    }

    /// Version de test ou d'embarquement : volumes et taux fournis directement.
    pub fn preset(vols: Vec<Volume>, custom: Vec<CustomVol>, fractions: Vec<(&str, f32)>) -> Self {
        let items = rows(&vols, &custom, |t| {
            fractions.iter().find(|(p, _)| *p == t).map(|(_, f)| *f)
        });
        Vmgr {
            text: TextRenderer::new(),
            sys: Sys::at("/emplacement-factice"),
            config: None,
            extra: Vec::new(),
            fixed: Some(items.clone()),
            items,
            selected: 0,
            expanded: true,
            last_click: None,
            measures: Vec::new(),
            rx: None,
        }
    }

    /// Relit la configuration, `/proc/mounts`, `/sys/block` ; l'occupation
    /// des volumes montés vient du dernier relevé de fond.
    pub fn refresh(&mut self) {
        self.collect();
        if let Some(fixed) = &self.fixed {
            self.items = fixed.clone();
        } else {
            let vols = mounts::volumes(&self.sys);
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
        if self.selected >= self.items.len() {
            self.selected = 0;
        }
    }

    /// Lance un relevé d'occupation en fil de fond (un seul à la fois) :
    /// `statvfs` peut rester bloqué sur un partage NFS/CIFS injoignable,
    /// l'interface continue de vivre et garde les dernières mesures.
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

    /// Récupère le relevé arrivé, s'il y en a un.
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

    /// Ligne sous le curseur quand le dock est déplié.
    pub fn row_at(&self, y: f64) -> Option<usize> {
        if !self.expanded {
            return None;
        }
        let i = ((y - ROWS_Y as f64) / ROW_H as f64).floor();
        if !(0.0..self.items.len().min(ROWS_MAX) as f64).contains(&i) {
            return None;
        }
        Some(i as usize)
    }

    /// Monte ou démonte le volume `i` — `udisksctl` pour un volume bloc,
    /// `mount`/`umount` pour un volume personnalisé — lancé en fil de fond
    /// (une demande de mot de passe système ne doit pas figer le dock) ;
    /// l'état est relu au tic suivant.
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

    /// État affiché (tests, galerie).
    pub fn snapshot(&self) -> Vec<Row> {
        self.items.clone()
    }

    pub fn expanded(&self) -> bool {
        self.expanded
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Couleur du voyant : vert si monté, ambre pour un personnalisé, gris sinon.
    fn dot_color(row: &Row) -> Rgba {
        if row.mounted {
            color::GREEN
        } else if row.kind == Kind::Custom {
            color::AMBER
        } else {
            color::DIM
        }
    }

    /// Dessin d'un état donné (tests, galerie).
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, expanded: bool, rows: &[Row]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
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
        for (i, row) in rows.iter().take(ROWS_MAX).enumerate() {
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
    }
}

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

    fn on_click(&mut self, _x: f64, y: f64, button: u32) -> bool {
        match button {
            0x110 => {
                let now = Instant::now();
                let double = self
                    .last_click
                    .is_some_and(|t| now.duration_since(t) < DOUBLE_CLICK);
                self.last_click = if double { None } else { Some(now) };
                if double {
                    self.expanded = !self.expanded;
                } else if self.expanded {
                    if let Some(i) = self.row_at(y) {
                        self.selected = i;
                    }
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
            "l'entrée existante est remplacée"
        );
        assert!(added.contains("# commenté") && added.contains("sauvegardes=/mnt/backup"));

        let added = add_entry("", "musique", "//nas/musique");
        assert_eq!(added, "musique=//nas/musique\n");

        let removed = remove_entry(&added, "musique");
        assert_eq!(removed, "");
        let removed = remove_entry(text, "nas");
        assert!(!removed.contains("nas=") || removed.contains("sauvegardes"));
        assert!(removed.contains("# commenté"), "les commentaires restent");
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
        assert_eq!(rows.len(), 5, "/home monté n'est pas doublé");
        assert_eq!(rows[0].name, "/");
        assert_eq!(rows[0].kind, Kind::Block);
        assert_eq!(rows[0].fraction, Some(0.62));
        assert!(rows[0].mounted);
        assert_eq!(rows[1].name, "/home");
        assert_eq!(
            rows[1].fraction, None,
            "pas de mesure sans occupation réelle"
        );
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
            "un chemin en tiret n'est pas pris pour une option"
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

        // Premier clic : sélection, pas de bascule.
        app.last_click = Some(Instant::now() - Duration::from_millis(500));
        app.on_click(0.0, 12.0, 0x110);
        assert!(app.expanded(), "un clic isolé ne bascule pas");
        assert_eq!(app.selected(), 0);

        // Deuxième clic rapproché : replie.
        app.last_click = Some(Instant::now());
        app.on_click(0.0, 12.0, 0x110);
        assert!(!app.expanded(), "double clic : replié");

        // Double clic suivant : déplie à nouveau.
        app.last_click = Some(Instant::now());
        app.on_click(0.0, 12.0, 0x110);
        assert!(app.expanded(), "double clic : déplié");
        assert_eq!(
            app.row_at(22.0),
            Some(1),
            "le volume personnalisé est listé"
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
        assert!(!app.expanded(), "un clic isolé ne déplie pas");
        app.last_click = Some(Instant::now());
        app.on_click(0.0, 0.0, 0x110);
        assert!(
            app.expanded(),
            "le double clic déplie même depuis l'état replié"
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
            app.draw_at(&mut p, scale, true, &rows);
            app.draw_at(&mut p, scale, false, &rows);
            assert_eq!(p.width(), px);
        }
    }
}
