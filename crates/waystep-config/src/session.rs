// SPDX-License-Identifier: GPL-3.0-or-later
//! `session.kdl`: the applications of the session, written by Waystep
//! ("Save Session" in the Session menu) and read back at startup — the
//! equivalent of Window Maker's session save (`WMState`'s application
//! list plus the XSM session manager's client restart).
//!
//! Why a separate file, when `state.kdl` already remembers the dock: the
//! dock is rewritten by Waystep all the time (every icon drag), while the
//! session is explicitly saved by the user (or once, when leaving, see
//! the "Save/Clear Session" menu commands). A file of its own keeps the
//! two lifetimes apart: `Clear Session` removes `session.kdl` and never
//! touches the dock.
//!
//! What is stored, per application:
//! - the command line, read from `/proc/<pid>/cmdline` — this is how the
//!   application is re-launched on restore;
//! - the workspace it lives on, its position and size — applied on restore;
//! - whether it was miniaturized — restored as an icon (Window Maker's
//!   StartHidden style);
//!
//! This crate is the pure part (types, KDL format, `/proc` parsing); the
//! compositor (`crates/waystep/src/session.rs`) collects the live windows
//! and applies the restored session.
//!
//! Rust notions met here: the `kdl` crate (`KdlDocument`, `KdlNode`,
//! `KdlValue`), iterator adaptors (`filter_map`, `take_while`), slices,
//! `std::fs` errors matched by kind (`NotFound` is not an error for us),
//! and `#[cfg(test)]` tests run offline (no Wayland, no real processes).

use std::path::{Path, PathBuf};

use kdl::{KdlDocument, KdlValue};

use crate::{invalid, ConfigError};

/// File name, in the configuration directory (next to `waystep.kdl`).
pub const SESSION_FILE: &str = "session.kdl";

/// One saved application.
///
/// `command` is empty when the command line could not be determined (a
/// client that closed in between, a window without a Wayland client such
/// as an X11 menu): the entry is not written at all in that case — there
/// is nothing to restore from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionApp {
    /// Command line (program, then arguments), exactly as the kernel
    /// reported it. Quoting is already resolved: the kernel splits on the
    /// null bytes of `cmdline`, so `foot -e "htop -d 5"` gives three
    /// arguments, not five words.
    pub command: Vec<String>,
    /// Workspace the window lived on (0 = the first one).
    pub workspace: usize,
    /// The window was miniaturized: restore it as an icon.
    pub miniaturized: bool,
    /// Position of the top left corner, in global logical coordinates
    /// (0 when unknown: the placement policy decides).
    pub x: i32,
    pub y: i32,
    /// Saved size; (0, 0) means "keep the application's default size".
    pub width: i32,
    pub height: i32,
}

/// Contents of `session.kdl` once parsed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// Saved applications, in the order they were written.
    pub apps: Vec<SessionApp>,
}

impl Session {
    /// `session.kdl` next to the configuration file `config`.
    ///
    /// Same rule as [`crate::state::State::path_for`]: a path without a
    /// parent directory gives the file in the current directory.
    pub fn path_for(config: &Path) -> PathBuf {
        config
            .parent()
            .map(|d| d.join(SESSION_FILE))
            .unwrap_or_else(|| PathBuf::from(SESSION_FILE))
    }

    /// Interprets the text of `session.kdl`.
    ///
    /// Only the `session` root node is meaningful; every other root node
    /// is ignored, so a file written by a newer Waystep stays readable.
    /// Inside it, one `app` node per application: the unnamed entries are
    /// the command words, the named entries carry the placement.
    pub fn parse(text: &str) -> Result<Session, ConfigError> {
        let doc: KdlDocument = text.parse()?;
        let mut session = Session::default();
        let Some(root) = doc.nodes().iter().find(|n| n.name().value() == "session") else {
            return Ok(session);
        };
        for node in root.children().map(|c| c.nodes()).unwrap_or_default() {
            if node.name().value() != "app" {
                continue;
            }
            let mut app = SessionApp::default();
            for entry in node.entries() {
                match (entry.name().map(|n| n.value()), entry.value()) {
                    (_, KdlValue::String(s)) if s.contains('\0') => {
                        return Err(invalid("app", "null character not allowed"));
                    }
                    (None, KdlValue::String(s)) => app.command.push(s.clone()),
                    (Some("workspace"), KdlValue::Integer(i)) if *i >= 0 => {
                        app.workspace = *i as usize
                    }
                    (Some("miniaturized"), KdlValue::Bool(b)) => app.miniaturized = *b,
                    (Some("x"), KdlValue::Integer(i)) => app.x = *i as i32,
                    (Some("y"), KdlValue::Integer(i)) => app.y = *i as i32,
                    (Some("width"), KdlValue::Integer(i)) => app.width = *i as i32,
                    (Some("height"), KdlValue::Integer(i)) => app.height = *i as i32,
                    (Some(other), _) => {
                        return Err(invalid("app", format!("unknown property `{other}`")));
                    }
                    _ => return Err(invalid("app", "each argument must be a command word")),
                }
            }
            if app.command.is_empty() || app.command[0].trim().is_empty() {
                return Err(invalid("app", "a command is expected"));
            }
            session.apps.push(app);
        }
        Ok(session)
    }

