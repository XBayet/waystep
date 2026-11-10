// SPDX-License-Identifier: GPL-3.0-or-later
//! Moniteurs système : processeur, mémoire, charge, disques, réseau,
//! batterie, température. Réécritures en Rust, dessinées en vectoriel, des
//! dock-apps classiques de Window Maker (wmcpuload, wmmemload, wmmon, wmfsm,
//! wmnet, wmbattery, wmgtemp).

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, level_color, Area, History, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::{
    i18n::Lang,
    sources::{self, Battery, BatteryStatus, CpuTimes, Iface, Mem, Sys, Temp},
};

/// Ligne d'en-tête : centre vertical, puis zone de graphe en dessous.
const HEADER_Y: f32 = 12.5;
const GRAPH: Area = Area {
    x: INNER.x,
    y: 20.0,
    w: INNER.w,
    h: 37.0,
};

/// En-tête commun : libellé discret à gauche, valeur en gras à droite.
fn header(g: &mut Painter, label: &str, value: &str, value_color: Rgba) {
    g.text(
        label,
        7.5,
        false,
        color::DIM,
        INNER.x,
        26.0,
        HEADER_Y,
        Align::Left,
    );
    g.text(
        value,
        11.0,
        true,
        value_color,
        INNER.x + 16.0,
        INNER.w - 16.0,
        HEADER_Y,
        Align::Right,
    );
}

/// Libellé discret centré, à la plus grande taille qui tient sur la largeur.
fn note(g: &mut Painter, text: &str, center_y: f32) {
    let size = g.fitting_size(text, &[7.5, 6.5, 5.5], false, INNER.w);
    g.text(
        text,
        size,
        false,
        color::DIM,
        INNER.x,
        INNER.w,
        center_y,
        Align::Center,
    );
}

fn percent(fraction: f32) -> String {
    format!("{:.0}%", (fraction * 100.0).clamp(0.0, 100.0))
}

// --- Processeur (wmcpuload, wmcore) ----------------------------------------------

/// Occupation du processeur : historique, ou une jauge par cœur après un clic.
pub struct Cpu {
    text: TextRenderer,
    sys: Sys,
    prev: Option<(CpuTimes, Vec<CpuTimes>)>,
    usage: f32,
    cores: Vec<f32>,
    history: History,
    per_core: bool,
}

impl Cpu {
    pub fn new(sys: Sys) -> Self {
        let mut cpu = Cpu {
            text: TextRenderer::new(),
            sys,
            prev: None,
            usage: 0.0,
            cores: Vec::new(),
            history: History::new(GRAPH.w as usize),
            per_core: false,
        };
        cpu.sample();
        cpu
    }

    pub fn sample(&mut self) {
        let Some(text) = self.sys.read("proc/stat") else {
            return;
        };
        let (Some(all), cores) = sources::parse_stat(&text) else {
            return;
        };
        if let Some((prev_all, prev_cores)) = &self.prev {
            self.usage = sources::cpu_usage(*prev_all, all);
            self.cores = cores
                .iter()
                .enumerate()
                .map(|(i, now)| {
                    prev_cores
                        .get(i)
                        .map_or(0.0, |p| sources::cpu_usage(*p, *now))
                })
                .collect();
            self.history.push(self.usage);
        } else {
            self.cores = vec![0.0; cores.len()];
        }
        self.prev = Some((all, cores));
    }
}

impl DockApp for Cpu {
    fn app_id(&self) -> String {
        "waystep-cpu".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        true
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.per_core = !self.per_core;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        header(&mut g, "CPU", &percent(self.usage), level_color(self.usage));
        if !self.per_core || self.cores.is_empty() {
            g.graph(GRAPH, self.history.iter(), color::INK, true);
            return;
        }
        // Une jauge verticale par cœur ; au-delà de 50 cœurs, une colonne d'un
        // point chacun pour les 50 premiers.
        let n = self.cores.len().min(GRAPH.w as usize);
        let slot = (GRAPH.w / n as f32).floor().max(1.0);
        let gap = if slot >= 3.0 { 1.0 } else { 0.0 };
        let left = GRAPH.x + ((GRAPH.w - slot * n as f32 + gap) / 2.0).floor();
        for (i, usage) in self.cores.iter().take(n).enumerate() {
            g.vbar(
                left + i as f32 * slot,
                GRAPH.y,
                slot - gap,
                GRAPH.h,
                *usage,
                level_color(*usage),
            );
        }
    }
}

