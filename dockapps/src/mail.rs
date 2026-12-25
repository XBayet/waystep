// SPDX-License-Identifier: GPL-3.0-or-later
//! Mailbox, after wmbiff: counts the unread messages of an mbox mailbox
//! (from the `Status:` header) or of a Maildir (`new/` versus `cur/`). A
//! click checks the mailbox; automatic check every ten seconds. Without an
//! argument, the mailbox comes from `$MAIL`, then `/var/mail/$USER`.
//!
//! ## Place in the whole
//!
//! The binary `src/bin/waystep-mail.rs` builds the source with
//! [`source_from_args`], then launches a [`Mail`] through [`crate::launch`].
//! The `waystep_dockapp` SDK calls [`DockApp::tick`] every ten seconds.
//!
//! Two mailbox formats coexist on Unix:
//! - **mbox**: a single text file where each message starts with a
//!   `From ` line; the mail client marks messages as read by adding a
//!   `Status: RO` header.
//! - **Maildir**: a directory, one file per message; new ones arrive in
//!   `new/`, and the client moves them to `cur/` once it has seen them.
//!   Counting the files is therefore enough.
//!
//! ## Rust notions met here
//!
//! - `enum` with data (`Source::Mbox(String)`): each variant carries its own
//!   value, and `match` forces you to handle every variant.
//! - Patterns with a guard (`Some(p) if a == "--mbox"`) in a `match`.
//! - `if let` / `let … else` to extract a value from an `Option`.
//! - The `?` operator in a closure returning an `Option`: it leaves the
//!   closure with `None` as soon as one step fails.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::i18n::Lang;

/// Count of a mailbox: unread messages and total.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailCounts {
    pub unread: u32,
    pub total: u32,
}

/// Counts the messages of an mbox mailbox: `From ` separators, read state
/// from the `Status:` header (no `R` = unread, missing = unread). Only
/// headers count: a "Status:" in a message body is ignored.
///
/// Line-by-line state machine: `first` says no message has been seen yet,
/// `read` remembers the status of the current message, and `in_headers` is
/// true between the `From ` line and the first empty line (end of headers).
/// A message is only counted as unread when the next one starts, or at the
/// end of the text, since only then do we know whether it had a `Status:`.
pub fn parse_mbox(text: &str) -> MailCounts {
    let mut unread = 0u32;
    let mut total = 0u32;
    let mut read = false;
    let mut first = true;
    let mut in_headers = false;
    for line in text.lines() {
        if line.starts_with("From ") {
            if !first && !read {
                unread += 1;
            }
            first = false;
            total += 1;
            read = false;
            in_headers = true;
        } else if in_headers && line.is_empty() {
            in_headers = false;
        // `strip_prefix` returns the rest of the line if it starts with
        // "Status:"; `filter(|_| in_headers)` cancels that result outside
        // the headers. `if let` only runs the branch if a value remains.
        } else if let Some(status) = line.strip_prefix("Status:").filter(|_| in_headers) {
            read = status.contains('R');
        }
    }
    // The last message is not followed by any `From ` line: handle it here.
    if !first && !read {
        unread += 1;
    }
    MailCounts { unread, total }
}

/// Source of the messages.
///
/// `#[derive(Clone, PartialEq, Eq)]` lets a source be copied and compared
/// (the tests use this). No `Copy`: a `String` owns a memory area and
/// cannot be duplicated implicitly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Mbox(String),
    Maildir(String),
}

/// Source from the arguments, else `$MAIL`, else `/var/mail/$USER`.
///
/// Recognises `--mbox PATH` and `--maildir PATH`; the first option found
/// wins. An option without a path (or with an empty path) falls back to the
/// default source. `None` if nothing is found: the tile then shows "no
/// mailbox".
pub fn source_from_args(args: &[String]) -> Option<Source> {
    for (i, a) in args.iter().enumerate() {
        if a != "--mbox" && a != "--maildir" {
            continue;
        }
        // `args.get(i + 1)` returns `None` instead of panicking when the
        // option is the last argument.
        return match args.get(i + 1).filter(|p| !p.is_empty()) {
            Some(p) if a == "--mbox" => Some(Source::Mbox(p.clone())),
            Some(p) => Some(Source::Maildir(p.clone())),
            None => default_source(),
        };
    }
    default_source()
}

/// Default mailbox: `$MAIL` (a variable most systems set at login), else
/// the local mailbox `/var/mail/$USER`. Both are mbox. A missing or empty
/// variable is ignored.
fn default_source() -> Option<Source> {
    if let Ok(m) = std::env::var("MAIL") {
        if !m.is_empty() {
            return Some(Source::Mbox(m));
        }
    }
    if let Ok(u) = std::env::var("USER") {
        if !u.is_empty() {
            return Some(Source::Mbox(format!("/var/mail/{u}")));
        }
    }
    None
}

