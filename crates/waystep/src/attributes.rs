// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-application attributes, the equivalent of Window Maker's
//! "Attributes" inspector.
//!
//! The user describes, in `waystep.kdl`, how the windows of an application
//! behave (`app "firefox" { keep-on-top; workspace 2; }`, see
//! `waystep_config::AppAttributes`). When a window appears, this module
//! looks up the block that matches it and applies it in two steps:
//!
//! 1. **before placement** ([`Waystep::attributes_before_placement`]):
//!    what changes the window's size or stacking — no titlebar, keep on top
//!    or at the bottom, omnipresence, absence from the window list;
//! 2. **after placement** ([`Waystep::attributes_after_placement`]): what
//!    moves the window elsewhere — maximized, sent to another workspace,
//!    miniaturized. The returned boolean tells the caller whether the
//!    window should still receive the focus.
//!
//! The window menu (Options submenu) can also toggle the titlebar and the
//! presence in the window list for one window, then **remember** the
//! current options for the whole application, which writes the `app` block
//! into the configuration ([`Waystep::remember_attributes`]).
//!
//! Rust notions met here: `Option<T>` returned by value with `cloned()`
//! (so the configuration is not borrowed while the state is modified), and
//! a block `{ … }` that limits the lifetime of a `RefCell` borrow.

use smithay::{desktop::Window, utils::SERIAL_COUNTER};
use waystep_config::AppAttributes;

use crate::{
    dock::window_id,
    shell::{title_and_app_id, window_data},
    Waystep,
};

/// Every identifier under which a window can be named in an `app` block:
/// the `app_id` (Wayland) or class (X11), plus the X11 instance.
pub fn window_ids(window: &Window) -> Vec<String> {
    let mut ids = vec![title_and_app_id(window).1];
    if let Some(x) = window.x11_surface() {
        ids.push(x.instance());
        ids.push(x.class());
    }
    ids.retain(|i| !i.is_empty());
    ids.dedup();
    ids
}

impl Waystep {
    /// Attributes configured for this window's application, if any.
    pub fn attributes_of(&self, window: &Window) -> Option<AppAttributes> {
        let ids = window_ids(window);
        self.config
            .app_attributes(ids.iter().map(String::as_str))
            .cloned()
    }

    /// Attributes of the application `id` (appicons, which have no window
    /// at hand).
    pub fn attributes_for_id(&self, id: &str) -> Option<&AppAttributes> {
        self.config.app_attributes([id])
    }

    /// Icon name chosen for an application in its `app` block.
    pub fn app_icon_name(&self, id: &str) -> Option<String> {
        self.attributes_for_id(id).and_then(|a| a.icon.clone())
    }

    /// First step, before the window is placed: attributes that change its
    /// frame or its stacking.
    pub fn attributes_before_placement(&mut self, window: &Window) {
        let Some(a) = self.attributes_of(window) else {
            return;
        };
        {
            let mut data = window_data(window).borrow_mut();
            data.no_titlebar = a.no_titlebar;
            data.skip_window_list = a.skip_window_list;
            data.omnipresent = a.omnipresent;
            // `no-titlebar-buttons` is Window Maker's both-at-once switch.
            data.no_close_button = a.no_close_button || a.no_titlebar_buttons;
            data.no_miniaturize_button = a.no_miniaturize_button || a.no_titlebar_buttons;
            data.no_resizebar = a.no_resizebar;
            data.skip_focus = a.skip_focus;
            data.full_maximize = a.full_maximize;
            data.stacking = if a.keep_on_top {
                1
            } else if a.keep_at_bottom {
                -1
            } else {
                0
            };
        }
        self.restack();
    }

    /// Second step, once the window is placed: maximized, sent to its
    /// workspace, miniaturized. Returns `false` when the window left the
    /// screen (other workspace, miniaturized) and must not take the focus.
    pub fn attributes_after_placement(&mut self, window: &Window) -> bool {
        let Some(a) = self.attributes_of(window) else {
            return true;
        };
        if a.emulate_app_icon {
            self.emulate_app_icon(window);
        }
        if a.start_maximized {
            self.set_maximized(window, true);
        }
        if let Some(ws) = a.workspace.filter(|&w| w < self.workspaces.len()) {
            if ws != self.current_workspace && !a.omnipresent {
                self.move_to_workspace(window, ws);
                return false;
            }
        }
        // `start-hidden` (Window Maker's StartHidden) does exactly what
        // `start-miniaturized` does (both open the window iconified); the
        // two names exist because Window Maker's attribute files use two
        // distinct attributes and the import must be able to produce either.
        if a.start_miniaturized || a.start_hidden {
            self.miniaturize(window, SERIAL_COUNTER.next_serial());
            return false;
        }
        true
    }

    /// Shows or hides Waystep's titlebar and resizebar on one window. The
    /// content stays where it is; only the frame changes.
    pub fn toggle_titlebar(&mut self, window: &Window) {
        {
            let mut data = window_data(window).borrow_mut();
            data.no_titlebar = !data.no_titlebar;
            data.title_cache.clear();
            data.resize_cache.clear();
        }
        self.refit_windows();
        self.refresh_pointer_focus();
    }

    /// Includes or leaves out one window from the window list and Alt-Tab.
    pub fn toggle_skip_window_list(&mut self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        data.skip_window_list = !data.skip_window_list;
    }

    /// "Remember for this application": the window's current options are
    /// written into the application's `app` block (the other attributes of
    /// the block, set by hand, are kept), in memory and in `waystep.kdl`.
    pub fn remember_attributes(&mut self, window: &Window) {
        let id = window_id(window);
        if id.is_empty() {
            return;
        }
        let mut a = self.attributes_of(window).unwrap_or(AppAttributes {
            id: id.clone(),
            ..Default::default()
        });
        {
            let data = window_data(window).borrow();
            a.no_titlebar = data.no_titlebar;
            a.keep_on_top = data.stacking > 0;
            a.keep_at_bottom = data.stacking < 0;
            a.omnipresent = data.omnipresent;
            a.skip_window_list = data.skip_window_list;
        }
        self.store_attributes(a);
    }

    /// "Forget": the application's `app` block is removed.
    pub fn forget_attributes(&mut self, window: &Window) {
        if let Some(a) = self.attributes_of(window) {
            self.store_attributes(AppAttributes {
                id: a.id,
                ..Default::default()
            });
        }
    }

    /// Replaces (or removes, if empty) an application's block, in the
    /// running configuration and in the file.
    fn store_attributes(&mut self, a: AppAttributes) {
        self.config
            .apps
            .retain(|b| !b.id.eq_ignore_ascii_case(&a.id));
        if !a.is_empty() {
            self.config.apps.push(a.clone());
        }
        let Some(path) = self.config_path() else {
            return;
        };
        let saved = waystep_config::ConfigEditor::open(&path).and_then(|mut e| {
            e.set_app(&a)?;
            e.save()
        });
        if let Err(err) = saved {
            tracing::warn!(%err, id = %a.id, "attributes not saved in the configuration");
        }
    }
}

#[cfg(test)]
mod tests {
    use waystep_config::Config;

    /// The lookup used by `attributes_of` ignores empty identifiers and
    /// case: an X11 window without an instance still finds its class.
    #[test]
    fn lookup_by_any_identifier() {
        let c = Config::parse(r#"app "XTerm" { omnipresent; }"#).unwrap();
        assert!(c.app_attributes(["", "xterm"]).is_some());
        assert!(c.app_attributes(["foot"]).is_none());
    }
}
