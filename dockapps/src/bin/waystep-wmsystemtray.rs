// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-wmsystemtray`: system tray, after wmsystemtray.
//!
//! Port of `wmsystemtray` (https://www.dockapps.net/). The original shows the
//! tray icons in a **vertical** window; the Waystep tile is square, so this
//! dockapp fills a grid row by row (two columns by default, adjustable with
//! `--columns N`) and keeps the icons as large as the grid allows.
//!
//! # Reading guide for the code below
//!
//! The DBus machinery (StatusNotifierWatcher role, per-item threads, icon
//! decoding) lives in `waystep_dockapps::tray` and is shared with the two
//! other tray dockapps. This file only chooses the grid layout and the cell
//! size — everything else comes from the shared engine and the SDK.

use std::time::Duration;

use waystep_dockapp::{tiny_skia::Pixmap, widgets::INNER, DockApp, TextRenderer};
use waystep_dockapps::{
    launch,
    tray::{draw_tray, grid_layout, Cell, TrayHost},
};

/// The wmsystemtray presentation: a grid, two columns by default.
struct WmSystemTray {
    /// Shared tray engine (background DBus thread + latest snapshot).
    host: TrayHost,
    /// Text renderer, needed by the painter for the empty-tray label.
    text: TextRenderer,
    /// Number of grid columns, from `--columns N`.
    columns: usize,
}

/// Reads `--columns N` from the arguments (default: 2 columns).
///
/// Argument parsing is deliberately naive: `launch` already filtered out
/// `--help`, and a wrong value simply falls back to the default.
fn columns_from_args(args: &[String]) -> usize {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--columns" {
            if let Some(n) = it.next() {
                if let Ok(n) = n.parse::<usize>() {
                    if n >= 1 {
                        return n.min(4); // more columns would not fit anyway
                    }
                }
            }
        }
    }
    2
}

impl WmSystemTray {
    /// Cells of the visible items, shared by drawing and clicks.
    fn cells(&self) -> Vec<Cell> {
        let shown = self.host.icons().iter().filter(|i| i.visible()).count();
        grid_layout(shown, self.columns, INNER, 24.0)
    }
}

impl DockApp for WmSystemTray {
    fn app_id(&self) -> String {
        "waystep-wmsystemtray".into()
    }

    /// Poll the channel twice a second; `collect()` returns `true` only when
    /// the icon list changed, so untouched tiles are not redrawn.
    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(500))
    }

    fn tick(&mut self) -> bool {
        self.host.collect()
    }

    /// Left click: the item under the pointer shows itself.
    fn on_click(&mut self, x: f64, y: f64, button: u32) -> bool {
        let cells = self.cells();
        self.host.click(&cells, x, y, button);
        false
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        let icons = self.host.icons();
        let cells = self.cells();
        draw_tray(
            canvas,
            scale,
            &mut self.text,
            icons,
            &cells,
            self.host.empty_label(),
        );
    }
}

fn main() {
    launch(
        "waystep-wmsystemtray",
        "waystep-wmsystemtray [--columns N]",
        |args, lang| WmSystemTray {
            host: TrayHost::new(lang),
            text: TextRenderer::new(),
            columns: columns_from_args(args),
        },
    );
}
