// SPDX-License-Identifier: GPL-3.0-or-later
//! Environment of the programs Waystep launches, and of the user session.
//!
//! Two concerns:
//!
//! - **Waystep's own tools** (`waystep-prefs`, the dock-apps, `waystep-wssound`)
//!   live next to the `waystep` executable. Installed, that folder is in the
//!   `PATH` anyway; run from a build folder (`target/release/waystep`), it is
//!   not, and the root menu's "Preferences" (`spawn "waystep-prefs"`) would
//!   fail. [`add_own_folder_to_path`] puts that folder first in the `PATH`
//!   when it is missing, so every program Waystep starts finds the tools of
//!   the same build.
//! - **Session variables** (TTY backend only, where Waystep *is* the
//!   session): `XDG_CURRENT_DESKTOP` and `XDG_SESSION_TYPE` get a value when
//!   the display manager gave none, and the variables naming the displays
//!   (`WAYLAND_DISPLAY`, later `DISPLAY` for XWayland) are passed to D-Bus
//!   and systemd ([`update_activation_environment`]), like sway or niri do:
//!   programs started by D-Bus activation or as systemd user services
//!   (xdg-desktop-portal, notification daemons…) would otherwise not know
//!   which display to connect to. In nested mode, nothing is changed: the
//!   host session owns those variables.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Puts the folder of the running executable first in the `PATH` if it is
/// not there yet. Called at startup, before any thread is started.
pub fn add_own_folder_to_path() {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return;
    };
    let current = std::env::var_os("PATH").unwrap_or_default();
    if let Some(path) = path_with(&dir, &current) {
        tracing::debug!(dir = %dir.display(), "executable folder added to PATH");
        std::env::set_var("PATH", path);
    }
}

/// `PATH` with `dir` first, or `None` when `dir` is already one of its
/// entries (compared after resolving symbolic links, so that `/bin` and
/// `/usr/bin` on a merged-/usr system count as the same folder).
fn path_with(dir: &Path, path: &OsString) -> Option<OsString> {
    let resolve = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let wanted = resolve(dir);
    if std::env::split_paths(path).any(|p| resolve(&p) == wanted) {
        return None;
    }
    let entries: Vec<PathBuf> = std::iter::once(dir.to_path_buf())
        .chain(std::env::split_paths(path).filter(|p| !p.as_os_str().is_empty()))
        .collect();
    std::env::join_paths(entries).ok()
}

/// TTY backend: gives the desktop's name and the session type to the
/// programs Waystep starts when the display manager (or `waystep-session`)
/// did not, then passes them and `WAYLAND_DISPLAY` to D-Bus and systemd.
pub fn export_session(socket: &std::ffi::OsStr) {
    if std::env::var_os("XDG_CURRENT_DESKTOP").is_none() {
        std::env::set_var("XDG_CURRENT_DESKTOP", "Waystep");
    }
    if std::env::var_os("XDG_SESSION_TYPE").is_none() {
        std::env::set_var("XDG_SESSION_TYPE", "wayland");
    }
    std::env::set_var("WAYLAND_DISPLAY", socket);
    update_activation_environment(&["WAYLAND_DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"]);
}

/// Copies the variables `names` (with their current value) into the
/// activation environment of the D-Bus session bus and of the systemd user
/// manager: `dbus-update-activation-environment --systemd NAME…`. Runs in
/// the background; a missing command (no D-Bus session) is only logged.
pub fn update_activation_environment(names: &[&str]) {
    let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    std::thread::spawn(move || {
        let status = std::process::Command::new("dbus-update-activation-environment")
            .arg("--systemd")
            .args(&names)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        match status {
            Ok(s) if s.success() => tracing::debug!(?names, "activation environment updated"),
            Ok(s) => tracing::warn!(?names, %s, "dbus-update-activation-environment failed"),
            Err(err) => tracing::info!(%err, "dbus-update-activation-environment not available"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_folder_goes_first_once() {
        let dir = Path::new("/opt/waystep-test-build/release");
        let path = OsString::from("/usr/local/bin:/usr/bin");
        assert_eq!(
            path_with(dir, &path),
            Some(OsString::from(
                "/opt/waystep-test-build/release:/usr/local/bin:/usr/bin"
            ))
        );
        // Already there (anywhere in the list): unchanged.
        let path = OsString::from("/usr/bin:/opt/waystep-test-build/release");
        assert_eq!(path_with(dir, &path), None);
        // Empty PATH.
        assert_eq!(
            path_with(dir, &OsString::new()),
            Some(OsString::from("/opt/waystep-test-build/release"))
        );
    }
}