    /// Reads `path`; a missing file gives an empty session (the normal
    /// case in a first run, not an error).
    ///
    /// A file that fails to parse is reported as an error: the file is
    /// written by Waystep itself, a corrupt one means a bug or a manual
    /// edit gone wrong — silently ignoring it would drop the session.
    pub fn load(path: &Path) -> Result<Session, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Session::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Session::default()),
            Err(source) => Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Removes the file. Returns `true` when a session was actually
    /// deleted; a missing file is already "no session", not an error.
    pub fn clear(path: &Path) -> Result<bool, ConfigError> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Complete KDL text of the session, readable again by [`Session::parse`].
    ///
    /// Applications without a command are dropped while building the text:
    /// the `retain` keeps only the entries that can be re-launched.
    pub fn to_kdl(&self) -> String {
        let mut text = String::from(
            "// Written by Waystep: session to restore at startup (\"Save\
             \x20Session\" in the Session menu), the equivalent of Window\
             \x20Maker's session. Delete this file (or use \"Clear Session\")\
             \x20to start without one.\n",
        );
        text += "session {\n";
        for app in self.apps.iter().filter(|a| !a.command.is_empty()) {
            let args: Vec<String> = app.command.iter().map(|a| crate::edit::quote(a)).collect();
            text += &format!(
                "    app {} workspace={} miniaturized=#{} x={} y={} width={} height={}\n",
                args.join(" "),
                app.workspace,
                app.miniaturized,
                app.x,
                app.y,
                app.width,
                app.height,
            );
        }
        text += "}\n";
        text
    }

    /// Writes the file (atomic replacement, like `state.kdl`), always
    /// owner-only: the command lines may carry secrets.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        crate::edit::write_private(path, &self.to_kdl())
    }
}

/// Splits the raw contents of `/proc/<pid>/cmdline` into arguments.
///
/// The kernel separates the program and its arguments with null bytes,
/// and usually ends the list with an empty last element (`"foot\0-e\0\0"`):
/// `split` on `'\0'` then dropping the trailing empties gives
/// `["foot", "-e"]`. Arguments may legitimately contain spaces
/// (`htop -d 5`): they are never split again here, which is exactly the
/// guarantee the round-trip needs. Empty arguments in the middle are kept
/// (they are rare but valid program data, and the layer below quotes them
/// correctly in KDL).
pub fn parse_cmdline(bytes: &[u8]) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    for (i, b) in bytes.iter().enumerate() {
        if *b == 0 {
            if let Ok(s) = std::str::from_utf8(&bytes[start..i]) {
                parts.push(s.to_owned());
            }
            start = i + 1;
        }
    }
    // The remainder after the last null byte: when the list is not
    // null-terminated (`xeyes` above), the tail is the last argument.
    if start < bytes.len() {
        if let Ok(s) = std::str::from_utf8(&bytes[start..]) {
            parts.push(s.to_owned());
        }
    } else if parts.last().is_some_and(String::is_empty) {
        // A list that ends with a null byte produces a trailing empty
        // part: that is the terminator, not an argument. Only the last
        // one is dropped: an empty argument in the middle is real data.
        parts.pop();
    }
    parts
}

// Tests run offline: no Wayland, no real processes — the file contents are
// literal strings and the kernel output is simulated with byte arrays.
#[cfg(test)]
mod tests {
    use super::*;

    /// Round trip: command with an argument full of spaces and quotes,
    /// placement, miniaturization; then the empty session.
    #[test]
    fn round_trip() {
        let session = Session {
            apps: vec![
                SessionApp {
                    command: vec!["foot".into(), "-e".into(), "htop -d 5".into()],
                    workspace: 1,
                    miniaturized: false,
                    x: 12,
                    y: -3,
                    width: 800,
                    height: 600,
                },
                SessionApp {
                    command: vec!["xeyes\"quoted\"".into()],
                    workspace: 0,
                    miniaturized: true,
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                // No command: never written, never read back.
                SessionApp {
                    command: vec![],
                    workspace: 3,
                    miniaturized: false,
                    x: 40,
                    y: 40,
                    width: 100,
                    height: 100,
                },
            ],
        };
        let text = session.to_kdl();
        // Two writes only: the command-less application is left out.
        assert_eq!(text.matches("    app ").count(), 2, "text: {text}");
        let back = Session::parse(&text).unwrap();
        assert_eq!(back.apps, session.apps[..2]);
    }

    /// A missing `session` block, or a file with only unknown nodes, is
    /// an empty session (forward compatibility).
    #[test]
    fn empty_and_unknown_nodes() {
        assert_eq!(Session::parse("").unwrap().apps, []);
        assert_eq!(
            Session::parse("future whatever=1\nsession {\n    note \"hi\"\n}\n")
                .unwrap()
                .apps,
            []
        );
    }

    /// Syntax and property errors are reported, with their node name.
    #[test]
    fn rejects_broken_files() {
        assert!(Session::parse("session {\n    app\n}\n").is_err());
        assert!(Session::parse("session {\n    app foot nope=1\n}\n").is_err());
        assert!(Session::parse("session {\n    app 1 2 3\n}\n").is_err());
    }

    /// The kernel's `cmdline` format: null bytes, trailing null, empty
    /// argument kept in the middle.
    #[test]
    fn parse_cmdline_splits_on_nulls() {
        assert_eq!(
            parse_cmdline(b"foot\0-e\0htop -d 5\0"),
            vec!["foot", "-e", "htop -d 5"]
        );
        assert_eq!(parse_cmdline(b"foot\0\0"), vec!["foot"]);
        // No trailing null at all (old kernels, hand-crafted data).
        assert_eq!(parse_cmdline(b"xeyes"), vec!["xeyes"]);
        // Empty in the middle: kept, the quoting layer handles it.
        assert_eq!(parse_cmdline(b"a\0\0b"), vec!["a", "", "b"]);
        assert!(parse_cmdline(b"").is_empty());
    }
}
