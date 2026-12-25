// SPDX-License-Identifier: GPL-3.0-or-later
//! Session commands, in the spirit of Window Maker: "Iconify All",
//! "Hide Others", "Arrange Icons", "Save Session" and "Clear Session".
//!
//! # What is saved, and where
//!
//! A Wayland compositor cannot re-execute itself the way Window Maker
//! does (a Window Maker restart keeps the X connection alive; here, the
//! Wayland socket dies with the process and every client would exit),
//! so "Restart" re-reads the configuration instead (`reload_config`).
//! What survives between runs is therefore the session *file*
//! (`session.kdl`, written next to `waystep.kdl`): one entry per
//! application — command line, workspace, position, size, and whether
//! it was miniaturized.
//!
//! The command line of a live window comes from the kernel:
//! `/proc/<pid>/cmdline`, split on the null bytes. The pid comes from the
//! Wayland connection's credentials for a Wayland client, and from the
//! `_NET_WM_PID` property for an X11 client. An X11 window without that
//! property would only give Xwayland's own pid: such entries (command
//! line `Xwayland …`) are dropped rather than restoring an Xwayland.
//!
//! Restoring happens at startup (see the session management step): this
//! module only *writes*.
//!
//! # Notions met here
//!
//! - Sorting a `Vec` in place with a key computed per element
//!   (`sort_by` plus a case-insensitive compare);
//! - `/proc/<pid>/cmdline` (a virtual text-less file, the kernel's view
//!   of the command line);
//! - `retain` with a predicate built from a set, to filter in place.

use smithay::{
    desktop::Window,
    reexports::wayland_server::Resource,
    utils::{Logical, Point, Rectangle},
};

use crate::{shell, Waystep};
use waystep_config::session::{Session, SessionApp};

impl Waystep {
    /// Leaves Waystep: optionally writes the session first, then stops
    /// the event loop. The "default" path (a shortcut, a bind `quit`):
    /// the `Exit` menu entry, for its part, asks and overrides.
    pub fn quit(&mut self) {
        if self.config.save_session_on_exit {
            self.save_session();
        }
        self.loop_signal.stop();
    }

    /// Suspends, hibernates, reboots or powers off the computer through
    /// systemd-logind (`systemctl suspend|hibernate|reboot|poweroff`: allowed
    /// without a password to
    /// the user of the active local session). Before a reboot or a power
    /// off, the session is saved as when leaving, if the configuration asks
    /// for it (`save-session-on-exit`); logind then closes the session.
    pub fn power(&mut self, verb: PowerVerb) {
        let stops = matches!(verb, PowerVerb::Reboot | PowerVerb::PowerOff);
        if stops && self.config.save_session_on_exit {
            self.save_session();
        }
        tracing::info!(?verb, "power");
        crate::spawn(&["systemctl".to_owned(), verb.systemctl().to_owned()]);
    }

