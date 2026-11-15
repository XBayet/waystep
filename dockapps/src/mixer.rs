// SPDX-License-Identifier: GPL-3.0-or-later
//! Mixeur audio, d'après wmix. Interroge le système de son via `pactl`
//! (PipeWire, PulseAudio) ou, à défaut, `amixer` (ALSA) ; pas de dépendance
//! native. Clic gauche : muet ; clic du milieu : -5 % ; clic droit : +5 %.
//!
//! ## Place dans l'ensemble
//!
//! Le binaire `src/bin/waystep-mixer.rs` lance un [`Mixer`] via
//! [`crate::launch`]. Plutôt que de se lier aux bibliothèques C de
//! PipeWire ou d'ALSA, la dock-app lance les outils en ligne de commande
//! et lit leur sortie texte : c'est plus lent, mais le binaire reste simple
//! et sans dépendance système. Les analyseurs de sortie (`parse_*`) sont
//! des fonctions pures, testées sur des sorties réelles recopiées.
//!
//! Le volume est relu toutes les trois secondes, car il peut être modifié
//! par d'autres programmes (touches multimédia, autre mixeur).
//!
//! ## Notions Rust rencontrées
//!
//! - `std::process::Command` : lancement d'un programme externe et
//!   récupération de sa sortie.
//! - Chaînes d'itérateurs (`split_whitespace().find_map(…)`) : on décrit la
//!   recherche sans boucle explicite, et elle s'arrête au premier résultat.
//! - `match` sur un couple `(percent, muted)` pour traiter ensemble deux
//!   résultats optionnels.
//! - `Option::take()` : sort la valeur d'un `Option` en y laissant `None`.

use std::process::Command;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

///
/// `Pactl` sert pour PipeWire comme pour PulseAudio (PipeWire fournit un
/// serveur compatible PulseAudio) ; `Amixer` parle directement à ALSA, la
/// couche son du noyau.
/// Backend de contrôle du volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Pactl,
    Amixer,
}

/// État du volume : pourcentage (0–100) et sourdine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    pub percent: u32,
    pub muted: bool,
}

/// Premier pourcentage « NN% » d'une sortie `pactl get-sink-volume`.
///
/// Le premier mot terminé par `%` est retenu, c'est-à-dire le volume du
/// premier canal (gauche). `find_map` applique `strip_suffix` à chaque mot
/// et s'arrête au premier qui réussit.
pub fn parse_pactl_volume(out: &str) -> Option<u32> {
    out.split_whitespace()
        .find_map(|t| t.strip_suffix('%'))
        .and_then(|t| t.parse::<u32>().ok())
}

/// « Mute: yes|no » d'une sortie `pactl get-sink-mute`.
///
/// L'opérateur `?` après `find` renvoie `None` immédiatement si aucune
/// ligne ne contient « Mute: » ; sinon on poursuit avec la ligne trouvée.
pub fn parse_pactl_mute(out: &str) -> Option<bool> {
    let line = out.lines().find(|l| l.contains("Mute:"))?;
    Some(line.contains("yes"))
}

/// « [72%] [on] » d'une sortie `amixer get Master`.
///
/// On découpe sur `[`, on garde ce qui précède le `]` suivant, et on prend
/// le premier morceau terminé par `%`. La sourdine se lit à la présence de
/// `[off]`. Un volume illisible vaut 0 plutôt qu'une erreur.
pub fn parse_amixer(out: &str) -> Volume {
    let percent = out
        .split('[')
        .filter_map(|t| t.split(']').next())
        .find_map(|t| t.strip_suffix('%'))
        .and_then(|t| t.parse::<u32>().ok())
        .unwrap_or(0);
    Volume {
        percent,
        muted: out.contains("[off]"),
    }
}

/// Mixeur : volume du flux de sortie par défaut.
///
/// `backend` vaut `None` tant qu'aucun relevé n'a réussi ; on essaie alors
/// `pactl` en premier. `volume` vaut `None` si aucun outil n'a répondu.
pub struct Mixer {
    text: TextRenderer,
    backend: Option<Backend>,
    volume: Option<Volume>,
}

impl Mixer {
    /// Dock-app réelle ; le premier relevé a lieu au premier `tick`.
    pub fn new() -> Self {
        Mixer {
            text: TextRenderer::new(),
            backend: None,
            volume: None,
        }
    }