// --- Mémoire (wmmemload) --------------------------------------------------------------

pub struct Memory {
    text: TextRenderer,
    sys: Sys,
    mem: Option<Mem>,
}

impl Memory {
    pub fn new(sys: Sys) -> Self {
        let mut m = Memory {
            text: TextRenderer::new(),
            sys,
            mem: None,
        };
        m.sample();
        m
    }

    /// Relève la mémoire ; renvoie vrai si l'affichage change.
    pub fn sample(&mut self) -> bool {
        let mem = self
            .sys
            .read("proc/meminfo")
            .and_then(|t| sources::parse_meminfo(&t));
        let shown = |m: &Option<Mem>| {
            m.map(|m| (percent(m.used_fraction()), m.swap_fraction().map(percent)))
        };
        let changed = shown(&mem) != shown(&self.mem);
        self.mem = mem;
        changed
    }
}

impl DockApp for Memory {
    fn app_id(&self) -> String {
        "waystep-mem".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let row = |g: &mut Painter, y: f32, label: &str, fraction: Option<f32>| {
            let value = fraction.map_or("—".to_owned(), percent);
            g.text(label, 7.5, false, color::DIM, INNER.x, 28.0, y, Align::Left);
            g.text(
                &value,
                10.0,
                true,
                color::INK,
                INNER.x + 20.0,
                INNER.w - 20.0,
                y,
                Align::Right,
            );
            let f = fraction.unwrap_or(0.0);
            g.bar(INNER.x, y + 7.5, INNER.w, 6.0, f, level_color(f));
        };
        let used = self.mem.map(|m| m.used_fraction());
        let swap = self.mem.and_then(|m| m.swap_fraction());
        row(&mut g, 13.0, "MEM", used);
        row(&mut g, 38.0, "SWAP", swap);
    }
}

// --- Charge moyenne (wmmon) -------------------------------------------------------------

pub struct Load {
    text: TextRenderer,
    sys: Sys,
    load: Option<[f32; 3]>,
    /// Nombre de processeurs : une charge égale à ce nombre remplit le graphe.
    cpus: usize,
    history: History,
}

impl Load {
    pub fn new(sys: Sys) -> Self {
        let cpus = sys
            .read("proc/stat")
            .map(|t| sources::parse_stat(&t).1.len())
            .unwrap_or(0)
            .max(1);
        let mut l = Load {
            text: TextRenderer::new(),
            sys,
            load: None,
            cpus,
            history: History::new(GRAPH.w as usize),
        };
        l.sample();
        l
    }

    pub fn sample(&mut self) {
        self.load = self
            .sys
            .read("proc/loadavg")
            .and_then(|t| sources::parse_loadavg(&t));
        if let Some(l) = self.load {
            self.history.push(l[0]);
        }
    }
}

impl DockApp for Load {
    fn app_id(&self) -> String {
        "waystep-load".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(5))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some([one, five, fifteen]) = self.load else {
            header(&mut g, "LOAD", "—", color::INK);
            return;
        };
        let saturation = one / self.cpus as f32;
        header(
            &mut g,
            "LOAD",
            &format!("{one:.2}"),
            level_color(saturation),
        );
        let top = (self.cpus as f32).max(self.history.max());
        let area = Area { h: 27.0, ..GRAPH };
        g.graph(area, self.history.iter().map(|v| v / top), color::INK, true);
        g.text(
            &format!("{five:.2}  {fifteen:.2}"),
            7.5,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            52.5,
            Align::Center,
        );
    }
}

// --- Disques (wmfsm) ------------------------------------------------------------------------