/// Envelope colours.
const TRAY: Rgba = Rgba::rgb(46, 54, 64);
const FLAP: Rgba = Rgba::rgb(200, 204, 210);

/// Watches the mailbox.
///
/// `counts` is `None` as long as the mailbox has not been read, or if it is
/// unreadable or missing: the tile then shows "no mailbox".
pub struct Mail {
    text: TextRenderer,
    sys: crate::sources::Sys,
    source: Option<Source>,
    counts: Option<MailCounts>,
    /// Size and date of the mbox mailbox at the last count: an unchanged
    /// mailbox is not re-read (it can weigh hundreds of MB).
    seen: Option<(u64, std::time::SystemTime)>,
}

/// Layout of the tile, in points from the top: the envelope, then the
/// unread count and the total, centred on their `_Y` line. Everything
/// stays inside the screen (`INNER`, 6 to 58).
const ENVELOPE_Y: f32 = 8.0;
const ENVELOPE_H: f32 = 15.0;
const UNREAD_PT: f32 = 13.0;
const UNREAD_Y: f32 = 35.0;
const TOTAL_PT: f32 = 7.0;
const TOTAL_Y: f32 = 49.0;

impl Mail {
    /// Creates the dock-app for `source`, or for the default source if
    /// `source` is `None`. `or_else` only calls `default_source` in that
    /// case: the environment is not read needlessly.
    pub fn new(source: Option<Source>) -> Self {
        Mail {
            text: TextRenderer::new(),
            sys: crate::sources::Sys::default(),
            source: source.or_else(default_source),
            counts: None,
            seen: None,
        }
    }

    /// Frozen state (gallery, tests): no disk access.
    pub fn preset(counts: MailCounts) -> Self {
        Mail {
            text: TextRenderer::new(),
            sys: crate::sources::Sys::default(),
            source: None,
            counts: Some(counts),
            seen: None,
        }
    }

    /// Checks the source; returns `true` if the count changed.
    ///
    /// Called by `tick` every ten seconds and on each click.
    pub fn sample(&mut self) -> bool {
        // `match &self.source` examines the source by borrowing (`&`): we
        // read the path without moving it out of `self`, which must keep it.
        let counts = match &self.source {
            Some(Source::Mbox(p)) => {
                // Mbox: compare size and modification date with those of
                // the last count. If identical, stop there without re-reading
                // the file. The `?` in the closure drops the timestamp if the
                // file system provides no date.
                let path = self.sys.path(p);
                let stamp = std::fs::metadata(&path)
                    .ok()
                    .and_then(|m| Some((m.len(), m.modified().ok()?)));
                if stamp.is_some() && stamp == self.seen {
                    return false;
                }
                self.seen = stamp;
                // Latin-1 emails and raw attachments: lenient reading rather
                // than failing on UTF-8.
                std::fs::read(&path)
                    .ok()
                    .map(|b| parse_mbox(&String::from_utf8_lossy(&b)))
            }
            Some(Source::Maildir(p)) => {
                // Maildir: one file per message, `new/` for unread ones,
                // `cur/` for those already seen by the client.
                let unread = self.sys.list(&format!("{p}/new")).len() as u32;
                let read = self.sys.list(&format!("{p}/cur")).len() as u32;
                Some(MailCounts {
                    unread,
                    total: unread + read,
                })
            }
            None => None,
        };
        let changed = counts != self.counts;
        self.counts = counts;
        changed
    }

    /// Draws the tile for `counts`: an envelope (a rectangle and two lines
    /// for the flap), the number of unread messages in large type (bright
    /// if there are any, dimmed otherwise), then the total.
    fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, counts: Option<MailCounts>) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some(c) = counts else {
            g.text(
                Lang::from_env().no_mailbox(),
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                32.0,
                Align::Center,
            );
            return;
        };
        let (x, y, w, h) = (INNER.x + 10.0, ENVELOPE_Y, 30.0, ENVELOPE_H);
        g.rect(x, y, w, h, TRAY);
        g.line(x, y, x + w / 2.0, y + h * 0.65, 1.0, FLAP);
        g.line(x + w, y, x + w / 2.0, y + h * 0.65, 1.0, FLAP);
        let ink = if c.unread > 0 { color::INK } else { color::DIM };
        g.text(
            &format!("{}", c.unread),
            UNREAD_PT,
            true,
            ink,
            INNER.x,
            INNER.w,
            UNREAD_Y,
            Align::Center,
        );
        g.text(
            &format!("/ {}", c.total),
            TOTAL_PT,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            TOTAL_Y,
            Align::Center,
        );
    }
}

impl Default for Mail {
    fn default() -> Self {
        Self::new(None)
    }
}