    /// État figé (galerie, tests) : pas d'appel système.
    pub fn preset(volume: Volume) -> Self {
        Mixer {
            text: TextRenderer::new(),
            backend: Some(Backend::Pactl),
            volume: Some(volume),
        }
    }

    /// Lance `pactl` ou `amixer` avec `args` et renvoie sa sortie standard,
    /// ou `None` si le programme est introuvable ou sort en erreur. Les
    /// arguments sont empruntés (`&[&str]`) : la fonction n'a pas besoin
    /// de les posséder pour les transmettre.
    fn run(backend: Backend, args: &[&str]) -> Option<String> {
        let (cmd, rest) = match backend {
            Backend::Pactl => ("pactl", args),
            Backend::Amixer => ("amixer", args),
        };
        // Sortie en anglais : pactl traduit « Mute: yes » (« Sourdine : oui »).
        Command::new(cmd)
            .args(rest)
            .env("LC_ALL", "C")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// Releve le volume ; garde le dernier état connu en cas d'échec.
    ///
    /// Appelée par `tick` toutes les trois secondes, et après chaque réglage.
    /// Avec `pactl`, il faut deux commandes (volume et sourdine) ; si l'une
    /// échoue, on tente `amixer`. Le backend n'est mémorisé qu'après un
    /// relevé réussi. Renvoie `true` si l'état a changé.
    /// Lit le volume du backend donné.
    fn read(backend: Backend) -> Option<Volume> {
        match backend {
            Backend::Pactl => {
                let percent = Self::run(Backend::Pactl, &["get-sink-volume", "@DEFAULT_SINK@"])
                    .as_deref()
                    .and_then(parse_pactl_volume);
                let muted = Self::run(Backend::Pactl, &["get-sink-mute", "@DEFAULT_SINK@"])
                    .as_deref()
                    .and_then(parse_pactl_mute);
                match (percent, muted) {
                    (Some(percent), Some(muted)) => Some(Volume { percent, muted }),
                    _ => None,
                }
            }
            Backend::Amixer => {
                Self::run(Backend::Amixer, &["-M", "get", "Master"]).map(|out| parse_amixer(&out))
            }
        }
    }

    pub fn sample(&mut self) -> bool {
        let mut backend = self.backend.unwrap_or(Backend::Pactl);
        let mut volume = Self::read(backend);
        if volume.is_none() && backend == Backend::Pactl {
            // pactl absent ou sans serveur de son : essayer ALSA, et adopter
            // ce backend — y compris pour les réglages, sinon le repli ne
            // saurait jamais régler le volume.
            backend = Backend::Amixer;
            volume = Self::read(backend);
        }
        if volume.is_some() {
            self.backend = Some(backend);
        }
        let changed = volume != self.volume;
        self.volume = volume;
        changed
    }

    /// Règle le volume à `percent` (borné à 100) sur le backend courant,
    /// puis relit l'état réel : l'affichage reflète ce que le système a
    /// accepté, pas ce qu'on a demandé.
    fn set_percent(&mut self, percent: u32) {
        let percent = percent.clamp(0, 100);
        match self.backend.unwrap_or(Backend::Pactl) {
            Backend::Pactl => {
                Self::run(
                    Backend::Pactl,
                    &["set-sink-volume", "@DEFAULT_SINK@", &format!("{percent}%")],
                );
            }
            Backend::Amixer => {
                Self::run(
                    Backend::Amixer,
                    &["-M", "-q", "set", "Master", &format!("{percent}%")],
                );
            }
        }
        self.sample();
    }

    /// Inverse la sourdine sur le backend courant, puis relit l'état.
    fn toggle_mute(&mut self) {
        match self.backend.unwrap_or(Backend::Pactl) {
            Backend::Pactl => {
                Self::run(
                    Backend::Pactl,
                    &["set-sink-mute", "@DEFAULT_SINK@", "toggle"],
                );
            }
            Backend::Amixer => {
                Self::run(Backend::Amixer, &["-M", "-q", "set", "Master", "toggle"]);
            }
        }
        self.sample();
    }
}

impl Default for Mixer {
    fn default() -> Self {
        Self::new()
    }
}

/// Haut-parleur vu de face, avec ses ondes (ou sa croix de sourdine).
///
/// Le corps est un polygone (aimant puis pavillon) ; deux traits verticaux
/// figurent les ondes. En sourdine, le haut-parleur passe au rouge et les
/// ondes sont remplacées par une croix.
fn speaker(g: &mut Painter, cx: f32, cy: f32, muted: bool) {
    let body = if muted { color::RED } else { color::DIM };
    g.polygon(
        &[
            (cx - 8.0, cy - 3.0),
            (cx - 4.0, cy - 3.0),
            (cx + 1.0, cy - 8.0),
            (cx + 1.0, cy + 8.0),
            (cx - 4.0, cy + 3.0),
            (cx - 8.0, cy + 3.0),
        ],
        body,
    );
    if muted {
        g.line(cx + 2.0, cy - 6.0, cx + 10.0, cy + 6.0, 2.0, color::RED);
        g.line(cx + 10.0, cy - 6.0, cx + 2.0, cy + 6.0, 2.0, color::RED);
    } else {
        g.line(cx + 4.0, cy - 4.0, cx + 4.0, cy + 4.0, 1.2, color::DIM);
        g.line(cx + 7.0, cy - 7.0, cx + 7.0, cy + 7.0, 1.2, color::DIM);
    }
}

/// Contrat avec le SDK : relevé toutes les trois secondes, réglages au clic.
impl DockApp for Mixer {
    fn app_id(&self) -> String {
        "waystep-mixer".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(3))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        // Les boutons arrivent avec leurs codes du noyau Linux (evdev) :
        // 0x110 gauche, 0x111 droit, 0x112 milieu. Le volume courant est
        // retiré (`take`) avant le réglage ; sans état connu, on part de 50 %.
        // `saturating_sub` évite de passer sous zéro sur un entier non signé.
        match button {
            0x110 => self.toggle_mute(),
            0x111 => {
                let v = self.volume.take();
                self.set_percent(v.map_or(50, |v| v.percent + 5));
            }
            0x112 => {
                let v = self.volume.take();
                self.set_percent(v.map_or(50, |v| v.percent.saturating_sub(5)));
            }
            _ => {}
        }
        true
    }

