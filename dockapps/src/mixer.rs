// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio mixer, after wmix. Queries the sound system through `pactl`
//! (PipeWire, PulseAudio) or, failing that, `amixer` (ALSA); no native
//! dependency. Left click: mute; middle click: -5 %; right click: +5 %.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-mixer.rs` launches a [`Mixer`] through
//! [`crate::launch`]. Rather than linking against the PipeWire or ALSA C
//! libraries, the dock-app runs the command-line tools and reads their text
//! output: it is slower, but the binary stays simple and free of system
//! dependencies. The output parsers (`parse_*`) are pure functions, tested
//! on real outputs copied verbatim.
//!
//! The volume is re-read every three seconds, because other programs can
//! change it (media keys, another mixer).
//!
//! ## Rust notions met here
//!
//! - `std::process::Command`: running an external program and collecting
//!   its output.
//! - Iterator chains (`split_whitespace().find_map(…)`): the search is
//!   described without an explicit loop, and it stops at the first result.
//! - `match` on a pair `(percent, muted)` to handle two optional results
//!   together.
//! - `Option::take()`: moves the value out of an `Option`, leaving `None`.

use std::process::Command;
use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, TextRenderer,
};

/// Volume control backend.
///
/// `Pactl` serves PipeWire as well as PulseAudio (PipeWire provides a
/// PulseAudio-compatible server); `Amixer` talks directly to ALSA, the
/// kernel's sound layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Pactl,
    Amixer,
}

/// Volume state: percentage (0–100) and mute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    pub percent: u32,
    pub muted: bool,
}

/// First "NN%" percentage of a `pactl get-sink-volume` output.
///
/// The first word ending in `%` is kept, that is the volume of the first
/// (left) channel. `find_map` applies `strip_suffix` to each word and stops
/// at the first one that succeeds.
pub fn parse_pactl_volume(out: &str) -> Option<u32> {
    out.split_whitespace()
        .find_map(|t| t.strip_suffix('%'))
        .and_then(|t| t.parse::<u32>().ok())
}

/// "Mute: yes|no" from a `pactl get-sink-mute` output.
///
/// The `?` operator after `find` returns `None` right away if no line
/// contains "Mute:"; otherwise we carry on with the line found.
pub fn parse_pactl_mute(out: &str) -> Option<bool> {
    let line = out.lines().find(|l| l.contains("Mute:"))?;
    Some(line.contains("yes"))
}

/// "[72%] [on]" from an `amixer get Master` output.
///
/// Split on `[`, keep what precedes the next `]`, and take the first piece
/// ending in `%`. Mute is read from the presence of `[off]`. An unreadable
/// volume counts as 0 rather than an error.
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

/// Mixer: volume of the default output stream.
///
/// `backend` is `None` as long as no reading has succeeded; `pactl` is then
/// tried first. `volume` is `None` if no tool answered.
pub struct Mixer {
    text: TextRenderer,
    backend: Option<Backend>,
    volume: Option<Volume>,
}

impl Mixer {
    /// Real dock-app; the first reading happens at the first `tick`.
    pub fn new() -> Self {
        Mixer {
            text: TextRenderer::new(),
            backend: None,
            volume: None,
        }
    }

    /// Frozen state (gallery, tests): no system call.
    pub fn preset(volume: Volume) -> Self {
        Mixer {
            text: TextRenderer::new(),
            backend: Some(Backend::Pactl),
            volume: Some(volume),
        }
    }

    /// Runs `pactl` or `amixer` with `args` and returns its standard output,
    /// or `None` if the program cannot be found or exits with an error. The
    /// arguments are borrowed (`&[&str]`): the function does not need to own
    /// them to pass them on.
    fn run(backend: Backend, args: &[&str]) -> Option<String> {
        // Unit tests never reach the system mixer: on a machine with a
        // sound server, they used to mute it and set it to 50 %.
        if cfg!(test) {
            return None;
        }
        let (cmd, rest) = match backend {
            Backend::Pactl => ("pactl", args),
            Backend::Amixer => ("amixer", args),
        };
        // Output in English: pactl translates "Mute: yes" ("Sourdine : oui").
        Command::new(cmd)
            .args(rest)
            .env("LC_ALL", "C")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// Reads the volume from the given backend.
    ///
    /// With `pactl`, two commands are needed (volume and mute); both must
    /// succeed for a reading to count.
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

    /// Reads the volume; returns `true` if the state changed.
    ///
    /// Called by `tick` every three seconds, and after each adjustment. If
    /// `pactl` fails, `amixer` is tried. The backend is only remembered
    /// after a successful reading. On failure, `volume` falls back to `None`
    /// ("unknown").
    pub fn sample(&mut self) -> bool {
        let mut backend = self.backend.unwrap_or(Backend::Pactl);
        let mut volume = Self::read(backend);
        if volume.is_none() && backend == Backend::Pactl {
            // pactl missing or no sound server: try ALSA and adopt that
            // backend — for adjustments too, otherwise the fallback could
            // never set the volume.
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

    /// Sets the volume to `percent` (capped at 100) on the current backend,
    /// then re-reads the actual state: the display reflects what the system
    /// accepted, not what was asked.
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

    /// Toggles mute on the current backend, then re-reads the state.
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

/// Speaker seen from the front, with its sound waves (or its mute cross).
///
/// The body is a polygon (magnet then cone); two vertical lines stand for
/// the waves. When muted, the speaker turns red and the waves are replaced
/// by a cross.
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

/// Contract with the SDK: reading every three seconds, adjustments on click.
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
        // Buttons arrive with their Linux kernel (evdev) codes: 0x110 left,
        // 0x111 right, 0x112 middle. The current volume is taken out
        // (`take`) before the adjustment; with no known state, we start from
        // 50 %. `saturating_sub` avoids going below zero on an unsigned
        // integer.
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

    /// Draws the speaker, a volume bar (green, red when muted) and the
    /// percentage. Without a successful reading, only the speaker is drawn,
    /// with the `no_audio` label in the current language.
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

/// Tests: parsing of `pactl` and `amixer` outputs, and robustness of clicks
/// without a sound system.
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
        assert_eq!(parse_pactl_volume("no percent"), None);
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

    /// Ensures that clicks do not panic when no tool answers (which is the
    /// case in the test environment).
    #[test]
    fn clicks_stay_coherent_without_audio_backend() {
        // Neither pactl nor amixer usable: clicks do not panic and the state
        // falls back to "unknown".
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