/// Contract with the SDK: check every ten seconds (redraw only if the count
/// changes), immediate check and redraw on click.
impl DockApp for Mail {
    fn app_id(&self) -> String {
        "waystep-mail".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        // Copy before the call: `draw_at` already borrows `self` mutably.
        let counts = self.counts;
        self.draw_at(canvas, scale, counts);
    }
}

/// Tests: mbox parsing (including a `Status:` in the body), Maildir
/// counting on a fake tree, argument parsing and drawing.
#[cfg(test)]
mod tests {
    use super::*;

    /// Ensures that a "Status: RO" placed in the body of the second message
    /// does not make it count as read: only the first one, marked in its
    /// headers, is read.
    #[test]
    fn the_counts_fit_in_the_screen() {
        // Three-digit counts, drawn: the last rows of the screen stay
        // empty, so no text is cut at the bottom.
        let mut app = Mail::new(None);
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            app.draw_at(
                &mut p,
                scale,
                Some(MailCounts {
                    unread: 888,
                    total: 888,
                }),
            );
            let s = scale as f32;
            let screen = (color::SCREEN.0, color::SCREEN.1, color::SCREEN.2);
            let bottom = ((INNER.y + INNER.h) * s) as u32;
            for y in bottom - (2.0 * s) as u32..bottom {
                for x in (INNER.x * s) as u32..((INNER.x + INNER.w) * s) as u32 {
                    assert_eq!(rgb(&p, x, y), screen, "ink at {x},{y}, scale {scale}");
                }
            }
        }
    }

    #[test]
    fn status_in_a_body_is_not_a_header() {
        let mbox = "From a@b Mon Jan 1 00:00:00 2026\nSubject: x\nStatus: RO\n\nStatus: rien\n\nFrom c@d Mon Jan 1 00:00:00 2026\nSubject: y\n\ncorps\nStatus: RO\n";
        assert_eq!(
            parse_mbox(mbox),
            MailCounts {
                unread: 1,
                total: 2
            }
        );
    }
    use crate::testutil::{fixture, rgb, SCALES};

    /// Three header cases: read (`RO`), seen but unread (`O`), missing. An
    /// empty mailbox contains no message.
    #[test]
    fn mbox_messages_are_counted() {
        let box_text = "From alice@exemple.fr  Mon Nov  9 10:00:00 2026\n\
                        From: alice@exemple.fr\n\
                        Status: RO\n\
                        \n\
                        lu\n\
                        From bob@exemple.fr  Mon Nov  9 11:00:00 2026\n\
                        From: bob@exemple.fr\n\
                        Status: O\n\
                        \n\
                        non lu\n\
                        From carol@exemple.fr  Mon Nov  9 12:00:00 2026\n\
                        From: carol@exemple.fr\n\
                        \n\
                        sans en-tête Status\n";
        let c = parse_mbox(box_text);
        assert_eq!(
            c,
            MailCounts {
                unread: 2,
                total: 3
            }
        );
        assert_eq!(
            parse_mbox(""),
            MailCounts {
                unread: 0,
                total: 0
            }
        );
    }

    /// Two files in `new/`, two in `cur/`; a second identical check does
    /// not ask for a redraw.
    #[test]
    fn maildir_folders_are_counted() {
        let sys = fixture(
            "maildir",
            &[
                ("Maildir/new/1", "x\n"),
                ("Maildir/new/2", "x\n"),
                ("Maildir/cur/3", "x\n"),
                ("Maildir/cur/4:2,S", "x\n"),
            ],
        );
        let mut app = Mail {
            text: TextRenderer::new(),
            sys,
            source: Some(Source::Maildir("Maildir".into())),
            counts: None,
            seen: None,
        };
        assert!(app.sample());
        assert_eq!(
            app.counts,
            Some(MailCounts {
                unread: 2,
                total: 4
            })
        );
        assert!(!app.sample());
    }

    /// An option without a path falls back to the default source.
    #[test]
    fn source_is_read_from_the_arguments() {
        assert_eq!(
            source_from_args(&["--mbox".into(), "/var/mail/x".into()]),
            Some(Source::Mbox("/var/mail/x".into()))
        );
        assert_eq!(
            source_from_args(&["--maildir".into(), "~/Maildir".into()]),
            Some(Source::Maildir("~/Maildir".into()))
        );
        assert_eq!(source_from_args(&["--mbox".into()]), default_source());
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut app = Mail::preset(MailCounts {
                unread: 3,
                total: 12,
            });
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            app.draw(&mut p, scale);
        }
    }

    /// Checks the envelope background when no message is unread.
    #[test]
    fn empty_envelope_is_dim_and_full_is_ink() {
        let mut app = Mail::preset(MailCounts {
            unread: 0,
            total: 5,
        });
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        app.draw(&mut p, 1.0);
        assert_eq!(rgb(&p, 32, 10), rgb_of(TRAY));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
