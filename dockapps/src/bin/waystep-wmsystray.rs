// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-wmsystray`: system tray, after wmsystray.
//!
//! Port of `wmsystray` (https://www.dockapps.net/). The original prides
//! itself on being *compact*: it shrinks every icon so that the whole tray
//! always fits in the tile, whatever the number of programs. We keep that
//! idea: a single row where the cell size shrinks as icons pile up
//! (`row_layout` divides the width by the count), down to a floor of small
//! 13-point cells.
//!
//! # Reading guide for the code below
//!
//! The DBus machinery (StatusNotifierWatcher role, per-item threads, icon
//! decoding) lives in `waystep_dockapps::tray` and is shared with the two
//! other tray dockapps. This file only picks the compact layout; everything
//! else comes from the shared engine and the SDK.

use std::time::Duration;

use waystep_dockapp::{tiny_skia::Pixmap, widgets::INNER, DockApp, TextRenderer};
use waystep_dockapps::{
    launch,
    tray::{draw_tray, row_layout, Cell, TrayHost},
};

/// The wmsystray presentation: one compact row, small icons, all visible.
struct WmSysTray {
    /// Shared tray engine (background DBus thread + latest snapshot).
    host: TrayHost,
    /// Text renderer, needed by the painter for the empty-tray label.
    text: TextRenderer,
}

impl WmSysTray {
    /// Cells of the visible items, shared by drawing and clicks.
    fn cells(&self) -> Vec<Cell> {
        let shown = self.host.icons().iter().filter(|i| i.visible()).count();
        row_layout(shown, INNER, 13.0)
    }
}

impl DockApp for WmSysTray {
    fn app_id(&self) -> String {
        "waystep-wmsystray".into()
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
        // The low 13-point cap is the "compact" part: with many icons the
        // row simply splits them smaller instead of overflowing.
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
    launch("waystep-wmsystray", "waystep-wmsystray", |_args, lang| {
        WmSysTray {
            host: TrayHost::new(lang),
            text: TextRenderer::new(),
        }
    });
}
