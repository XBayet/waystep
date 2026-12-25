// SPDX-License-Identifier: GPL-3.0-or-later
//! `state.kdl`: what Waystep remembers from one session to the next (dock
//! contents, current workspace), written by Waystep itself next to
//! `waystep.kdl` — the equivalent of Window Maker's `WMState`.
//!
//! The dock in `state.kdl` takes precedence: the one in `waystep.kdl` only
//! serves to fill it as long as `state.kdl` has none.
//!
//! Why two files: `waystep.kdl` belongs to the user (they write it,
//! comment it, sometimes keep it under version control), whereas the dock
//! contents change with every appicon drag and drop. Writing those changes
//! to a separate file avoids constantly rewriting the configuration.
//!
//! Who uses it:
//! - the compositor (`crates/waystep/src/dock.rs`) reads the state at
//!   startup and rewrites it when the dock, the Clip or the current
//!   workspace changes;
//! - the preferences tool (`waystep-prefs`) reads and modifies it to edit
//!   the dock;
//! - the Window Maker import ([`crate::wmaker`]) stores the imported dock
//!   and Clip in it.
//!
//! The format is KDL, like the configuration: the functions that read a
//! launcher (`parse_launcher`, in `lib.rs`) and write it (`dock_node`,
//! `launcher_line`, in `edit.rs`) are shared.
//!
//! Rust notions met here: `use crate::…` (importing items from other
//! modules of the same library, including those marked `pub(crate)`,
//! visible inside the crate only), `Option` used to tell "not remembered
//! yet" from "empty", lifetimes (`'a`) on returned borrows, slice patterns
//! (`[e]`).

use std::path::{Path, PathBuf};

use kdl::{KdlDocument, KdlValue};

use crate::{
    command_args, edit::dock_node, invalid, parse_desktop_icon, parse_launcher, Config,
    ConfigError, DesktopIcon, Launcher,
};

/// File name, in the configuration directory.
pub const FILE_NAME: &str = "state.kdl";

/// Contents of `state.kdl` once parsed.
///
/// `dock` and `dockapps` are `Option`s: `None` means "the state says
/// nothing, take those of the configuration", whereas `Some(vec![])`
/// means "the user emptied the dock". A plain empty list could not tell
/// these two cases apart.
///
/// `#[derive(Default)]` provides `State::default()`: each field takes its
/// default value (`None`, `0`, empty list, `false`), that is, the state of
/// a first session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// Dock launchers, in order; `None`: not remembered yet.
    pub dock: Option<Vec<Launcher>>,
    /// Dock-apps launched at startup, in order.
    pub dockapps: Option<Vec<Vec<String>>>,
    /// Workspace shown when the session ended (starting from 0).
    pub workspace: usize,
    /// Launchers kept by the Clip, per workspace.
    ///
    /// The outer index is the workspace number. The list may be shorter
    /// than the number of workspaces: the compositor drops the empty
    /// workspaces at the end of the list before writing.
    pub clip: Vec<Vec<Launcher>>,
    /// Persistent desktop icons, per workspace (same layout as `clip`:
    /// outer index = workspace number, empty trailing workspaces not
    /// written).
    pub icons: Vec<Vec<DesktopIcon>>,
    /// Clip collapsed (its icons hidden).
    pub clip_collapsed: bool,
}

impl State {
    /// `state.kdl` next to the configuration file `config`.
    ///
    /// `&Path` is a borrowed path (read-only), `PathBuf` an owned path,
    /// returned to the caller: the same relationship as between `&str` and
    /// `String`. A path without a parent directory gives `state.kdl` in the
    /// current directory.
    pub fn path_for(config: &Path) -> PathBuf {
        config
            .parent()
            .map(|d| d.join(FILE_NAME))
            .unwrap_or_else(|| PathBuf::from(FILE_NAME))
    }