    /// Dessine le haut-parleur, une barre de volume (verte, rouge en
    /// sourdine) et le pourcentage. Sans relevé réussi, seul le haut-parleur
    /// est dessiné, avec le libellé `no_audio` de la langue courante.
    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some(v) = self.volume else {
            speaker(&mut g, 32.0, 26.0, false);
            let label = crate::i18n::Lang::from_env();
            g.text(
                label.no_audio(),
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                52.0,
                Align::Center,
            );
            return;
        };
        speaker(&mut g, 32.0, 24.0, v.muted);
        g.bar(
            INNER.x + 2.0,
            40.0,
            INNER.w - 4.0,
            6.0,
            v.percent as f32 / 100.0,
            if v.muted { color::RED } else { color::GREEN },
        );
        g.text(
            &format!("{} %", v.percent),
            9.0,
            true,
            if v.muted { color::RED } else { color::INK },
            INNER.x,
            INNER.w,
            54.0,
            Align::Center,
        );
    }
}

/// Tests : analyse des sorties `pactl` et `amixer`, et robustesse des clics
/// sans système de son.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pactl_outputs_are_parsed() {
        let out =
            "Volume: front-left: 45678 /  70% / -9.29 dB,   front-right: 45678 /  70% / -9.29 dB";
        assert_eq!(parse_pactl_volume(out), Some(70));
        assert_eq!(parse_pactl_mute("Mute: no\n"), Some(false));
        assert_eq!(parse_pactl_mute("Mute: yes\n"), Some(true));
        assert_eq!(parse_pactl_volume("pas de pourcent"), None);
    }

    #[test]
    fn amixer_output_is_parsed() {
        let out =
            "  Front Left: Playback 65536 [72%] [on]\n  Front Right: Playback 65536 [72%] [on]\n";
        assert_eq!(
            parse_amixer(out),
            Volume {
                percent: 72,
                muted: false
            }
        );
        assert_eq!(
            parse_amixer("[45%] [off]"),
            Volume {
                percent: 45,
                muted: true
            }
        );
    }

    /// Garantit que les clics ne paniquent pas quand aucun outil ne répond
    /// (ce qui est le cas dans l'environnement de test).
    #[test]
    fn clicks_stay_coherent_without_audio_backend() {
        // Ni pactl ni amixer utiles : les clics ne paniquent pas et l'état
        // retombe sur « inconnu ».
        let mut m = Mixer::preset(Volume {
            percent: 60,
            muted: false,
        });
        m.backend = None;
        for button in [0x110, 0x111, 0x112, 0x113] {
            assert!(m.on_click(0.0, 0.0, button));
        }
        assert_eq!(m.volume, None);
    }
}
