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
/// not there yet — and only if the folder is [safe for that]
/// ([`safe_for_path`]). Called at startup, before any thread is started.
pub fn add_own_folder_to_path() {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return;
    };
    if !safe_for_path(&dir) {
        tracing::debug!(
            dir = %dir.display(),
            "executable folder not added to PATH (not owned by the user, or writable by others)"
        );
        return;
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    if let Some(path) = path_with(&dir, &current) {
        tracing::debug!(dir = %dir.display(), "executable folder added to PATH");
        std::env::set_var("PATH", path);
    }
}

/// Whether a folder may be put first in the `PATH` (or used to resolve a
/// program name): owned by the current user, not writable by the others,
/// and writable by its group only when that group is the user's own
/// private group (the usual setup with a `002` umask, Debian or Ubuntu:
/// every user has a group of the same name with no other member). A folder
/// that someone else can write to would let them shadow any program
/// Waystep starts (`waystep-prefs`, a terminal, a dock-app…) with one of
/// their own.
///
/// Installation folders (`/usr/bin`, owned by root) fail the ownership
/// test — but they are already in the `PATH`, where [`path_with`] skips
/// them; the check only gates the *promotion* of a private folder (a
/// build folder) to the front.
pub(crate) fn safe_for_path(dir: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Ok(meta) = std::fs::metadata(dir) else {
        return false;
    };
    let mode = meta.permissions().mode();
    meta.is_dir()
        && meta.uid() == unsafe { libc::getuid() }
        && mode & 0o002 == 0
        && (mode & 0o020 == 0 || private_group(meta.gid()))
}

/// Whether `gid` is the current user's private group: their primary
/// group, named like them, with no member listed besides.
///
/// `getpwuid` and `getgrgid` return pointers into static buffers of the C
/// library; they are read at once, on the thread that called them (the
/// main thread: startup and spawning).
fn private_group(gid: u32) -> bool {
    use std::ffi::CStr;
    // SAFETY: the pointers are checked for null and read immediately,
    // before any other call that could reuse the C library's buffers.
    unsafe {
        let uid = libc::getuid();
        if gid != libc::getgid() {
            return false;
        }
        let pw = libc::getpwuid(uid);
        if pw.is_null() {
            return false;
        }
        let user = CStr::from_ptr((*pw).pw_name).to_owned();
        let gr = libc::getgrgid(gid);
        if gr.is_null() {
            return false;
        }
        let group = CStr::from_ptr((*gr).gr_name);
        let members = (*gr).gr_mem;
        group == user.as_c_str() && (members.is_null() || (*members).is_null())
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

    /// `safe_for_path` requires a folder owned by the current user and
    /// not writable by the group or the others.
    #[test]
    fn safe_for_path_checks_ownership_and_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("waystep-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A private folder (0700) owned by the current user: safe.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(safe_for_path(&dir));
        // Writable by the others: not safe.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!safe_for_path(&dir));
        // Writable by the group: safe only when it is the user's private
        // group (the folder gets the user's primary group here).
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o770)).unwrap();
        let gid = std::os::unix::fs::MetadataExt::gid(&std::fs::metadata(&dir).unwrap());
        assert_eq!(safe_for_path(&dir), private_group(gid));
        // Readable by the group only (0750): safe.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750)).unwrap();
        assert!(safe_for_path(&dir));
        // A file, whatever its mode: only folders may be promoted.
        let file = dir.join("file");
        std::fs::write(&file, b"x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!safe_for_path(&file));
        // A path that does not exist: not safe.
        assert!(!safe_for_path(&dir.join("does-not-exist")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