    /// Interprets the text of `state.kdl`.
    ///
    /// Step 1: KDL syntax analysis by the `kdl` library (`text.parse()`
    /// picks the parser from the declared type, `KdlDocument`). A syntax
    /// error goes up through `?`; it is converted automatically into
    /// `ConfigError::Syntax` (see `lib.rs`).
    ///
    /// Step 2: each known root node fills its field. Unlike the
    /// configuration, an unknown node is ignored: a `state.kdl` written by
    /// a newer version of Waystep stays readable.
    pub fn parse(text: &str) -> Result<State, ConfigError> {
        let doc: KdlDocument = text.parse()?;
        let mut state = State::default();
        for node in doc.nodes() {
            match node.name().value() {
                // `dock { launcher …; drawer …; dockapp …; }`: same syntax
                // as the configuration's dock. A `dock` block that is
                // present, even empty, gives `Some`: the dock was remembered.
                "dock" => {
                    let (mut launchers, mut dockapps) = (Vec::new(), Vec::new());
                    for item in node.children().map(|c| c.nodes()).unwrap_or_default() {
                        if item.name().value() == "dockapp" {
                            dockapps.push(command_args(item)?);
                        } else {
                            launchers.push(parse_launcher(item)?);
                        }
                    }
                    state.dock = Some(launchers);
                    state.dockapps = Some(dockapps);
                }
                // `workspace 2`: exactly one argument (slice pattern `[e]`),
                // unnamed, a non-negative integer. The `if` after a pattern
                // is a guard: an extra condition for the arm to
                // apply.
                "workspace" => match node.entries() {
                    [e] if e.name().is_none() => match e.value() {
                        KdlValue::Integer(i) if *i >= 0 => state.workspace = *i as usize,
                        _ => return Err(invalid("workspace", "a positive integer is expected")),
                    },
                    _ => return Err(invalid("workspace", "a positive integer is expected")),
                },
                // `clip collapsed=#true { workspace { launcher …; } … }`:
                // one child block per workspace, in order; the names of the
                // child blocks are not checked, only their position counts.
                "clip" => {
                    state.clip_collapsed = node
                        .get("collapsed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    for ws in node.children().map(|c| c.nodes()).unwrap_or_default() {
                        let mut items = Vec::new();
                        for item in ws.children().map(|c| c.nodes()).unwrap_or_default() {
                            items.push(parse_launcher(item)?);
                        }
                        state.clip.push(items);
                    }
                }
                // `icons { workspace { icon …; } … }`: persistent desktop
                // icons, one child block per workspace, in order (same
                // principle as `clip`).
                "icons" => {
                    for ws in node.children().map(|c| c.nodes()).unwrap_or_default() {
                        let mut items = Vec::new();
                        for item in ws.children().map(|c| c.nodes()).unwrap_or_default() {
                            items.push(parse_desktop_icon(item)?);
                        }
                        state.icons.push(items);
                    }
                }
                // Keys from a newer version: ignored.
                _ => {}
            }
        }
        Ok(state)
    }

    /// Reads `path`; a missing file gives an empty state.
    ///
    /// The `match` sorts the outcomes of the read: success, missing file
    /// (the normal case in the first session, not an error), other I/O
    /// error (permissions, disk), returned with the path involved.
    pub fn load(path: &Path) -> Result<State, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => State::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(source) => Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Launchers in use: those of the state, otherwise those of the configuration.
    ///
    /// This is where the rule "the dock in `state.kdl` takes precedence"
    /// applies. The lifetime `'a` tells the compiler that the returned
    /// slice borrows either `self` or `config`: it must outlive neither of
    /// them. `as_deref` turns `&Option<Vec<T>>` into
    /// `Option<&[T]>`, without copying the list.
    pub fn launchers<'a>(&'a self, config: &'a Config) -> &'a [Launcher] {
        self.dock.as_deref().unwrap_or(&config.dock)
    }

    /// Dock-apps in use: those of the state, otherwise those of the configuration.
    pub fn dockapps<'a>(&'a self, config: &'a Config) -> &'a [Vec<String>] {
        self.dockapps.as_deref().unwrap_or(&config.dockapps)
    }

    /// Complete KDL text of the state, readable again by [`State::parse`].
    ///
    /// Blocks are only written if they carry information: `dock` only if
    /// it was remembered (otherwise the configuration keeps applying),
    /// `clip` only if it holds an icon or is collapsed. The current
    /// workspace is always written.
    pub fn to_kdl(&self) -> String {
        // Explanatory header for whoever opens the file. The `\` at the end
        // of a line continues the string literal on the next line,
        // removing the indentation of the source code.
        let mut text = String::from(
            "// Written by Waystep: dock content and current workspace. Can be edited\n\
             // by hand while Waystep is not running; the dock here takes precedence\n\
             // over the one in waystep.kdl.\n",
        );
        if self.dock.is_some() || self.dockapps.is_some() {
            text += &dock_node(
                self.dock.as_deref().unwrap_or_default(),
                self.dockapps.as_deref().unwrap_or_default(),
            );
            text.push('\n');
        }
        // Clip: one `workspace` block per workspace, empty workspaces
        // included, so that the position of each block stays the workspace
        // number. In `format!`, `{{` produces a literal brace.
        if self.clip.iter().any(|c| !c.is_empty()) || self.clip_collapsed {
            text += &format!("clip collapsed=#{} {{\n", self.clip_collapsed);
            for ws in &self.clip {
                text += "    workspace {\n";
                for l in ws {
                    text += &crate::edit::launcher_line(l, "        ");
                }
                text += "    }\n";
            }
            text += "}\n";
        }
        // Persistent desktop icons: same layout as the Clip (one
        // `workspace` block per workspace, empty ones included), so that
        // the position of each block stays the workspace number.
        if self.icons.iter().any(|w| !w.is_empty()) {
            text += "icons {\n";
            for ws in &self.icons {
                text += "    workspace {\n";
                for d in ws {
                    text += &crate::edit::desktop_icon_line(d, "        ");
                }
                text += "    }\n";
            }
            text += "}\n";
        }
        text += &format!("workspace {}\n", self.workspace);
        text
    }