pub struct Disk {
    text: TextRenderer,
    lang: Lang,
    mounts: Vec<PathBuf>,
    current: usize,
    usage: Option<sources::DiskUsage>,
}

impl Disk {
    /// `mounts` : points de montage à afficher (clic pour passer au suivant).
    /// Liste vide : `/`, plus `/home` s'il est sur un autre système de fichiers.
    pub fn new(mounts: Vec<PathBuf>, lang: Lang) -> Self {
        let mounts = if mounts.is_empty() {
            default_mounts()
        } else {
            mounts
        };
        let mut d = Disk {
            text: TextRenderer::new(),
            lang,
            mounts,
            current: 0,
            usage: None,
        };
        d.sample();
        d
    }

    pub fn sample(&mut self) -> bool {
        let usage = self
            .mounts
            .get(self.current)
            .and_then(|m| sources::disk_usage(m));
        let changed = usage != self.usage;
        self.usage = usage;
        changed
    }
}

fn default_mounts() -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &str| std::fs::metadata(p).ok().map(|m| m.dev());
    let mut mounts = vec![PathBuf::from("/")];
    if let (Some(root), Some(home)) = (dev("/"), dev("/home")) {
        if root != home {
            mounts.push(PathBuf::from("/home"));
        }
    }
    mounts
}

impl DockApp for Disk {
    fn app_id(&self) -> String {
        "waystep-disk".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        if self.mounts.len() < 2 {
            return false;
        }
        self.current = (self.current + 1) % self.mounts.len();
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let name = self
            .mounts
            .get(self.current)
            .map(|m| m.display().to_string())
            .unwrap_or_default();
        note(&mut g, &name, 12.5);
        let Some(usage) = self.usage else {
            g.text(
                "—",
                14.0,
                true,
                color::INK,
                INNER.x,
                INNER.w,
                27.0,
                Align::Center,
            );
            return;
        };
        let f = usage.used_fraction();
        g.text(
            &percent(f),
            14.0,
            true,
            color::INK,
            INNER.x,
            INNER.w,
            27.0,
            Align::Center,
        );
        g.bar(INNER.x, 37.0, INNER.w, 6.0, f, level_color(f));
        let free = format!(
            "{} {}",
            sources::human(usage.available as f64),
            self.lang.free()
        );
        note(&mut g, &free, 51.0);
    }
}

// --- Réseau (wmnet, wmnd) ---------------------------------------------------------------------

pub struct Net {
    text: TextRenderer,
    sys: Sys,
    lang: Lang,
    /// Interface imposée (argument ou clic) ; sinon la plus active.
    wanted: Option<String>,
    prev: Option<Iface>,
    /// Débits en octets par seconde.
    rx_rate: f64,
    tx_rate: f64,
    history: History,
    names: Vec<String>,
}

impl Net {
    pub fn new(sys: Sys, wanted: Option<String>, lang: Lang) -> Self {
        let mut n = Net {
            text: TextRenderer::new(),
            sys,
            lang,
            wanted,
            prev: None,
            rx_rate: 0.0,
            tx_rate: 0.0,
            history: History::new(INNER.w as usize),
            names: Vec::new(),
        };
        n.update(0.0);
        n
    }

    /// Relève les compteurs ; `elapsed` : secondes depuis le relevé précédent.
    pub fn update(&mut self, elapsed: f64) {
        let ifaces = self
            .sys
            .read("proc/net/dev")
            .map(|t| sources::parse_net_dev(&t))
            .unwrap_or_default();
        self.names = ifaces
            .iter()
            .filter(|i| i.name != "lo")
            .map(|i| i.name.clone())
            .collect();
        let now = match &self.wanted {
            Some(name) => ifaces.iter().find(|i| &i.name == name),
            None => sources::busiest_iface(&ifaces),
        }
        .cloned();
        match (&self.prev, &now) {
            (Some(prev), Some(now)) if prev.name == now.name && elapsed > 0.0 => {
                // Un compteur qui recule (interface réinitialisée) donne 0, pas un pic.
                self.rx_rate = now.rx.saturating_sub(prev.rx) as f64 / elapsed;
                self.tx_rate = now.tx.saturating_sub(prev.tx) as f64 / elapsed;
                self.history.push((self.rx_rate + self.tx_rate) as f32);
            }
            _ => {
                self.rx_rate = 0.0;
                self.tx_rate = 0.0;
            }
        }
        self.prev = now;
    }
}