    /// Restores the saved session (`session.kdl`, written by "Save
    /// Session" or by an exit with saving). Called once, with the startup
    /// programs (`launch_startup_programs`, once XWayland is ready): one
    /// process per distinct command line, each one tagged with the saved
    /// placements of its windows, in order, so that they can be put back
    /// where they were (`apply_restore`, called when a window is first
    /// displayed). An application saved with three windows is launched
    /// once, not three times.
    ///
    /// Returns the number of applications launched. A missing file starts
    /// an empty session; a corrupt file is reported and ignored (the
    /// compositor still starts).
    ///
    /// Known limit: a launcher that hands over to another process (a
    /// shell script that `exec`s is fine, one that forks and exits is
    /// not; single-instance applications that pass the request to a
    /// running instance) gives windows whose pid is not the one launched:
    /// they open, but where the placement policy puts them.
    pub fn restore_session(&mut self) -> usize {
        let Some(config) = self.config_path() else {
            return 0;
        };
        let path = Session::path_for(&config);
        let session = match Session::load(&path) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(%err, "unreadable session, ignored");
                return 0;
            }
        };
        let groups = group_by_command(session.apps);
        if groups.is_empty() {
            return 0;
        }
        tracing::info!(
            count = groups.len(),
            "restoring the session ({})",
            path.display()
        );
        let mut launched = 0;
        for (command, placements) in groups {
            if let Some(pid) = crate::spawn(&command) {
                self.pending_restore.push((pid, placements));
                launched += 1;
            } else {
                tracing::warn!(?command, "session: cannot launch");
            }
        }
        launched
    }

    /// Puts a newly displayed window back where its saved session entry
    /// says — matched by the pid of its Wayland client (the pid recorded
    /// when the process was spawned). Workspace, position, size, and
    /// the miniaturized state; the saved workspace is approximate in
    /// Window Maker too (an application may open several windows).
    ///
    /// Called from the first-content commit (`handlers/compositor.rs`),
    /// right after the normal placement: `relocate` moves the window,
    /// `move_to_workspace` files it away if the saved workspace is not
    /// the current one.
    pub fn apply_restore(&mut self, window: &Window) {
        let Some(pid) = pid_of(window, &self.display_handle) else {
            return;
        };
        let Some(idx) = self.pending_restore.iter().position(|(p, _)| *p == pid) else {
            return;
        };
        // The next saved window of that process; the entry goes once all
        // its windows are placed.
        let app = self.pending_restore[idx].1.remove(0);
        if self.pending_restore[idx].1.is_empty() {
            self.pending_restore.remove(idx);
        }
        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        if app.x != 0 || app.y != 0 {
            self.relocate(window, Point::new(app.x, app.y));
        }
        // A zero size in the file means "keep the application's own".
        if app.width > 0 && app.height > 0 {
            restore_size(self, window, app.width, app.height);
        }
        if app.workspace != self.current_workspace {
            self.move_to_workspace(window, app.workspace);
        }
        // Iconified when saved: only possible on the workspace being
        // displayed (a window already filed on another workspace is
        // hidden until its workspace is visited).
        if app.miniaturized && self.workspace_of(window) == Some(self.current_workspace) {
            self.miniaturize(window, serial);
        }
    }

    /// Miniaturizes every window of the current workspace (Window
    /// Maker's "Iconify All").
    ///
    /// The windows are collected first, since `miniaturize` removes them
    /// from the space while iterating would still be reading it. Windows
    /// marked "skip window list" are skipped too: an application that
    /// hides itself from the list (panels, docks) must not grow an icon.
    pub fn iconify_all(&mut self) {
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|w| !shell::window_data(w).borrow().skip_window_list)
            .cloned()
            .collect();
        for w in windows {
            self.miniaturize(&w, smithay::utils::SERIAL_COUNTER.next_serial());
        }
    }

    /// Hides every application but the focused one (Window Maker's
    /// "Hide Others"): the same operation as the "Hide others" entry of
    /// an appicon's menu (`appicons.rs`), applied to the application of
    /// the focused window. The hidden applications come back through
    /// their appicons.
    pub fn hide_others(&mut self) {
        let Some(focused) = self.focused_window() else {
            return;
        };
        let id = crate::dock::window_id(&focused);
        if id.is_empty() {
            return;
        }
        self.app_op(crate::appicons::AppOp::HideOthers, &id);
    }

    /// Sorts the icons of the miniaturized windows alphabetically, which
    /// rearranges the icon row at the bottom of the screen (Window
    /// Maker's "Arrange Icons": the icons leave no free slot between
    /// them and are back in a predictable order).
    ///
    /// The sort is stable: two windows with the same label keep their
    /// relative order (no flickering back and forth when the command is
    /// run twice).
    pub fn arrange_icons(&mut self) {
        self.miniaturized.sort_by(|a, b| {
            let key = |m: &crate::shell::Miniaturized| {
                let (title, app_id) = shell::title_and_app_id(&m.window);
                if title.is_empty() { app_id } else { title }.to_lowercase()
            };
            key(a).cmp(&key(b))
        });
    }

    /// Writes the session (`session.kdl` next to the configuration): one
    /// entry per running application, over all the workspaces, plus the
    /// miniaturized windows. Nothing is written without a configuration
    /// file to sit next to.
    pub fn save_session(&mut self) {
        let apps = self.session_apps();
        self.save_session_file(&Session { apps });
    }

    /// Deletes the session file: the next launch starts empty. Report
    /// the outcome (`true`: a session was deleted) for the log only.
    pub fn clear_session(&mut self) {
        let Some(path) = self.config_path().map(|c| Session::path_for(&c)) else {
            return;
        };
        match Session::clear(&path) {
            Ok(true) => tracing::info!("session cleared ({})", path.display()),
            Ok(false) => {}
            Err(err) => tracing::warn!(%err, "session not cleared"),
        }
    }

    /// Collects one entry per window of every workspace (displayed,
    /// hidden on another workspace, or miniaturized).
    ///
    /// Entries whose command line cannot be determined are dropped: a
    /// session entry that could not be re-launched would only surprise
    /// whoever restores it. Xwayland's own command line (the pid seen
    /// from here is Xwayland, the X11 clients hide behind it) is dropped
    /// too.
    fn session_apps(&self) -> Vec<SessionApp> {
        let mut apps = Vec::new();
        // Displayed windows (the current workspace's space).
        for window in self.space.elements() {
            let (Some(loc), Some(size)) = (
                self.space.element_location(window),
                shell_window_size(window),
            ) else {
                continue;
            };
            let Some(app) = session_entry(
                window,
                self.current_workspace,
                loc,
                size,
                false,
                &self.display_handle,
            ) else {
                continue;
            };
            apps.push(app);
        }
        // Windows set aside on the other workspaces (the position kept
        // beside the window is the one it will be put back at).
        for (i, ws) in self.workspaces.iter().enumerate() {
            if i == self.current_workspace {
                continue;
            }
            for (window, loc) in &ws.windows {
                let Some(size) = shell_window_size(window) else {
                    continue;
                };
                if let Some(app) = session_entry(window, i, *loc, size, false, &self.display_handle)
                {
                    apps.push(app);
                }
            }
        }
        // Miniaturized windows: `location` is the position they restore
        // at; they come back as icons (`miniaturized: true`).
        for m in &self.miniaturized {
            let Some(size) = shell_window_size(&m.window) else {
                continue;
            };
            let workspace = self
                .workspace_of(&m.window)
                .unwrap_or(self.current_workspace);
            if let Some(app) = session_entry(
                &m.window,
                workspace,
                m.location,
                size,
                true,
                &self.display_handle,
            ) {
                apps.push(app);
            }
        }
        apps
    }

    /// Writes the session file without touching anything else (`&mut self`
    /// only because the callers hold it; no borrow of composite state is
    /// needed inside).
    fn save_session_file(&mut self, session: &Session) {
        let Some(config) = self.config_path() else {
            return;
        };
        let path = Session::path_for(&config);
        match session.save(&path) {
            Ok(()) => tracing::info!("session saved ({})", path.display()),
            Err(err) => tracing::warn!(%err, "session not saved"),
        }
    }
}

