// SPDX-License-Identifier: GPL-3.0-or-later
//! Virtual workspaces. The windows of the current workspace live in the
//! Smithay space; those of the other workspaces are set aside with their
//! position and stacking order, and get back into the space on return.
//!
//! # Place in the whole
//!
//! Smithay knows nothing about workspaces: its `Space` is a single plane.
//! Waystep simulates workspaces by removing from the space (`unmap_elem`)
//! the windows of the workspace being left, stored in
//! `Waystep::workspaces`, and putting back (`map_element`) those of the
//! workspace being joined. A window on a hidden workspace is not closed: its
//! client keeps running, it is simply no longer displayed.
//!
//! A workspace switch is requested by the Clip (`shell.rs`), the shortcuts
//! (`input.rs`), the menus, the screen edge (`edges.rs`) or a taskbar that
//! activates a window on another workspace (`show_window`). The number and
//! names of the workspaces come from the configuration (and change on
//! reload, see `ipc.rs`).
//!
//! # Notions met here
//!
//! - *Popup* (Wayland): a client's menu or tooltip, attached to its window;
//!   they are closed before hiding the window.
//! - *Serial*: `SERIAL_COUNTER.next_serial()` makes a new event number when
//!   the compositor changes the focus on its own, with no direct user action
//!   to quote.
//! - `std::mem::take`: takes the content of a field, leaving an empty value
//!   in its place; handy to move a list out of a structure we do not fully
//!   own.
//! - `rem_euclid`: a remainder that is always positive, to wrap around from
//!   the first workspace to the last (`-1 mod 4 = 3`).

use smithay::{
    desktop::{PopupManager, Window},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER},
};

use crate::{
    shell::{set_activated, toplevel_surface, window_data},
    Waystep,
};

/// A virtual workspace.
///
/// For the displayed workspace, `windows` is empty: its windows are in the
/// Smithay space. The list is only filled when the workspace is left.
pub struct Workspace {
    /// Displayed name (Clip, menus, switcher).
    pub name: String,
    /// Windows set aside (workspace not displayed), from lowest to highest.
    pub windows: Vec<(Window, Point<i32, Logical>)>,
    /// Window that had the focus when this workspace was left.
    pub focus: Option<Window>,
    /// Launchers retained by the Clip on this workspace.
    pub clip: Vec<waystep_config::Launcher>,
    /// Persistent desktop icons of this workspace (launchers dropped on
    /// the desktop). Only the current workspace's icons are displayed.
    pub icons: Vec<DesktopIconState>,
}

/// A persistent desktop icon, as live data in the compositor.
///
/// The configuration's plain [`waystep_config::DesktopIcon`] plus what
/// rendering and dragging need: the position as a Smithay point and the
/// pixmap cache of the drawn tile (see `shell::Cached`). The icon
/// survives the application it launches and the session: it is written
/// to `state.kdl` (block `icons`) by `persist_state` (`dock.rs`).
pub struct DesktopIconState {
    /// What the icon launches (and how it is drawn).
    pub launcher: waystep_config::Launcher,
    /// Top left corner of the icon, in global logical coordinates.
    pub at: Point<i32, Logical>,
    /// Rendered tile for the current scale; `None` until first drawn.
    pub cache: Option<crate::shell::Cached<f64>>,
}

impl DesktopIconState {
    /// Plain data written to `state.kdl`: the launcher flattened into the
    /// configuration type, with the position.
    pub fn recorded(&self) -> waystep_config::DesktopIcon {
        waystep_config::DesktopIcon {
            command: self.launcher.command.clone(),
            icon: self.launcher.icon.clone(),
            app_id: self.launcher.app_id.clone(),
            x: self.at.x,
            y: self.at.y,
        }
    }

    /// Restores an icon read from `state.kdl`.
    pub fn from_recorded(d: &waystep_config::DesktopIcon) -> Self {
        DesktopIconState {
            launcher: waystep_config::Launcher {
                command: d.command.clone(),
                icon: d.icon.clone(),
                app_id: d.app_id.clone(),
                drawer: None,
            },
            at: (d.x, d.y).into(),
            cache: None,
        }
    }
}

