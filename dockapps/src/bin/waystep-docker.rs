// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-docker` : zone de notification, d'après docker.
//!
//! Port of `docker` (https://www.dockapps.net/), the classic Window Maker
//! system tray. This dockapp is a **StatusNotifierItem host**: it listens on
//! DBus for programs that publish tray icons and shows them in a single
//! horizontal row, in the order they registered — exactly like the original.
//!
//! # Reading guide for the code below
//!
//! All the interesting work lives in `waystep_dockapps::tray` (the shared
//! engine): a background thread plays the DBus "watcher" role and pushes a
//! fresh list of icons through a channel; `tick()` polls that channel; `draw`
//! paints the tile. This file only decides *how* the icons are arranged
//! (one row, decently sized cells) and *what the tile says* when the tray is
//! empty.

use std::time::Duration;

use waystep_dockapp::{tiny_skia::Pixmap, widgets::INNER, DockApp, TextRenderer};
use waystep_dockapps::{
    launch,
    tray::{draw_tray, row_layout, TrayHost},
};

/// The docker presentation: one horizontal row of registration order.
struct Docker {
    /// Shared tray engine (background DBus thread + latest snapshot).
    host: TrayHost,
    /// Text renderer, needed by the painter for the empty-tray label.
    text: TextRenderer,
}

impl DockApp for Docker {
    fn app_id(&self) -> String {
        "waystep-docker".into()
    }

    /// Poll the channel twice a second: snapshots arrive whenever some
    /// program adds, changes or removes an icon. `collect()` only reports
    /// `true` when the list actually changed, which avoids useless redraws.
    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(500))
    }

    fn tick(&mut self) -> bool {
        self.host.collect()
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        // Count the icons that will actually be shown (passive ones are
        // hidden), so the cells match what `draw_tray` will zip them with.
        let icons = self.host.icons();
        let shown = icons.iter().filter(|i| i.visible()).count();
        let cells = row_layout(shown, INNER, 18.0);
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
        "waystep-docker",
        "zone de notification SNI : les icônes des applications, en rangée horizontale dans l'ordre d'enregistrement.",
        "waystep-docker",
        |_args, lang| Docker {
            host: TrayHost::new(lang),
            text: TextRenderer::new(),
        },
    );
}