/// Dock-app réseau avec son horloge de relevé.
pub struct NetApp {
    pub net: Net,
    last: Instant,
}

impl NetApp {
    pub fn new(net: Net) -> Self {
        NetApp {
            net,
            last: Instant::now(),
        }
    }
}

impl DockApp for NetApp {
    fn app_id(&self) -> String {
        "waystep-net".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        let now = Instant::now();
        self.net.update(now.duration_since(self.last).as_secs_f64());
        self.last = now;
        true
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        let net = &mut self.net;
        if net.names.len() < 2 {
            return false;
        }
        let current = net.prev.as_ref().map(|i| i.name.as_str());
        let next = net
            .names
            .iter()
            .position(|n| Some(n.as_str()) == current)
            .map_or(0, |i| (i + 1) % net.names.len());
        net.wanted = Some(net.names[next].clone());
        net.prev = None;
        net.history = History::new(INNER.w as usize);
        net.update(0.0);
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.net.draw(canvas, scale);
    }
}

impl Net {
    pub fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some(iface) = &self.prev else {
            note(&mut g, self.lang.no_network(), 32.0);
            return;
        };
        note(&mut g, &iface.name, 11.5);
        // Réception (flèche vers le bas) puis émission (flèche vers le haut).
        let x = INNER.x + 1.0;
        g.polygon(&[(x, 20.0), (x + 6.0, 20.0), (x + 3.0, 25.0)], color::INK);
        g.text(
            &sources::human(self.rx_rate),
            9.5,
            true,
            color::INK,
            x + 8.0,
            INNER.w - 9.0,
            22.5,
            Align::Right,
        );
        g.polygon(&[(x, 36.0), (x + 6.0, 36.0), (x + 3.0, 31.0)], color::AMBER);
        g.text(
            &sources::human(self.tx_rate),
            9.5,
            true,
            color::AMBER,
            x + 8.0,
            INNER.w - 9.0,
            33.5,
            Align::Right,
        );
        // Débit total, à l'échelle du pic récent (au moins 1 Kio/s).
        let top = self.history.max().max(1024.0);
        let area = Area {
            y: 41.0,
            h: 16.0,
            ..GRAPH
        };
        g.graph(area, self.history.iter().map(|v| v / top), color::INK, true);
    }
}

// --- Batterie (wmbattery) -----------------------------------------------------------------------

pub struct BatteryApp {
    text: TextRenderer,
    sys: Sys,
    lang: Lang,
    battery: Option<Battery>,
}

impl BatteryApp {
    pub fn new(sys: Sys, lang: Lang) -> Self {
        let mut b = BatteryApp {
            text: TextRenderer::new(),
            sys,
            lang,
            battery: None,
        };
        b.sample();
        b
    }

    pub fn sample(&mut self) -> bool {
        let battery = sources::read_battery(&self.sys);
        let changed = battery != self.battery;
        self.battery = battery;
        changed
    }
}

/// Couleur d'un niveau de batterie : l'alerte vient quand il est bas.
fn battery_color(percent: u8) -> Rgba {
    match percent {
        0..=10 => color::RED,
        11..=30 => color::AMBER,
        _ => color::GREEN,
    }
}

