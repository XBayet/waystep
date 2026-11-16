// SPDX-License-Identifier: GPL-3.0-or-later
//! Stopwatch and countdown, after wmtimer. Without an argument, it is a
//! stopwatch; with `--minutes` or `--seconds`, a countdown. Left click to
//! start or pause, right click to reset.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-timer.rs` reads the duration with
//! [`limit_from_args`], then launches a [`Timer`] through [`crate::launch`].
//!
//! Measurement relies on `std::time::Instant`, a monotonic clock: it never
//! goes backwards, even if the system time is corrected (NTP, manual
//! change). The measured time is the sum of an accumulated duration
//! (`elapsed`, frozen at each pause) and the time elapsed since the last
//! start (`base`). The SDK calls `tick` every second; a redraw only happens
//! if the displayed second changes.
//!
//! ## Rust notions met here
//!
//! - `let … else` to skip an argument that is not followed by a number.
//! - `bool::then_some`: turns a condition into an `Option`.
//! - Struct update syntax `..Timer::new()`: you specify a few fields, the
//!   others come from an existing value.
//! - Saturating operations (`saturating_sub`): a subtraction of durations
//!   that stops at zero instead of panicking.

use std::time::{Duration, Instant};

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

/// "MM:SS" display, or "H:MM:SS" beyond one hour.
///
/// `{:02}` pads on the left with a zero to two digits.
pub fn label(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// Countdown limit from the arguments (`--minutes`, `--seconds`).
///
/// Both options add up (`--minutes 1 --seconds 30` gives 90 s). Returns
/// `None` if no valid option is found: the binary then launches a
/// stopwatch.
pub fn limit_from_args(args: &[String]) -> Option<Duration> {
    let mut limit = Duration::ZERO;
    let mut found = false;
    for (i, a) in args.iter().enumerate() {
        let Some(n) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        if a == "--minutes" {
            limit += Duration::from_secs(n * 60);
            found = true;
        } else if a == "--seconds" {
            limit += Duration::from_secs(n);
            found = true;
        }
    }
    found.then_some(limit)
}

/// Display colours.
const INK_RUNNING: Rgba = Rgba::rgb(130, 220, 255);
const FINISHED: Rgba = Rgba::rgb(255, 110, 100);

/// Stopwatch or countdown.
///
/// Fields: `limit` is the countdown duration (`None` for the stopwatch);
/// `running` tells whether the measurement is advancing; `base` is the
/// instant of the last start, `None` when stopped; `elapsed` accumulates
/// the previous runs; `shown` remembers the second displayed at the last
/// `tick`, to redraw only when it changes.
pub struct Timer {
    text: TextRenderer,
    pub mode: Mode,
    limit: Option<Duration>,
    running: bool,
    base: Option<Instant>,
    elapsed: Duration,
    shown: Option<u64>,
}

/// Measurement mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Chrono,
    Countdown,
}

impl Timer {
    /// Stopwatch stopped at zero.
    pub fn new() -> Self {
        Timer {
            text: TextRenderer::new(),
            mode: Mode::Chrono,
            limit: None,
            running: false,
            base: None,
            elapsed: Duration::ZERO,
            shown: None,
        }
    }

    /// Countdown of the given duration.
    pub fn countdown(limit: Duration) -> Self {
        Timer {
            mode: Mode::Countdown,
            limit: Some(limit),
            ..Timer::new()
        }
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// Duration measured at this instant (accumulated + current run).
    ///
    /// `map_or` handles the stopped case (`base` is `None`, nothing to add)
    /// without an explicit `if`.
    pub fn measured(&self) -> Duration {
        self.elapsed + self.base.map_or(Duration::ZERO, |b| b.elapsed())
    }

    /// Remaining time of a countdown; `None` in stopwatch mode.
    pub fn remaining(&self) -> Option<Duration> {
        self.limit.map(|l| l.saturating_sub(self.measured()))
    }

    /// Draws for a given measurement (tests, gallery).
    ///
    /// Shows the elapsed time (stopwatch) or the remaining time (countdown).
    /// Colour: red when the countdown is over, bright while running, dimmed
    /// when paused. In countdown mode, a bar shows the share of time already
    /// used up.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, measured: Duration) {
        let limit = self.limit.unwrap_or(Duration::MAX);
        let finished = self.mode == Mode::Countdown && measured >= limit;
        let value = match self.mode {
            Mode::Countdown => limit.saturating_sub(measured),
            Mode::Chrono => measured,
        };
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let size = if value.as_secs() >= 3600 { 10.0 } else { 13.0 };
        let c = if finished {
            FINISHED
        } else if self.running {
            INK_RUNNING
        } else {
            color::DIM
        };
        g.text(
            &label(value),
            size,
            true,
            c,
            INNER.x,
            INNER.w,
            27.0,
            Align::Center,
        );
        if self.mode == Mode::Countdown {
            let fraction = (measured.as_secs_f64() / limit.as_secs_f64()).clamp(0.0, 1.0) as f32;
            g.bar(INNER.x, 42.0, INNER.w, 3.0, fraction, c);
        }
    }
}