    /// Writes the file (atomic replacement, permissions and possible
    /// symbolic link preserved).
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        crate::edit::write_atomic(path, &self.to_kdl())
    }
}

// Tests (compiled only by `cargo test`): writing and parsing back the
// state, and the precedence rule between state and configuration.
/// `list` with its item `from` dropped at insertion rank `slot` ("before
/// item `slot`", counted with the item still in place, `list.len()` for
/// the end); `None` if nothing moves. Shared by the dock (drag with the
/// mouse) and `waystep-prefs` (buttons and drag).
pub fn moved<T: Clone>(list: &[T], from: usize, slot: usize) -> Option<Vec<T>> {
    if from >= list.len() {
        return None;
    }
    let slot = slot.min(list.len());
    // Once the item is removed, the ranks after it move back by one.
    let to = if slot > from { slot - 1 } else { slot };
    if to == from {
        return None;
    }
    let mut out = list.to_vec();
    let item = out.remove(from);
    out.insert(to, item);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round trip: what `to_kdl` writes, `parse` reads back identically,
    /// including quotes in a command, a drawer in the Clip, an empty
    /// workspace at the head of the Clip and the completely empty state.
    /// `..Default::default()` fills in the fields of a struct not listed.
    #[test]
    fn a_moved_item_lands_at_its_drop_rank() {
        let apps = ["clock", "mem", "net", "disk"];
        // "disk" dropped before "mem" (rank 1).
        assert_eq!(moved(&apps, 3, 1).unwrap(), ["clock", "disk", "mem", "net"]);
        // "clock" dropped after the last one (rank 4, or beyond).
        assert_eq!(moved(&apps, 0, 9).unwrap(), ["mem", "net", "disk", "clock"]);
        // Dropped just before or after itself: nothing moves.
        assert_eq!(moved(&apps, 1, 1), None);
        assert_eq!(moved(&apps, 1, 2), None);
        assert_eq!(moved(&apps, 7, 0), None);
    }

    #[test]
    fn round_trip() {
        let state = State {
            dock: Some(vec![Launcher {
                command: vec!["foot".into(), "-e".into(), "htop \"x\"".into()],
                icon: Some("utilities-terminal".into()),
                app_id: Some("foot".into()),
                drawer: None,
            }]),
            dockapps: Some(vec![vec!["waystep-clock".into()]]),
            workspace: 2,
            clip: vec![
                vec![],
                vec![Launcher {
                    icon: Some("folder".into()),
                    drawer: Some(crate::Drawer {
                        name: "Tools".into(),
                        items: vec![Launcher {
                            command: vec!["gimp".into()],
                            ..Default::default()
                        }],
                    }),
                    ..Default::default()
                }],
            ],
            clip_collapsed: true,
            icons: vec![],
        };
        assert_eq!(State::parse(&state.to_kdl()).unwrap(), state);
        let empty = State::default();
        assert_eq!(State::parse(&empty.to_kdl()).unwrap(), empty);
    }

    /// Without a dock in the state, the configuration's ones apply; an
    /// empty `dock` block in the state hides them (dock emptied on
    /// purpose). Also checks the rejection of a negative workspace, and
    /// that the window identifier of a launcher without `app-id` is the
    /// program name, without its path.
    #[test]
    fn state_dock_takes_precedence() {
        let config =
            Config::parse(r#"dock { launcher "foot"; dockapp "waystep-clock"; }"#).unwrap();
        let none = State::default();
        assert_eq!(none.launchers(&config)[0].command, ["foot"]);
        assert_eq!(none.dockapps(&config).len(), 1);
        let emptied = State::parse("dock {\n}\n").unwrap();
        assert!(emptied.launchers(&config).is_empty());
        assert!(emptied.dockapps(&config).is_empty());
        assert!(State::parse("workspace -1").is_err());
        assert_eq!(
            Launcher {
                command: vec!["/usr/bin/foot".into()],
                icon: None,
                app_id: None,
                drawer: None
            }
            .window_id(),
            "foot"
        );
    }

    /// Round trip of the desktop icons: what `to_kdl` writes, `parse`
    /// reads back identically (command with quotes, custom icon, negative
    /// position, empty first workspace kept to preserve the indices).
    /// An icon without a command is rejected.
    #[test]
    fn desktop_icons_round_trip() {
        let state = State {
            icons: vec![
                vec![],
                vec![DesktopIcon {
                    command: vec!["foot".into(), "-e".into(), "htop \"x\"".into()],
                    icon: Some("utilities-terminal".into()),
                    app_id: Some("foot".into()),
                    x: 120,
                    y: -40,
                }],
            ],
            ..Default::default()
        };
        assert_eq!(State::parse(&state.to_kdl()).unwrap(), state);
        assert!(State::parse("icons { workspace { icon x=1 y=2; } }").is_err());
        // Unknown property rejected, unknown node inside `icons` too.
        assert!(State::parse("icons { workspace { icon \"foot\" z=1; } }").is_err());
        assert!(State::parse("icons { workspace { launcher \"foot\"; } }").is_err());
    }
}