impl Workspace {
    /// Empty workspace. The name is taken *by value* (`String`): the
    /// workspace becomes its owner.
    pub fn new(name: String) -> Self {
        Workspace {
            name,
            windows: Vec::new(),
            focus: None,
            clip: Vec::new(),
            icons: Vec::new(),
        }
    }
}

/// Closes the menus (popups) opened by a window.
///
/// The list is first copied into a `Vec`: popups cannot be closed while
/// iterating over the list Smithay keeps of them.
fn dismiss_popups(window: &Window) {
    let Some(surface) = toplevel_surface(window) else {
        return;
    };
    let popups: Vec<_> = PopupManager::popups_for_surface(&surface)
        .map(|(p, _)| p)
        .collect();
    for popup in popups {
        let _ = PopupManager::dismiss_popup(&surface, &popup);
    }
}

impl Waystep {
    /// Number of configured workspaces.
    pub fn workspace_count(&self) -> usize {
        self.workspaces.len()
    }

    /// Window of a non-displayed workspace whose main surface is `surface`.
    /// Also returns the workspace index. `find_map` stops at the first
    /// workspace for which the closure returns `Some`.
    pub fn hidden_window_for(&self, surface: &WlSurface) -> Option<(usize, Window)> {
        self.workspaces.iter().enumerate().find_map(|(i, ws)| {
            ws.windows
                .iter()
                .find(|(w, _)| toplevel_surface(w).as_ref() == Some(surface))
                .map(|(w, _)| (i, w.clone()))
        })
    }

    /// Workspace of a window (displayed or not); `None` if it is miniaturized.
    pub fn workspace_of(&self, window: &Window) -> Option<usize> {
        if self.space.elements().any(|w| w == window) {
            return Some(self.current_workspace);
        }
        self.workspaces
            .iter()
            .position(|ws| ws.windows.iter().any(|(w, _)| w == window))
    }

    /// Forgets a destroyed window: removed from the hidden workspaces and
    /// from their focus memory (otherwise a dead window would be kept).
    pub fn forget_hidden_window(&mut self, surface: &WlSurface) {
        for ws in &mut self.workspaces {
            ws.windows
                .retain(|(w, _)| toplevel_surface(w).as_ref() != Some(surface));
            if ws
                .focus
                .as_ref()
                .is_some_and(|w| toplevel_surface(w).as_ref() == Some(surface))
            {
                ws.focus = None;
            }
        }
    }

    /// Switches to workspace `index`.
    ///
    /// Sequence: the windows of the current workspace (except omnipresent
    /// ones) are removed from the space with their position, from lowest to
    /// highest; those of the requested workspace are put back in the same
    /// order; the focus returns to the window that had it, otherwise to the
    /// topmost one. The current workspace is saved in `state.kdl`.
    pub fn switch_workspace(&mut self, index: usize) {
        if index == self.current_workspace || index >= self.workspaces.len() {
            return;
        }
        let serial = SERIAL_COUNTER.next_serial();
        // Slide animation (`workspace-animation "slide"`): the windows of
        // the new workspace come in from the right when moving forward,
        // from the left when moving back (see `render::slide_offset`).
        if self.config.workspace_animation == waystep_config::WorkspaceAnimation::Slide {
            let from = if index > self.current_workspace {
                1
            } else {
                -1
            };
            self.workspace_slide = Some((std::time::Instant::now(), from));
        }
        // Set aside the windows of the current workspace.
        let focus = self.focused_window();
        // Windows present on all workspaces stay displayed.
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|w| !window_data(w).borrow().omnipresent)
            .cloned()
            .collect();
        let mut saved = Vec::with_capacity(windows.len());
        for window in windows {
            let Some(loc) = self.space.element_location(&window) else {
                continue;
            };
            dismiss_popups(&window);
            self.space.unmap_elem(&window);
            set_activated(&window, false);
            saved.push((window, loc));
        }
        // `&mut self.workspaces[…]`: mutable borrow of a single element of
        // the vector, for the duration of two assignments.
        let current = &mut self.workspaces[self.current_workspace];
        current.windows = saved;
        current.focus = focus;