impl Default for Timer {
    fn default() -> Self {
        Self::new()
    }
}

/// Contract with the SDK: `tick` every second (no effect when stopped),
/// clicks to control the measurement.
impl DockApp for Timer {
    fn app_id(&self) -> String {
        "waystep-timer".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn tick(&mut self) -> bool {
        // When stopped, nothing moves: no redraw.
        if !self.running {
            return false;
        }
        let measured = self.measured();
        // Countdown reached: freeze the measurement exactly on the limit and
        // stop, with one last redraw (red display).
        if self.mode == Mode::Countdown && measured >= self.limit.unwrap_or(Duration::ZERO) {
            self.elapsed = self.limit.unwrap_or(Duration::ZERO);
            self.base = None;
            self.running = false;
            return true;
        }
        // Otherwise, redraw only when the displayed second changes.
        let s = measured.as_secs();
        let changed = self.shown != Some(s);
        self.shown = Some(s);
        changed
    }

    fn on_click(&mut self, _x: f64, _y: f64, button: u32) -> bool {
        // Linux kernel (evdev) button codes: 0x110 (left) starts or pauses;
        // 0x111 (right) resets. On pause, the time run so far is added to
        // `elapsed` and `base` is cleared.
        match button {
            0x110 => {
                if self.running {
                    self.elapsed = self.measured();
                    self.base = None;
                    self.running = false;
                } else {
                    self.running = true;
                    self.base = Some(Instant::now());
                }
                true
            }
            0x111 => {
                self.running = false;
                self.base = None;
                self.elapsed = Duration::ZERO;
                self.shown = None;
                true
            }
            _ => false,
        }
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let measured = self.measured();
        self.draw_at(canvas, scale, measured);
    }
}

/// Tests: formatting, argument parsing, start / pause / reset cycle,
/// countdown stop and colours.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    #[test]
    fn labels() {
        assert_eq!(label(Duration::ZERO), "00:00");
        assert_eq!(label(Duration::from_secs(83)), "01:23");
        assert_eq!(label(Duration::from_secs(3_723)), "1:02:03");
    }

    #[test]
    fn limit_is_read_from_the_arguments() {
        assert_eq!(limit_from_args(&[]), None);
        assert_eq!(
            limit_from_args(&["--minutes".into(), "5".into()]),
            Some(Duration::from_secs(300))
        );
        assert_eq!(
            limit_from_args(&[
                "--minutes".into(),
                "1".into(),
                "--seconds".into(),
                "30".into()
            ]),
            Some(Duration::from_secs(90))
        );
        assert_eq!(limit_from_args(&["--minutes".into(), "abc".into()]), None);
    }

    /// The start is backdated by 5 s by modifying `base` directly, to test
    /// without waiting.
    #[test]
    fn clicks_start_pause_and_reset() {
        let mut t = Timer::new();
        assert_eq!(t.mode, Mode::Chrono);
        assert!(!t.running());
        t.on_click(0.0, 0.0, 0x110);
        assert!(t.running());
        t.base = Some(Instant::now() - Duration::from_secs(5));
        t.on_click(0.0, 0.0, 0x110);
        assert!(!t.running());
        assert_eq!(t.measured().as_secs(), 5);
        t.on_click(0.0, 0.0, 0x111);
        assert_eq!(t.measured(), Duration::ZERO, "remise à zéro au clic droit");
    }

    /// Ensures that an overrun countdown stops exactly on the limit, and no
    /// longer asks for a redraw afterwards.
    #[test]
    fn countdown_stops_at_the_limit() {
        let mut t = Timer::countdown(Duration::from_secs(90));
        assert_eq!(t.mode, Mode::Countdown);
        assert_eq!(t.remaining(), Some(Duration::from_secs(90)));
        t.running = true;
        t.base = Some(Instant::now() - Duration::from_secs(100));
        assert!(t.tick());
        assert!(!t.running());
        assert_eq!(t.measured(), Duration::from_secs(90));
        assert_eq!(t.remaining(), Some(Duration::ZERO));
        assert!(!t.tick());
    }

    #[test]
    fn paused_timer_does_not_tick() {
        let mut t = Timer::new();
        assert!(!t.tick());
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut t = Timer::countdown(Duration::from_secs(90));
            t.running = true;
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            t.draw_at(&mut p, scale, Duration::from_secs(45));
        }
    }

    /// The bar takes the bright colour while running, red once the limit is
    /// passed.
    #[test]
    fn finished_countdown_is_red() {
        let mut running = Timer::countdown(Duration::from_secs(60));
        running.running = true;
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        running.draw_at(&mut p, 1.0, Duration::from_secs(30));
        assert_eq!(rgb(&p, 8, 43), rgb_of(INK_RUNNING));
        let mut finished = Timer::countdown(Duration::from_secs(60));
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        finished.draw_at(&mut p, 1.0, Duration::from_secs(61));
        assert_eq!(rgb(&p, 8, 43), rgb_of(FINISHED));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