/// Size of a window, even when it is currently hidden (miniaturized or
/// on another workspace): `geometry` belongs to the window itself, not
/// to the space, so it works in both cases.
fn shell_window_size(window: &Window) -> Option<Rectangle<i32, Logical>> {
    let geo = window.geometry();
    (geo.size.w > 0 && geo.size.h > 0).then_some(geo)
}

/// Builds one session entry, or `None` when the command line cannot be
/// recovered (or belongs to Xwayland itself).
fn session_entry(
    window: &Window,
    workspace: usize,
    at: Point<i32, Logical>,
    geometry: Rectangle<i32, Logical>,
    miniaturized: bool,
    display: &smithay::reexports::wayland_server::DisplayHandle,
) -> Option<SessionApp> {
    let command = cmdline_of(window, display);
    if command.is_empty() {
        return None;
    }
    let program = command[0].rsplit('/').next().unwrap_or_default();
    if program == "Xwayland" {
        // X11 windows report Xwayland's pid, not their own: re-launching
        // this command line would only start a second Xwayland.
        return None;
    }
    Some(SessionApp {
        command,
        workspace,
        miniaturized,
        x: at.x,
        y: at.y,
        width: geometry.size.w,
        height: geometry.size.h,
    })
}

/// Saved entries grouped by command line, in order of first appearance:
/// one launch per distinct command, with the placements of its windows.
pub fn group_by_command(apps: Vec<SessionApp>) -> Vec<(Vec<String>, Vec<SessionApp>)> {
    let mut groups: Vec<(Vec<String>, Vec<SessionApp>)> = Vec::new();
    for app in apps {
        match groups.iter_mut().find(|(c, _)| *c == app.command) {
            Some((_, placements)) => placements.push(app),
            None => groups.push((app.command.clone(), vec![app])),
        }
    }
    groups
}

/// Asks a client to take the given size, as the resize grab does: an X11
/// window is resized at once, a Wayland one receives a `configure` (best
/// effort, the application may refuse or clamp to its own limits).
fn restore_size(state: &mut Waystep, window: &Window, width: i32, height: i32) {
    let size = smithay::utils::Size::from((width, height));
    if let Some(x) = window.x11_surface() {
        let loc = state
            .space
            .element_location(window)
            .unwrap_or_else(|| Point::new(0, 0));
        let _ = x.configure(Rectangle::new(loc, size));
        state.space.map_element(window.clone(), loc, true);
    } else if let Some(xdg) = window.toplevel() {
        xdg.with_pending_state(|s| s.size = Some(size));
        xdg.send_pending_configure();
    }
}