impl DockApp for BatteryApp {
    fn app_id(&self) -> String {
        "waystep-battery".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Corps de la batterie et sa borne.
        let (x, y, w, h) = (13.0, 10.0, 34.0, 18.0);
        g.rect(x, y, w, h, color::DIM);
        g.rect(x + w, y + 5.0, 3.0, h - 10.0, color::DIM);
        g.rect(x + 1.5, y + 1.5, w - 3.0, h - 3.0, color::SCREEN);

        let Some(battery) = self.battery else {
            // Poste fixe : pas de batterie, alimentation secteur.
            g.text(
                "—",
                13.0,
                true,
                color::DIM,
                INNER.x,
                INNER.w,
                39.0,
                Align::Center,
            );
            note(&mut g, self.lang.mains(), 52.0);
            return;
        };
        let c = battery_color(battery.percent);
        let inner = w - 6.0;
        g.rect(
            x + 3.0,
            y + 3.0,
            inner * battery.percent as f32 / 100.0,
            h - 6.0,
            c,
        );
        if battery.status == BatteryStatus::Charging {
            // Éclair de charge par-dessus le niveau.
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            g.polygon(
                &[
                    (cx + 2.5, cy - 7.5),
                    (cx - 4.5, cy + 1.0),
                    (cx - 0.5, cy + 1.0),
                    (cx - 2.5, cy + 7.5),
                    (cx + 4.5, cy - 1.0),
                    (cx + 0.5, cy - 1.0),
                ],
                Rgba::rgb(255, 255, 255),
            );
        }
        g.text(
            &format!("{}%", battery.percent),
            13.0,
            true,
            c,
            INNER.x,
            INNER.w,
            39.0,
            Align::Center,
        );
        let status = match battery.status {
            BatteryStatus::Charging => self.lang.charging(),
            BatteryStatus::Discharging => self.lang.discharging(),
            BatteryStatus::Full => self.lang.full(),
            BatteryStatus::Idle => self.lang.plugged(),
        };
        note(&mut g, status, 52.0);
    }
}

// --- Température (wmgtemp) -----------------------------------------------------------------------

pub struct Temperature {
    text: TextRenderer,
    sys: Sys,
    lang: Lang,
    temp: Option<Temp>,
    history: History,
}

/// Plage du graphe, en °C.
const TEMP_MIN: f32 = 30.0;
const TEMP_MAX: f32 = 100.0;

impl Temperature {
    pub fn new(sys: Sys, lang: Lang) -> Self {
        let mut t = Temperature {
            text: TextRenderer::new(),
            sys,
            lang,
            temp: None,
            history: History::new(GRAPH.w as usize),
        };
        t.sample();
        t
    }

    pub fn sample(&mut self) {
        let temps = sources::read_temps(&self.sys);
        self.temp = sources::main_temp(&temps).cloned();
        if let Some(t) = &self.temp {
            self.history
                .push((t.celsius - TEMP_MIN) / (TEMP_MAX - TEMP_MIN));
        }
    }
}

fn temp_color(celsius: f32) -> Rgba {
    if celsius >= 85.0 {
        color::RED
    } else if celsius >= 70.0 {
        color::AMBER
    } else {
        color::GREEN
    }
}

impl DockApp for Temperature {
    fn app_id(&self) -> String {
        "waystep-temp".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }

    fn tick(&mut self) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some(temp) = &self.temp else {
            header(&mut g, "TEMP", "—", color::DIM);
            note(&mut g, self.lang.no_sensor(), 36.0);
            return;
        };
        let c = temp_color(temp.celsius);
        header(&mut g, "TEMP", &format!("{:.0}°", temp.celsius), c);
        let area = Area { h: 27.0, ..GRAPH };
        g.graph(area, self.history.iter(), c, true);
        note(&mut g, &temp.chip, 52.5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture, render, rgb, SCALES};

    const STAT_A: &str = "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 50 0 50 350 50 0 0 0 0 0\ncpu1 50 0 50 350 50 0 0 0 0 0\n";
    const STAT_B: &str = "cpu  200 0 150 800 150 0 0 0 0 0\ncpu0 150 0 100 350 50 0 0 0 0 0\ncpu1 50 0 50 450 100 0 0 0 0 0\n";