        // Show those of the requested workspace.
        self.current_workspace = index;
        let target = &mut self.workspaces[index];
        let windows = std::mem::take(&mut target.windows);
        let focus = target.focus.take();
        for (window, loc) in windows {
            if window.alive() {
                self.space.map_element(window, loc, false);
            }
        }
        // Omnipresent windows in front of the workspace's windows, then layers.
        let omni: Vec<Window> = self
            .space
            .elements()
            .filter(|w| window_data(w).borrow().omnipresent)
            .cloned()
            .collect();
        for w in &omni {
            self.space.raise_element(w, false);
        }
        self.restack();
        // Focus: the remembered window if it still exists and is displayed,
        // otherwise the topmost one of the space.
        let focus = focus
            .filter(|w| w.alive() && self.space.elements().any(|e| e == w))
            .or_else(|| self.space.elements().next_back().cloned());
        self.focus_window(focus.as_ref(), serial);
        self.refresh_pointer_focus();
        tracing::debug!(index, name = %self.workspaces[index].name, "workspace");
        self.persist_state();
        // Event for the sound daemon (wssound): the workspace changed.
        crate::ipc::emit("workspace-change");
    }

    /// Switches to the next (`delta` = 1) or previous (-1) workspace,
    /// wrapping around. `isize` is a signed integer, needed for a negative
    /// offset.
    pub fn switch_workspace_relative(&mut self, delta: isize) {
        let n = self.workspaces.len() as isize;
        let next = (self.current_workspace as isize + delta).rem_euclid(n);
        self.switch_workspace(next as usize);
    }

    /// Window on all workspaces, or only on the current one. An omnipresent
    /// window simply stays in the space on workspace switches.
    pub fn toggle_omnipresent(&mut self, window: &Window) {
        let mut data = window_data(window).borrow_mut();
        data.omnipresent = !data.omnipresent;
    }

    /// Always on top (1), normal (0), always below (-1): requesting the
    /// current layer resets it to normal.
    pub fn set_stacking(&mut self, window: &Window, layer: i8) {
        {
            let mut data = window_data(window).borrow_mut();
            data.stacking = if data.stacking == layer { 0 } else { layer };
        }
        if self.space.element_location(window).is_some() {
            self.space.raise_element(window, false);
            self.restack();
        }
    }

    /// Sends a displayed window to workspace `index` (on top).
    ///
    /// The window loses its omnipresence. It is appended to the end of the
    /// target workspace's list, hence at the top of its stack. If it had the
    /// focus, the focus passes to the topmost window of the current
    /// workspace.
    pub fn move_to_workspace(&mut self, window: &Window, index: usize) {
        window_data(window).borrow_mut().omnipresent = false;
        if index == self.current_workspace || index >= self.workspaces.len() {
            return;
        }
        let Some(loc) = self.space.element_location(window) else {
            return;
        };
        let was_focused = self.focused_window().as_ref() == Some(window);
        dismiss_popups(window);
        self.space.unmap_elem(window);
        set_activated(window, false);
        self.workspaces[index].windows.push((window.clone(), loc));
        if was_focused {
            let next = self.space.elements().next_back().cloned();
            self.focus_window(next.as_ref(), SERIAL_COUNTER.next_serial());
        }
        self.refresh_pointer_focus();
    }

    /// Shows a window wherever it is: switches workspace if needed, restores
    /// it if it is miniaturized, then gives it the focus.
    ///
    /// Used when a window is chosen in the window list menu, through an
    /// application appicon or from a taskbar.
    pub fn show_window(&mut self, window: &Window) {
        if !window.alive() {
            return;
        }
        let serial = SERIAL_COUNTER.next_serial();
        // Hidden application: it comes back first.
        self.unhide_window(window);
        if let Some(i) = self.miniaturized.iter().position(|m| m.window == *window) {
            self.restore(i, serial);
            return;
        }
        if let Some(ws) = self.workspace_of(window) {
            self.switch_workspace(ws);
        }
        self.focus_window(Some(window), serial);
    }
}