/// Command line of the client that owns the window, from `/proc`.
///
/// The Wayland connection carries the client's pid; for a well-behaved
/// client its process is the application itself, and the kernel exposes
/// the exact command line it was started with (null bytes between the
/// arguments, see `parse_cmdline`). Missing `/proc` entry (the process
/// died between two lines), unreadable (another user's process…), or no
/// client at all: the entry is silently skipped.
fn cmdline_of(
    window: &Window,
    display: &smithay::reexports::wayland_server::DisplayHandle,
) -> Vec<String> {
    let Some(pid) = pid_of(window, display) else {
        return Vec::new();
    };
    let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    waystep_config::session::parse_cmdline(&bytes)
}

/// Process id of the client that owns the window.
///
/// A `Client` does not know its own pid directly: it must ask the
/// display for the *credentials* of the connection (the same information
/// [`unix::Client::get_credentials`] exposes as SO_PEERCRED), which
/// carries the pid of the process at the other end of the socket. X11
/// surfaces take a shortcut: `x11_surface().pid()` is the pid Xwayland
/// recorded for the peer of the X connection (still Xwayland's own in
/// many cases, which is fine — those entries are filtered out later).
fn pid_of(
    window: &Window,
    display: &smithay::reexports::wayland_server::DisplayHandle,
) -> Option<u32> {
    if let Some(x) = window.x11_surface() {
        // Already an `Option<u32>`: `None` when Xwayland does not know the
        // peer's pid (the entry is then skipped, best effort).
        return x.pid();
    }
    let surface = shell::toplevel_surface(window)?;
    let client = surface.client()?;
    client.get_credentials(display).ok().map(|c| c.pid as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only logind's "yes" allows hibernating.
    #[test]
    fn logind_answers() {
        assert!(logind_says_yes(b"s \"yes\"\n"));
        for no in [&b"s \"no\"\n"[..], b"s \"na\"\n", b"s \"challenge\"\n", b""] {
            assert!(!logind_says_yes(no));
        }
    }

    fn app(cmd: &str, x: i32) -> SessionApp {
        SessionApp {
            command: cmd.split(' ').map(str::to_owned).collect(),
            x,
            ..Default::default()
        }
    }

    /// Three windows of one application: one launch, three placements in
    /// order; a different command line is another launch.
    #[test]
    fn one_launch_per_command() {
        let groups = group_by_command(vec![
            app("foot", 1),
            app("firefox", 2),
            app("foot", 3),
            app("foot -e htop", 4),
            app("foot", 5),
        ]);
        let summary: Vec<(String, Vec<i32>)> = groups
            .iter()
            .map(|(c, p)| (c.join(" "), p.iter().map(|a| a.x).collect()))
            .collect();
        assert_eq!(
            summary,
            [
                ("foot".to_owned(), vec![1, 3, 5]),
                ("firefox".to_owned(), vec![2]),
                ("foot -e htop".to_owned(), vec![4]),
            ]
        );
    }
}

/// What [`Waystep::power`] asks of the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerVerb {
    Suspend,
    Hibernate,
    Reboot,
    PowerOff,
}

impl PowerVerb {
    /// The `systemctl` verb.
    pub fn systemctl(self) -> &'static str {
        match self {
            PowerVerb::Suspend => "suspend",
            PowerVerb::Hibernate => "hibernate",
            PowerVerb::Reboot => "reboot",
            PowerVerb::PowerOff => "poweroff",
        }
    }
}

/// Whether systemd-logind can hibernate the computer now (`CanHibernate`
/// is "yes"): it needs a swap area large enough for the memory in use, so
/// the answer changes with the open applications. Asked each time the
/// Power submenu is built; any failure (no logind, no `busctl`) is a "no".
pub fn can_hibernate() -> bool {
    std::process::Command::new("busctl")
        .args([
            "call",
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "CanHibernate",
        ])
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() && logind_says_yes(&out.stdout))
}

/// A `busctl call` answer of "yes" (`s "yes"`); "no", "na" and
/// "challenge" (a password would be asked) are not.
fn logind_says_yes(answer: &[u8]) -> bool {
    String::from_utf8_lossy(answer).trim() == "s \"yes\""
}