    #[test]
    fn cpu_samples_and_draws() {
        let sys = fixture("cpu", &[("proc/stat", STAT_A)]);
        let mut cpu = Cpu::new(sys.clone());
        assert_eq!(cpu.usage, 0.0);
        std::fs::write(sys.path("proc/stat"), STAT_B).unwrap();
        assert!(cpu.tick());
        assert_eq!(cpu.usage, 0.5);
        assert_eq!(cpu.cores, vec![1.0, 0.0]);
        for scale in SCALES {
            let p = render(&mut cpu, scale);
            let s = scale as f32;
            // Dernière colonne du graphe : 50 % → moitié basse allumée.
            let x = ((GRAPH.x + GRAPH.w - 0.5) * s) as u32;
            assert_eq!(
                rgb(&p, x, ((GRAPH.y + GRAPH.h - 2.0) * s) as u32),
                (130, 220, 255)
            );
            assert_eq!(rgb(&p, x, ((GRAPH.y + 2.0) * s) as u32), (46, 54, 64));
        }
        // Clic : une jauge par cœur ; le premier est plein (rouge), le second vide.
        assert!(cpu.on_click(0.0, 0.0, 0x110));
        let p = render(&mut cpu, 2.0);
        assert_eq!(rgb(&p, (GRAPH.x as u32 + 6) * 2, 60), (255, 110, 100));
        assert_eq!(rgb(&p, (GRAPH.x as u32 + 36) * 2, 60), (46, 54, 64));
    }

    #[test]
    fn memory_redraws_only_when_the_display_changes() {
        let info = "MemTotal: 16000000 kB\nMemAvailable: 4000000 kB\nSwapTotal: 8000000 kB\nSwapFree: 6000000 kB\n";
        let sys = fixture("mem", &[("proc/meminfo", info)]);
        let mut mem = Memory::new(sys.clone());
        assert!(!mem.tick(), "rien n'a changé");
        // Variation invisible à 1 % près : pas de redessin.
        std::fs::write(sys.path("proc/meminfo"), info.replace("4000000", "4000100")).unwrap();
        assert!(!mem.tick());
        std::fs::write(sys.path("proc/meminfo"), info.replace("4000000", "8000000")).unwrap();
        assert!(mem.tick());
        let p = render(&mut mem, 2.0);
        // Jauge MEM à 50 % : moitié gauche remplie (vert), moitié droite vide.
        assert_eq!(rgb(&p, 40, 46), (120, 230, 140));
        assert_eq!(rgb(&p, 100, 46), (46, 54, 64));
    }

    #[test]
    fn load_scales_to_the_cpu_count() {
        let sys = fixture(
            "load",
            &[
                ("proc/stat", STAT_A),
                ("proc/loadavg", "1.00 0.50 0.25 1/100 1\n"),
            ],
        );
        let mut load = Load::new(sys);
        assert_eq!(load.cpus, 2);
        assert_eq!(load.load, Some([1.0, 0.5, 0.25]));
        let p = render(&mut load, 2.0);
        // Charge 1 sur 2 processeurs : la colonne la plus récente monte à mi-hauteur.
        let x = ((GRAPH.x + GRAPH.w) * 2.0) as u32 - 1;
        assert_eq!(rgb(&p, x, ((GRAPH.y + 26.0) * 2.0) as u32), (130, 220, 255));
        assert_eq!(rgb(&p, x, ((GRAPH.y + 2.0) * 2.0) as u32), (46, 54, 64));
    }

