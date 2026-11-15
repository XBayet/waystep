// SPDX-License-Identifier: GPL-3.0-or-later
//! Surveillance d'hôtes, d'après wmnetmon : une lumière verte par hôte
//! joignable, rouge sinon — joignabilité testée par connexion TCP, un clic
//! relance la vérification.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

/// Délai de connexion, en secondes.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Hôtes surveillés par défaut (résolveurs publics).
const DEFAULT_HOSTS: [&str; 2] = ["1.1.1.1:53", "8.8.8.8:53"];

/// Ajoute le port 53 par défaut (annoncé par `--help`) à un hôte qui n'en
/// donne pas — sinon `to_socket_addrs` échouerait et l'hôte resterait rouge.
pub fn with_default_port(host: &str) -> String {
    if host.contains(':') {
        host.to_owned()
    } else {
        format!("{host}:53")
    }
}

/// Analyse des arguments `--host H[:P]` (port 53 par défaut), ou des hôtes
/// par défaut.
pub fn hosts_from_args(args: &[String]) -> Vec<String> {
    let mut hosts = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--host" {
            if let Some(h) = it.next() {
                hosts.push(h.clone());
                hosts.push(with_default_port(h));
            }
        }
    }
    if hosts.is_empty() {
        hosts = DEFAULT_HOSTS.iter().map(|h| h.to_string()).collect();
    }
    hosts.truncate(6);
    hosts
}

/// État d'un hôte : jamais vérifié, joignable ou injoignable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Unknown,
    Up,
    Down,
}

impl State {
    /// Couleur de la lumière.
    pub fn color(self) -> Rgba {
        match self {
            State::Unknown => color::DIM,
            State::Up => color::GREEN,
            State::Down => color::RED,
        }
    }
}

/// Tente une connexion TCP, avec délai d'attente.
pub fn probe(host: &str) -> State {
    let mut addrs = match host.to_socket_addrs() {
        Ok(a) => a,
        Err(_) => return State::Down,
    };
    match addrs.find_map(|a| TcpStream::connect_timeout(&a, TIMEOUT).ok()) {
        Some(_) => State::Up,
        None => State::Down,
    }
}

/// Lumières de disponibilité.
pub struct NetMon {
    text: TextRenderer,
    hosts: Vec<String>,
    states: Vec<State>,
    /// Résultats du cycle de vérification en cours (fils de fond).
    rx: Option<Receiver<(usize, State)>>,
    /// Résultats encore attendus du cycle en cours.
    pending: usize,
}

impl NetMon {
    pub fn new(hosts: Vec<String>) -> Self {
        let n = hosts.len();
        NetMon {
            text: TextRenderer::new(),
            hosts,
            states: vec![State::Unknown; n],
            rx: None,
            pending: 0,
        }
    }

    /// Version de test ou d'embarquement : états fournis directement.
    pub fn preset(states: Vec<State>) -> Self {
        NetMon {
            text: TextRenderer::new(),
            hosts: Vec::new(),
            states,
        }
    }

    /// Relance la vérification de tous les hôtes.
    pub fn check(&mut self) {
        self.states = self.hosts.iter().map(|h| probe(h)).collect();
            rx: None,
            pending: 0,
        }
    }

    /// Relance la vérification de tous les hôtes, chacun dans son fil de
    /// fond : un appel lent (résolution DNS, connexion qui traîne) ne bloque
    /// jamais l'interface ni les clics. Un cycle en cours n'est pas doublé.
    pub fn check(&mut self) {
        if self.pending > 0 {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.pending = self.hosts.len();
        for (i, host) in self.hosts.clone().into_iter().enumerate() {
            let tx = tx.clone();
            thread::spawn(move || {
                let _ = tx.send((i, probe(&host)));
            });
        }
    }

    /// Récupère les résultats arrivés depuis le dernier passage.
    pub fn collect(&mut self) {
        let Some(rx) = &self.rx else {
            return;
        };
        while let Ok((i, s)) = rx.try_recv() {
            if let Some(st) = self.states.get_mut(i) {
                *st = s;
            }
            self.pending = self.pending.saturating_sub(1);
        }
        if self.pending == 0 {
            self.rx = None;
        }
    }

    /// États courants (tests, galerie).
    pub fn states(&self) -> &[State] {
        &self.states
    }

    /// Lumières disposées en deux colonnes de trois rangées.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, states: &[State]) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        for (i, &s) in states.iter().take(6).enumerate() {
            let (x, y) = (
                INNER.x + 12.0 + (i % 2) as f32 * 26.0,
                INNER.y + 9.0 + (i / 2) as f32 * 16.0,
            );
            g.disc(x, y, 5.0, color::TRACK);
            g.disc(x, y, 3.5, s.color());
        }
    }
}

impl DockApp for NetMon {
    fn app_id(&self) -> String {
        "waystep-netmon".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(5))
    }

    fn tick(&mut self) -> bool {
        self.check();
        self.collect();
        if self.pending == 0 {
            self.check();
        }
        true
    }

    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        if button == 0x110 {
            self.collect();
            self.check();
            true
        } else {
            false
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let states = self.states.clone();
        self.draw_at(canvas, scale, &states);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{render, rgb, SCALES};

    #[test]
    fn hosts_are_parsed_from_the_arguments() {
        let args: Vec<String> = ["--host", "localhost:22", "--host", "example.org"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            hosts_from_args(&args),
            vec!["localhost:22", "example.org:53"]
        );
        assert_eq!(hosts_from_args(&[]), vec!["1.1.1.1:53", "8.8.8.8:53"]);
        assert_eq!(with_default_port("example.org"), "example.org:53");
        assert_eq!(with_default_port("example.org:80"), "example.org:80");
        let many: Vec<String> = (0..9)
            .flat_map(|i| vec!["--host".to_string(), format!("h{i}:80")])
            .collect();
        assert_eq!(hosts_from_args(&many).len(), 6, "six lumières au plus");
    }

    #[test]
    fn lights_are_green_red_or_dim() {
        assert_eq!(State::Up.color(), color::GREEN);
        assert_eq!(State::Down.color(), color::RED);
        assert_eq!(State::Unknown.color(), color::DIM);
    }

    #[test]
    fn checks_run_in_the_background() {
        // Port 1 de l'hôte local : fermé, échec immédiat. La vérification ne
        // bloque pas l'appelant et le résultat arrive par collect().
        let mut app = NetMon::new(vec!["127.0.0.1:1".into()]);
        app.check();
        for _ in 0..500 {
            app.collect();
            if app.states()[0] != State::Unknown {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.states()[0], State::Down);
        assert_eq!(app.pending, 0);
    }

    #[test]
    fn states_show_as_colored_lights() {
        let mut app = NetMon::preset(vec![State::Up, State::Down, State::Unknown]);
        let states = app.states().to_vec();
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(&mut p, scale, &states);
            let s = scale as f32;
            let up = rgb(&p, (19.0 * s) as u32, (15.0 * s) as u32);
            let down = rgb(&p, (45.0 * s) as u32, (15.0 * s) as u32);
            assert_eq!(
                up,
                (color::GREEN.0, color::GREEN.1, color::GREEN.2),
                "lumière verte, scale {scale}"
            );
            assert_eq!(
                down,
                (color::RED.0, color::RED.1, color::RED.2),
                "lumière rouge, scale {scale}"
            );
        }
    }

    #[test]
    fn draws_at_every_scale() {
        let mut app = NetMon::new(hosts_from_args(&[]));
        for scale in SCALES {
            let p = render(&mut app, scale);
            assert_eq!(p.width(), (64.0 * scale).round() as u32);
        }
    }
}