    #[test]
    fn net_rates_and_counter_reset() {
        let dev = |rx: u64, tx: u64| {
            format!("header\nheader\n    lo: 9 1 0 0 0 0 0 0 9 1 0 0 0 0 0 0\n  eth0: {rx} 5 0 0 0 0 0 0 {tx} 3 0 0 0 0 0 0\n")
        };
        let sys = fixture("net", &[("proc/net/dev", &dev(1000, 500))]);
        let mut net = Net::new(sys.clone(), None, Lang::Fr);
        std::fs::write(sys.path("proc/net/dev"), dev(1000 + 4096, 500 + 1024)).unwrap();
        net.update(2.0);
        assert_eq!((net.rx_rate, net.tx_rate), (2048.0, 512.0));
        // Compteurs remis à zéro : débit nul, pas de pic.
        std::fs::write(sys.path("proc/net/dev"), dev(10, 10)).unwrap();
        net.update(1.0);
        assert_eq!((net.rx_rate, net.tx_rate), (0.0, 0.0));
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            net.draw(&mut p, scale);
            // Coin de l'écran, hors texte et graphe : fond LCD.
            let at = (8.5 * scale) as u32;
            assert_eq!(rgb(&p, at, at), (24, 28, 34), "scale {scale}");
        }
    }

    #[test]
    fn battery_states() {
        let sys = fixture(
            "batapp",
            &[
                ("sys/class/power_supply/BAT0/type", "Battery\n"),
                ("sys/class/power_supply/BAT0/capacity", "8\n"),
                ("sys/class/power_supply/BAT0/status", "Discharging\n"),
            ],
        );
        let mut b = BatteryApp::new(sys.clone(), Lang::Fr);
        assert_eq!(b.battery.unwrap().percent, 8);
        assert_eq!(battery_color(8), color::RED);
        assert_eq!(battery_color(25), color::AMBER);
        assert_eq!(battery_color(80), color::GREEN);
        assert!(!b.tick());
        std::fs::write(sys.path("sys/class/power_supply/BAT0/capacity"), "80\n").unwrap();
        assert!(b.tick());
        let p = render(&mut b, 2.0);
        // Niveau à 80 % : vert à gauche du corps, écran à l'extrémité droite.
        assert_eq!(rgb(&p, 40, 38), (120, 230, 140));
        assert_eq!(rgb(&p, 86, 38), (24, 28, 34));
        // Sans batterie : pas de panique, affichage « secteur ».
        let mut none = BatteryApp::new(fixture("nobatapp", &[]), Lang::Fr);
        assert!(none.battery.is_none());
        render(&mut none, 1.0);
    }

    #[test]
    fn temperature_with_and_without_sensor() {
        let sys = fixture(
            "tempapp",
            &[
                ("sys/class/hwmon/hwmon0/name", "k10temp\n"),
                ("sys/class/hwmon/hwmon0/temp1_input", "65000\n"),
                ("sys/class/hwmon/hwmon0/temp1_label", "Tctl\n"),
            ],
        );
        let mut t = Temperature::new(sys, Lang::Fr);
        assert_eq!(t.temp.as_ref().unwrap().celsius, 65.0);
        assert_eq!(temp_color(65.0), color::GREEN);
        assert_eq!(temp_color(75.0), color::AMBER);
        assert_eq!(temp_color(90.0), color::RED);
        let p = render(&mut t, 2.0);
        // 65 °C sur 30..100 : la colonne récente est allumée à mi-hauteur.
        let x = ((GRAPH.x + GRAPH.w) * 2.0) as u32 - 1;
        assert_eq!(rgb(&p, x, ((GRAPH.y + 26.0) * 2.0) as u32), (120, 230, 140));
        let mut none = Temperature::new(fixture("notempapp", &[]), Lang::Fr);
        assert!(none.temp.is_none());
        render(&mut none, 1.0);
    }

    #[test]
    fn disk_cycles_through_mounts() {
        let mut d = Disk::new(vec![PathBuf::from("/"), PathBuf::from("/tmp")], Lang::Fr);
        assert!(d.usage.is_some());
        assert!(d.on_click(0.0, 0.0, 0x110));
        assert_eq!(d.current, 1);
        assert!(d.on_click(0.0, 0.0, 0x110));
        assert_eq!(d.current, 0);
        // Un seul point de montage : le clic ne fait rien.
        let mut one = Disk::new(vec![PathBuf::from("/")], Lang::Fr);
        assert!(!one.on_click(0.0, 0.0, 0x110));
        // Chemin inexistant : affichage « — » sans panique.
        let mut missing = Disk::new(vec![PathBuf::from("/n/existe/pas")], Lang::Fr);
        assert!(missing.usage.is_none());
        for scale in SCALES {
            render(&mut d, scale);
            render(&mut missing, scale);
        }
    }
}
