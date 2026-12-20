// SPDX-License-Identifier: GPL-3.0-or-later
//! Programmatic editing of the configuration file (preferences tool),
//! keeping the comments and the formatting of everything that is not
//! touched.
//!
//! Who uses it: the preferences tool (`waystep-prefs`, both the command
//! line and the GTK4 interface), the compositor's menu (theme choice, Clip
//! attraction: applied, then saved) and the Window Maker import
//! ([`crate::wmaker`]). All of them go through [`ConfigEditor`].
//!
//! Principle: the file is not regenerated from [`Config`]. We keep the KDL
//! document as it was read (the `kdl` library preserves the comments and
//! whitespace of each node) and replace only the node concerned, written
//! as a small KDL fragment. What is not modified stays byte for byte the
//! same; comments placed before a replaced node are carried over to the
//! new one.
//!
//! Before writing, [`ConfigEditor::save`] parses the result again with
//! [`Config::parse`]: we never save a file that Waystep could not load.
//! The write itself is atomic (`write_atomic`), also used by
//! `state.rs`.
//!
//! Rust notions met here: `&mut self` (methods that modify the object),
//! `Option<&str>` as a parameter (optional argument), closures called
//! immediately to group several `?`, `pub(crate)` (visible inside the
//! crate, not outside), `use` local to a function.

use std::path::{Path, PathBuf};

use kdl::{KdlDocument, KdlNode, KdlValue};

use crate::{
    Config, ConfigError, Keyboard, Language, Launcher, Locale, OutputConfig, OutputTransform,
    Placement, DEFAULT_CONFIG,
};

/// KDL value of a string, quotes and escapes included.
///
/// We delegate to the `kdl` library rather than adding quotes by hand: a
/// command containing `"` or `\` thus stays correctly escaped. Every
/// string written into the fragments goes through here.
pub fn quote(s: &str) -> String {
    KdlValue::String(s.to_owned()).to_string()
}

/// Inverse of `OutputTransform::from_str` (in `lib.rs`): the name to write
/// to the file. `&'static str`: a string literal, valid for the whole run
/// of the program, so it can be returned without an owner.
fn transform_name(t: OutputTransform) -> &'static str {
    match t {
        OutputTransform::Normal => "normal",
        OutputTransform::Rotate90 => "90",
        OutputTransform::Rotate180 => "180",
        OutputTransform::Rotate270 => "270",
        OutputTransform::Flipped => "flipped",
        OutputTransform::Flipped90 => "flipped-90",
        OutputTransform::Flipped180 => "flipped-180",
        OutputTransform::Flipped270 => "flipped-270",
    }
}

/// Configuration file opened for editing.
///
/// The fields are private (no `pub`): the document is only modified
/// through the `set_…` methods, which always produce valid KDL. Nothing
/// is written to disk before [`ConfigEditor::save`].
pub struct ConfigEditor {
    /// KDL document in memory, with its comments and formatting.
    doc: KdlDocument,
    /// Original file, where `save` will write.
    path: PathBuf,
}

impl ConfigEditor {
    /// Opens the file; if it does not exist, starts from the (commented)
    /// default configuration, which will be written on save.
    ///
    /// `Self` designates the type of the `impl`, here `ConfigEditor`. The
    /// guard `if e.kind() == NotFound` tells a missing file (the normal case
    /// on first use) apart from real read errors.
    pub fn open(path: &Path) -> Result<Self, ConfigError> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_CONFIG.to_owned(),
            Err(source) => {
                return Err(ConfigError::Io {
                    path: path.to_owned(),
                    source,
                })
            }
        };
        Ok(ConfigEditor {
            doc: text.parse()?,
            path: path.to_owned(),
        })
    }

    /// Opens the user's file (~/.config/waystep/waystep.kdl).
    ///
    /// `ok_or_else` turns the `Option` from `user_path` into a `Result`: if
    /// no path can be determined, we build an explicit I/O error rather
    /// than panicking.
    pub fn open_user() -> Result<Self, ConfigError> {
        let path = Config::user_path().ok_or_else(|| ConfigError::Io {
            path: PathBuf::from("~/.config/waystep/waystep.kdl"),
            source: std::io::Error::other("ni XDG_CONFIG_HOME ni HOME"),
        })?;
        Self::open(&path)
    }

    /// Path of the edited file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Current KDL text of the document, modifications included.
    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// Configuration as it would be loaded.
    pub fn config(&self) -> Result<Config, ConfigError> {
        Config::parse(&self.text())
    }

    /// Replaces the root node `name` whose first argument is `first_arg`
    /// (or the first `name` node if `None`) with the KDL `snippet` (a
    /// single node); appends it at the end if it does not exist. The
    /// comments that preceded the old node are kept.
    ///
    /// This is the heart of the module: almost every `set_…` method builds
    /// a text fragment and then calls `put`. Going through KDL text, parsed
    /// again by the library, guarantees a well-formed and readable node,
    /// without building the tree by hand.
    fn put(
        &mut self,
        name: &str,
        first_arg: Option<&str>,
        snippet: &str,
    ) -> Result<(), ConfigError> {
        // Step 1: parse the fragment and extract the node from it. `expect`
        // stops the program with this message if the fragment is empty:
        // that is a programming error (callers always provide a node), not
        // a user error.
        let parsed: KdlDocument = snippet.parse()?;
        let node = parsed
            .nodes()
            .first()
            .cloned()
            .expect("KDL fragment of a single node");
        // Step 2: find the node to replace (the borrow ends there), then
        // hand everything to `place` for writing.
        let index = self.find(name, first_arg);
        self.place(index, node);
        Ok(())
    }

    /// Writes `node` at position `index` of the root nodes, or appends it
    /// at the end when `index` is `None`.
    ///
    /// The comments that preceded a replaced node are carried over to the
    /// new one. Extracted from `put` so that a setter that locates its
    /// node by itself (backdrop: its first argument is an integer, which
    /// `find` does not match) reuses the same mechanics.
    fn place(&mut self, index: Option<usize>, mut node: KdlNode) {
        let nodes = self.doc.nodes_mut();
        match index {
            Some(i) => {
                // The new node takes over what surrounded the old one: the
                // comments that precede it and its line ending (otherwise
                // the next node would be glued to it).
                let old = nodes[i]
                    .format()
                    .map(|f| (f.leading.clone(), f.terminator.clone()));
                if let (Some((leading, terminator)), Some(f)) = (old, node.format_mut()) {
                    f.leading = leading;
                    f.terminator = if terminator.is_empty() {
                        "\n".into()
                    } else {
                        terminator
                    };
                }
                nodes[i] = node;
            }
            // New node: at the very end of the file, after the comments
            // that follow the last node (the default file ends with a long
            // block of commented-out settings), preceded by an empty line
            // and ended by a line break. Left before those comments and
            // without a line ending, it was glued to the first of them.
            None => {
                let trailing = self
                    .doc
                    .format_mut()
                    .map(|f| std::mem::take(&mut f.trailing))
                    .unwrap_or_default();
                let trailing = trailing.trim_end();
                if let Some(f) = node.format_mut() {
                    f.leading = if trailing.is_empty() {
                        "\n".into()
                    } else {
                        format!("{trailing}\n\n")
                    };
                    f.terminator = "\n".into();
                }
                self.doc.nodes_mut().push(node);
            }
        }
    }

    /// Index of the root node `name` (whose first string argument is
    /// `first_arg`, if given), or `None`.
    ///
    /// `is_none_or`: true if no `first_arg` is requested, otherwise the
    /// condition is applied. The pattern `Some(KdlValue::String(s)) if s == a`
    /// in `matches!` opens two levels of wrapping at once.
    fn find(&self, name: &str, first_arg: Option<&str>) -> Option<usize> {
        // The last node with that name: it is the one parsing keeps.
        self.doc.nodes().iter().rposition(|n| {
            n.name().value() == name
                && first_arg.is_none_or(|a| {
                    matches!(n.entries().first().map(|e| e.value()), Some(KdlValue::String(s)) if s == a)
                })
        })
    }

    /// Removes the root node `name` (the one whose first argument is
    /// `first_arg`, if given).
    pub fn remove(&mut self, name: &str, first_arg: Option<&str>) {
        if let Some(i) = self.find(name, first_arg) {
            self.doc.nodes_mut().remove(i);
        }
    }

    /// Replaces (or adds) a whole root node, written in KDL: a complete
    /// `menu`, `autostart "prog"`… `first_arg` tells repeated nodes apart.
    ///
    /// Public variant of `put`: the node name is read from the fragment
    /// itself. Used by the Window Maker import and the menu editor. An
    /// empty fragment gives a `ConfigError::Invalid` error.
    pub fn put_node(&mut self, first_arg: Option<&str>, snippet: &str) -> Result<(), ConfigError> {
        let parsed: KdlDocument = snippet.parse()?;
        let name = parsed
            .nodes()
            .first()
            .map(|n| n.name().value().to_owned())
            .ok_or_else(|| crate::invalid("fragment", "a KDL node is expected"))?;
        self.put(&name, first_arg, snippet)
    }

    /// Attributes of one application (`app "id" { … }`), replacing the
    /// block of the same application; an empty set removes the block.
    pub fn set_app(&mut self, attrs: &crate::AppAttributes) -> Result<(), ConfigError> {
        if attrs.is_empty() {
            self.remove("app", Some(&attrs.id));
            Ok(())
        } else {
            self.put("app", Some(&attrs.id), &attrs.to_kdl())
        }
    }

    /// Desktop wallpaper of one workspace (`backdrop "path"` for all the
    /// workspaces, `backdrop N "path"` for workspace N — written from 1),
    /// or none to withdraw it.
    ///
    /// The other setters go through `put`, whose `find` only matches a
    /// first *string* argument; here the first argument is an integer
    /// (the workspace) or no first argument at all, so the matching is
    /// done in this method and the writing delegates to `place`.
    pub fn set_backdrop(
        &mut self,
        workspace: Option<usize>,
        path: Option<&str>,
    ) -> Result<(), ConfigError> {
        // True for the `backdrop` nodes concerned by this scope:
        // `backdrop N "…"` for workspace `workspace`, every
        // `backdrop "…"` (no number) when `workspace` is `None`.
        let is_scope = |n: &KdlNode| match workspace {
            Some(ws) => matches!(
                n.entries().first().map(|e| e.value()),
                Some(KdlValue::Integer(i)) if *i == ws as i128 + 1
            ),
            None => !matches!(
                n.entries().first().map(|e| e.value()),
                Some(KdlValue::Integer(_))
            ),
        };
        let is_backdrop = |n: &KdlNode| n.name().value() == "backdrop" && is_scope(n);
        // Removal: `retain` keeps every node that is *not* one of ours.
        // No scope without a number? Then there is only the per-workspace
        // removal case — done here too, so `retain` handles both.
        let Some(path) = path else {
            self.doc.nodes_mut().retain(|n| !is_backdrop(n));
            return Ok(());
        };
        // `workspace.map(...)`: the "1 " prefix of `backdrop 1 "path"`, or
        // nothing for the scope of all the workspaces. The number written
        // in the file is the workspace + 1 (the file is for humans).
        let prefix = workspace.map(|w| format!("{} ", w + 1)).unwrap_or_default();
        let snippet = format!("backdrop {prefix}{}", quote(path));
        let parsed: KdlDocument = snippet.parse()?;
        let node = parsed
            .nodes()
            .first()
            .cloned()
            .expect("fragment KDL d'un seul nœud");
        let index = self.doc.nodes().iter().position(is_backdrop);
        self.place(index, node);
        Ok(())
    }

    /// Shortcut `combo` → `action` (KDL of an action, `workspace 2`) in
    /// the `binds` block, replacing the one with the same combination; the
    /// other shortcuts and the comments stay.
    ///
    /// The combination is compared as written (`Alt+1` and `Mod1+1` are
    /// two different nodes). `format!`: `{action}` inserts the variable of
    /// the same name, `{{` and `}}` give literal braces.
    pub fn set_bind(&mut self, combo: &str, action: &str) -> Result<(), ConfigError> {
        let snippet = format!("{} {{ {action}; }}", quote(combo));
        self.set_child("binds", combo, Some(&snippet))
    }

    /// Root integer: `raise-delay 300`.
    pub fn set_int(&mut self, name: &str, value: i64) -> Result<(), ConfigError> {
        self.put(name, None, &format!("{name} {value}"))
    }

    /// Hot corner `corner` (`top-left`…) → KDL action, or none.
    pub fn set_hot_corner(
        &mut self,
        corner: &str,
        action: Option<&str>,
    ) -> Result<(), ConfigError> {
        let snippet = action.map(|a| format!("{corner} {{ {a}; }}"));
        self.set_child("hot-corners", corner, snippet.as_deref())
    }

    /// Delay of the hot corners (ms).
    pub fn set_hot_corner_delay(&mut self, ms: u32) -> Result<(), ConfigError> {
        self.set_child("hot-corners", "delay", Some(&format!("delay {ms}")))
    }

    /// Child `child` of the root block `block` replaced by `snippet` (or
    /// removed); the other children and the comments stay.
    ///
    /// Used for blocks in which each child is an independent setting:
    /// `binds` (one child per combination) and `hot-corners` (one child per
    /// corner, plus `delay`). The variable name `bind` comes from the first
    /// use, but the child can be any of them.
    fn set_child(
        &mut self,
        block: &str,
        child: &str,
        snippet: Option<&str>,
    ) -> Result<(), ConfigError> {
        // Step 1: parse the child's fragment, if there is one (`None`:
        // remove the child).
        let mut bind = match snippet {
            Some(s) => {
                let parsed: KdlDocument = s.parse()?;
                Some(parsed.nodes()[0].clone())
            }
            None => None,
        };
        // Step 2: make sure the parent block exists. Removing a child from
        // a missing block has nothing to do; adding one first creates the
        // empty block.
        if self.find(block, None).is_none() {
            if bind.is_none() {
                return Ok(());
            }
            self.put(block, None, &format!("{block} {{\n}}"))?;
        }
        // Step 3: access the block's children (`ensure_children` creates
        // the `{ }` part if the node had none).
        let i = self.find(block, None).expect("block present");
        let binds = &mut self.doc.nodes_mut()[i];
        let children = binds.ensure_children();
        let nodes = children.nodes_mut();
        // Step 4: removal. `take()` moves the value out of the `Option`,
        // leaving `None` in its place; `retain` keeps the children that do
        // not have this name.
        let Some(mut bind) = bind.take() else {
            nodes.retain(|n| n.name().value() != child);
            return Ok(());
        };
        // Step 5: add or replace. Formatting of a new child: indented by
        // four spaces, one line per child.
        if let Some(f) = bind.format_mut() {
            f.leading = "    ".into();
            f.terminator = "\n".into();
        }
        // The last existing shortcut gets a line break before the new one.
        if let Some(f) = nodes.last_mut().and_then(|n| n.format_mut()) {
            if !f.terminator.contains('\n') {
                f.terminator = "\n".into();
            }
        }
        // A child with the same name exists: it is replaced in place, with
        // its formatting (and therefore its comments). Otherwise, append.
        match nodes.iter().position(|n| n.name().value() == child) {
            Some(j) => {
                if let (Some(old), Some(f)) = (nodes[j].format().cloned(), bind.format_mut()) {
                    f.leading = old.leading;
                    f.terminator = old.terminator;
                }
                nodes[j] = bind;
            }
            None => nodes.push(bind),
        }
        Ok(())
    }

    /// Root node with string arguments: `terminal "foot" "-e"`, `icon-theme "Papirus"`.
    ///
    /// `args.iter().map(…).collect()`: each argument is turned into an
    /// escaped KDL string and the whole is gathered into a new `Vec`,
    /// which `join` assembles with spaces.
    pub fn set_strings(&mut self, name: &str, args: &[String]) -> Result<(), ConfigError> {
        let args: Vec<String> = args.iter().map(|a| quote(a)).collect();
        self.put(name, None, &format!("{name} {}", args.join(" ")))
    }

    /// Root boolean: `xwayland #true`. In KDL 2, booleans are written
    /// `#true` and `#false`.
    pub fn set_bool(&mut self, name: &str, value: bool) -> Result<(), ConfigError> {
        self.put(
            name,
            None,
            &format!("{name} {}", if value { "#true" } else { "#false" }),
        )
    }

    /// Placement of new windows. The `match` is exhaustive: if a variant
    /// is added to `Placement`, the compiler reports the omission.
    pub fn set_placement(&mut self, p: Placement) -> Result<(), ConfigError> {
        let v = match p {
            Placement::Smart => "smart",
            Placement::Cascade => "cascade",
            Placement::Center => "center",
        };
        self.set_strings("placement", &[v.to_owned()])
    }

    /// Workspace names (always written as names, never as a mere
    /// count).
    pub fn set_workspaces(&mut self, names: &[String]) -> Result<(), ConfigError> {
        self.set_strings("workspaces", names)
    }

    /// Complete `keyboard` block. Empty fields (layout, variant, options)
    /// are not written: libxkbcommon then chooses on its own. The repeat
    /// delays are always written.
    pub fn set_keyboard(&mut self, k: &Keyboard) -> Result<(), ConfigError> {
        let mut body = String::new();
        if !k.layout.is_empty() {
            body += &format!("    layout {}\n", quote(&k.layout));
        }
        if !k.variant.is_empty() {
            body += &format!("    variant {}\n", quote(&k.variant));
        }
        if let Some(o) = k.options.as_deref().filter(|o| !o.is_empty()) {
            body += &format!("    options {}\n", quote(o));
        }
        body += &format!(
            "    repeat-delay {}\n    repeat-rate {}\n",
            k.repeat_delay, k.repeat_rate
        );
        self.put("keyboard", None, &format!("keyboard {{\n{body}}}"))
    }

    /// Settings of an output (replaces the existing ones).
    ///
    /// An output is a connected screen; it is designated by its name
    /// (`eDP-1`, `DP-2`…), hence `first_arg = Some(&o.name)` so as to touch
    /// only that screen's block. Without any setting, the block is removed
    /// rather than left empty.
    pub fn set_output(&mut self, o: &OutputConfig) -> Result<(), ConfigError> {
        // Block body: one line per setting that is set. `if let Some(m)`
        // only runs the branch if the `Option` holds a value.
        let mut body = String::new();
        // Refresh rate stored in mHz (59950), written in Hz (`@59.95`).
        if let Some(m) = o.mode {
            let refresh = if m.refresh_mhz > 0 {
                format!("@{}", m.refresh_mhz as f64 / 1000.0)
            } else {
                String::new()
            };
            body += &format!("    mode \"{}x{}{refresh}\"\n", m.width, m.height);
        }
        // `{s:?}` (debug format) always writes a decimal part for an `f64`
        // (`2.0` and not `2`): the value stays a KDL decimal number.
        if let Some(s) = o.scale {
            body += &format!("    scale {s:?}\n");
        }
        if let Some(t) = o.transform {
            body += &format!("    transform \"{}\"\n", transform_name(t));
        }
        if let Some((x, y)) = o.position {
            body += &format!("    position x={x} y={y}\n");
        }
        if body.is_empty() {
            self.remove("output", Some(&o.name));
            return Ok(());
        }
        self.put(
            "output",
            Some(&o.name),
            &format!("output {} {{\n{body}}}", quote(&o.name)),
        )
    }

    /// Language of Waystep's user interface.
    pub fn set_language(&mut self, l: Language) -> Result<(), ConfigError> {
        let v = match l {
            Language::Auto => "auto",
            Language::Fr => "fr",
            Language::En => "en",
            Language::De => "de",
            Language::It => "it",
            Language::Es => "es",
            Language::Pt => "pt",
        };
        self.set_strings("language", &[v.to_owned()])
    }

    /// Locale of launched programs (LANG, LC_TIME…).
    ///
    /// The keys are walked in the fixed order of `Locale::KEYS` and only
    /// those that have a value are kept (`filter_map`). `collect()` into a
    /// `String` concatenates the lines directly. Without any value, the
    /// `locale` block is removed.
    pub fn set_locale(&mut self, locale: &Locale) -> Result<(), ConfigError> {
        let body: String = Locale::KEYS
            .iter()
            .filter_map(|k| locale.get(k).map(|v| format!("    {k} {}\n", quote(v))))
            .collect();
        if body.is_empty() {
            self.remove("locale", None);
            return Ok(());
        }
        self.put("locale", None, &format!("locale {{\n{body}}}"))
    }

    /// Launchers and dock-apps of the dock.
    ///
    /// Replaces the whole `dock` block, header comments preserved. The dock
    /// in use is normally the one from `state.kdl` (see `state.rs`); this
    /// block only matters as long as the state has none.
    pub fn set_dock(
        &mut self,
        launchers: &[Launcher],
        dockapps: &[Vec<String>],
    ) -> Result<(), ConfigError> {
        self.put("dock", None, &dock_node(launchers, dockapps))
    }

    /// Checks, then writes the file (atomic replacement).
    ///
    /// The check parses the text again as Waystep would at startup: an
    /// error stops the save (through `?`) and the file on disk stays
    /// intact. A final line break is also added if it is missing.
    pub fn save(&self) -> Result<(), ConfigError> {
        let mut text = self.text();
        Config::parse(&text)?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        write_atomic(&self.path, &text)
    }
}

/// Replaces `path` with `text` without ever leaving a half-written file:
/// a temporary file specific to the process, `fsync`, then a rename. A
/// symbolic link (dotfiles) is followed and its target replaced; the
/// permissions of the existing file are preserved.
///
/// Why: if Waystep or the machine stops in the middle of a direct write,
/// the file would be truncated. A rename, on the other hand, is atomic on
/// a single file system: one sees either the old file or the new one,
/// never a mix. The temporary name contains the process ID, so that two
/// programs (compositor and preferences) do not write to the same
/// temporary file.
///
/// `pub(crate)`: usable by `state.rs`, but not exported outside the
/// library.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), ConfigError> {
    write_atomic_mode(path, text, false)
}

/// [`write_atomic`] for a file that must stay private whatever it was
/// before: written owner-only (`0600`) every time, so that a file created
/// readable by all by an older version is tightened on its next write.
/// For `session.kdl`, whose command lines may carry secrets.
pub(crate) fn write_private(path: &Path, text: &str) -> Result<(), ConfigError> {
    write_atomic_mode(path, text, true)
}

/// Body of [`write_atomic`] and [`write_private`].
fn write_atomic_mode(path: &Path, text: &str, private: bool) -> Result<(), ConfigError> {
    // `use` placed inside the function: the `Write` trait (which provides
    // `write_all`) is imported only here. In Rust, a trait method can
    // only be called if the trait is in scope.
    use std::io::Write;
    // Step 1: resolve a possible symbolic link. `canonicalize` fails if
    // the file does not exist yet; the path is then kept as is.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    // Closure that wraps an I/O error with the path concerned; passed to
    // `map_err` below.
    let io = |source| ConfigError::Io {
        path: target.clone(),
        source,
    };
    // Step 2: create the directory (first configuration).
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Step 3: write the hidden temporary file (`.waystep.kdl.1234.0.tmp`)
    // next to the target, with the old file's permissions, force it to
    // disk (`sync_all`), then rename it over the target.
    //
    // The name carries the process id *and* the current time in
    // nanoseconds: two writers never collide, and a name cannot be
    // predicted well enough to race the write.
    //
    // `create_new` (O_CREAT|O_EXCL) refuses to open an entry that already
    // exists — including a symbolic link planted where the temporary file
    // is expected: the write can then not land in a file chosen by someone
    // else (a plain `File::create` would follow it). On a collision (a
    // name already taken) the loop retries with the next attempt number.
    //
    // The operations are grouped in a closure that is called right away
    // (`(|| { … })()`): each `?` in it only leaves the closure, which lets
    // us collect the error in `result` and clean up before returning
    // it.
    let old_permissions = std::fs::metadata(&target).ok().map(|m| m.permissions());
    // The temporary path lives outside the closure: the cleanup below
    // removes it when the write failed.
    let mut tmp = target.clone();
    let result = (|| {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let mut file = None;
        for attempt in 0..3u32 {
            tmp = target.with_file_name(format!(
                ".{name}.{}.{}.{}.tmp",
                std::process::id(),
                nanos,
                attempt
            ));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
            {
                Ok(f) => {
                    file = Some(f);
                    break;
                }
                // Name taken: retry with the next attempt number.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        let mut file = file.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "no free temporary file name",
            )
        })?;
        // A new file is owner-only (`0600`): the configuration and the
        // saved session hold command lines, which may carry secrets. An
        // existing file keeps its own permissions.
        file.set_permissions(match &old_permissions {
            Some(p) if !private => p.clone(),
            _ => std::fs::Permissions::from_mode(0o600),
        })?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, &target)
    })();
    // Step 4: on failure, remove the temporary file. `let _ =`
    // deliberately ignores the result of this cleanup.
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(io)
}

/// `dock { launcher …; dockapp …; }` node (configuration and state.kdl).
///
/// Launchers first, then dock-apps: that is also the display order in the
/// dock, the dock-apps taking the tiles below the launchers.
pub(crate) fn dock_node(launchers: &[Launcher], dockapps: &[Vec<String>]) -> String {
    let mut body = String::new();
    for l in launchers {
        body += &launcher_line(l, "    ");
    }
    for d in dockapps {
        let args: Vec<String> = d.iter().map(|a| quote(a)).collect();
        body += &format!("    dockapp {}\n", args.join(" "));
    }
    format!("dock {{\n{body}}}")
}

/// `launcher …` or `drawer "name" { … }`, indented by `indent`.
///
/// Recursive function: a drawer writes each of its launchers by calling
/// itself with four more spaces of indentation. The `icon=` and `app-id=`
/// properties are only written when they are set. Inverse of
/// `parse_launcher` and `parse_drawer` (`lib.rs`).
pub(crate) fn launcher_line(l: &Launcher, indent: &str) -> String {
    let mut props = String::new();
    if let Some(i) = &l.icon {
        props += &format!(" icon={}", quote(i));
    }
    if let Some(a) = &l.app_id {
        props += &format!(" app-id={}", quote(a));
    }
    if let Some(d) = &l.drawer {
        let mut inner = String::new();
        for item in &d.items {
            inner += &launcher_line(item, &format!("{indent}    "));
        }
        return format!(
            "{indent}drawer {}{props} {{\n{inner}{indent}}}\n",
            quote(&d.name)
        );
    }
    let args: Vec<String> = l.command.iter().map(|a| quote(a)).collect();
    format!("{indent}launcher {}{props}\n", args.join(" "))
}

/// `icon …` of the desktop icons block (`state.kdl`), indented by
/// `indent`.
///
/// Inverse of `parse_desktop_icon` (`lib.rs`): same syntax as
/// `launcher_line`, plus the `x` and `y` position, which is always
/// written (an icon without a position could not be put back where the
/// user left it).
pub(crate) fn desktop_icon_line(d: &crate::DesktopIcon, indent: &str) -> String {
    let mut props = String::new();
    if let Some(i) = &d.icon {
        props += &format!(" icon={}", quote(i));
    }
    if let Some(a) = &d.app_id {
        props += &format!(" app-id={}", quote(a));
    }
    props += &format!(" x={} y={}", d.x, d.y);
    let args: Vec<String> = d.command.iter().map(|a| quote(a)).collect();
    format!("{indent}icon {}{props}\n", args.join(" "))
}

// Editing tests: comment preservation, in-place replacement, adding
// missing nodes, atomic write. Compiled only by
// `cargo test`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputMode;

    /// Editor over an in-memory text, without a file (the path is never
    /// used as long as `save` is not called). The test module being inside
    /// `edit`, it can fill in the private fields.
    fn editor(text: &str) -> ConfigEditor {
        ConfigEditor {
            doc: text.parse().unwrap(),
            path: PathBuf::from("/nonexistent"),
        }
    }

    /// The comments above replaced nodes stay attached to their node, and
    /// the new values parse back correctly.
    #[test]
    fn keeps_comments_and_replaces_in_place() {
        let mut e = editor(
            "// my terminal\nterminal \"foot\"\n\n// my screens\noutput \"DP-1\" { scale 2.0; }\n",
        );
        e.set_strings("terminal", &["alacritty".into()]).unwrap();
        e.set_output(&OutputConfig {
            name: "DP-1".into(),
            scale: Some(1.5),
            mode: Some(OutputMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 59_950,
            }),
            transform: Some(OutputTransform::Rotate90),
            position: Some((0, 0)),
        })
        .unwrap();
        let text = e.text();
        assert!(text.contains("// my terminal\nterminal"), "{text}");
        assert!(text.contains("// my screens\noutput"), "{text}");
        let c = e.config().unwrap();
        assert_eq!(c.terminal, ["alacritty"]);
        let dp = c.output("DP-1").unwrap();
        assert_eq!(dp.scale, Some(1.5));
        assert_eq!(dp.transform, Some(OutputTransform::Rotate90));
        assert_eq!(dp.mode.unwrap().refresh_mhz, 59_950);
    }

    /// The dotfiles case: the configuration is a symbolic link to a file
    /// with mode `0600`. After writing, the link is still a link, its
    /// target has the new contents and the same permissions, and no
    /// temporary file is left lying around in the directory.
    #[test]
    fn atomic_write_keeps_symlink_and_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("waystep-atomic-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("dots")).unwrap();
        let real = dir.join("dots/waystep.kdl");
        std::fs::write(&real, "terminal \"a\"\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("waystep.kdl");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, "terminal \"b\"\n").unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "terminal \"b\"\n");
        let mode = std::fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read_dir(dir.join("dots")).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file written for the first time (no previous version to inherit
    /// the permissions of) is owner-only: the configuration and the saved
    /// session carry command lines, which may hold secrets.
    #[test]
    fn private_file_is_tightened() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("waystep-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("session.kdl");
        // Written readable by all by an older version.
        std::fs::write(&target, "old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&target, "app \"foot\"\n").unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // An ordinary write keeps the permissions it finds.
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&target, "x").unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn first_write_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("waystep-atomic-new-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("session.kdl");
        write_atomic(&target, "app \"foot\"\n").unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // No temporary file left behind, and a second write keeps working
        // (the loop that skips a taken temporary name is not confused).
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        write_atomic(&target, "app \"konsole\"\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "app \"konsole\"\n"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Creating the `hot-corners` block on the fly, adding and removing a
    /// corner, delay, root integer.
    #[test]
    fn app_attributes_round_trip() {
        let mut e = editor("terminal \"foot\"\napp \"gimp\" { omnipresent; }\n");
        let attrs = crate::AppAttributes {
            id: "foot".into(),
            keep_on_top: true,
            workspace: Some(1),
            icon: Some("utilities-terminal".into()),
            ..Default::default()
        };
        e.set_app(&attrs).unwrap();
        let c = e.config().unwrap();
        assert_eq!(c.app_attributes(["Foot"]), Some(&attrs));
        assert!(c.app_attributes(["gimp"]).unwrap().omnipresent);
        // Emptied: the block goes away, the other one stays.
        e.set_app(&crate::AppAttributes {
            id: "foot".into(),
            ..Default::default()
        })
        .unwrap();
        let c = e.config().unwrap();
        assert!(c.app_attributes(["foot"]).is_none());
        assert_eq!(c.apps.len(), 1);
    }

    /// Backdrops: per-workspace and global entries, replacement of a
    /// scope, withdrawal without touching the other scopes, and the
    /// workspace number written from 1 in the file.
    #[test]
    fn backdrops_round_trip() {
        let mut e = editor("terminal \"foot\"\n");
        e.set_backdrop(None, Some("/usr/share/wall.png")).unwrap();
        e.set_backdrop(Some(0), Some("/tmp/one.png")).unwrap();
        let c = e.config().unwrap();
        // The entry of the workspace wins over the global one.
        assert_eq!(c.backdrop_of(0), Some("/tmp/one.png"));
        assert_eq!(c.backdrop_of(2), Some("/usr/share/wall.png"));
        // A second setting of the same workspace replaces the first.
        e.set_backdrop(Some(0), Some("/tmp/deux.png")).unwrap();
        assert_eq!(e.config().unwrap().backdrop_of(0), Some("/tmp/deux.png"));
        // Withdrawal of the global scope: the workspace entry stays.
        e.set_backdrop(None, None).unwrap();
        let c = e.config().unwrap();
        assert_eq!(c.backdrop_of(2), None);
        assert_eq!(c.backdrop_of(0), Some("/tmp/deux.png"));
        let text = e.text();
        assert!(text.contains("backdrop 1 \"/tmp/deux.png\""), "{text}");
        // Then that of the workspace: no backdrop node left in the file.
        e.set_backdrop(Some(0), None).unwrap();
        assert!(!e.text().contains("backdrop"));
    }

    #[test]
    fn hot_corners_and_ints() {
        let mut e = editor("terminal \"foot\"\n");
        e.set_hot_corner("top-left", Some("workspace-next"))
            .unwrap();
        e.set_hot_corner("bottom-right", Some("spawn \"foot\""))
            .unwrap();
        e.set_hot_corner_delay(400).unwrap();
        e.set_int("raise-delay", 250).unwrap();
        let c = e.config().unwrap();
        assert_eq!(c.hot_corners.delay, 400);
        assert_eq!(c.hot_corners.actions[0], Some(crate::Action::WorkspaceNext));
        assert!(c.hot_corners.actions[3].is_some());
        assert_eq!(c.raise_delay, 250);
        e.set_hot_corner("top-left", None).unwrap();
        assert!(e.config().unwrap().hot_corners.actions[0].is_none());
        // Removing from a missing block: nothing to do.
        let mut e = editor("");
        e.set_hot_corner("top-left", None).unwrap();
        assert!(!e.text().contains("hot-corners"));
    }

    /// `set_bind` replaces the shortcut with the same combination, adds
    /// the others on their own line before the closing brace, and creates
    /// the `binds` block if it is missing.
    #[test]
    fn binds_are_merged() {
        let mut e = editor("// my shortcuts\nbinds {\n    \"Super+Q\" { close; }\n    \"Alt+1\" { workspace 3; }\n}\n");
        e.set_bind("Alt+1", "workspace 1").unwrap();
        e.set_bind("Alt+Ctrl+Right", "workspace-next").unwrap();
        let c = e.config().unwrap();
        assert_eq!(c.binds.len(), 3);
        assert!(e.text().contains("// my shortcuts"));
        assert!(
            e.text()
                .contains("    Alt+Ctrl+Right { workspace-next; }\n}"),
            "{}",
            e.text()
        );
        assert!(c
            .binds
            .iter()
            .any(|b| b.action == crate::Action::Workspace(0)));
        let mut e = editor("terminal \"foot\"\n");
        e.set_bind("Super+M", "miniaturize").unwrap();
        assert_eq!(e.config().unwrap().binds.len(), 1);
        e.put_node(None, "menu \"WM\" {\n    workspaces\n}")
            .unwrap();
        assert_eq!(e.config().unwrap().menu.title, "WM");
    }

    /// Regression: a replaced node keeps its line ending, otherwise it
    /// would be glued to the next node and the file would become invalid.
    #[test]
    fn adjacent_nodes_stay_separate() {
        let mut e = editor("xwayland #false\nedge-snapping #true\nterminal \"foot\"\n");
        e.set_bool("xwayland", true).unwrap();
        e.set_bool("edge-snapping", false).unwrap();
        let c = e.config().unwrap();
        assert!(c.xwayland);
        assert!(!c.edge_snapping);
        assert_eq!(c.terminal, ["foot"]);
        // Duplicate nodes: parsing keeps the last one, and so does editing.
        let mut e = editor("terminal \"a\"\nterminal \"b\"\n");
        e.set_strings("terminal", &["c".into()]).unwrap();
        assert_eq!(e.config().unwrap().terminal, ["c"]);
    }

    /// Nodes appended to the default file go after its closing block of
    /// comments, one per line with an empty line before each, and leave
    /// that block intact (they used to land in front of it, glued to its
    /// first line).
    #[test]
    fn appended_nodes_go_after_trailing_comments() {
        let default = include_str!("default.kdl");
        let mut e = editor(default);
        e.set_strings("theme", &["brushed-metal".into()]).unwrap();
        e.set_keyboard(&Keyboard {
            layout: "fr".into(),
            ..Keyboard::default()
        })
        .unwrap();
        e.set_output(&OutputConfig {
            name: "HDMI-A-1".into(),
            scale: Some(2.0),
            mode: None,
            transform: None,
            position: None,
        })
        .unwrap();
        let text = e.text();
        // The original file, comments included, is untouched; the new
        // nodes follow it.
        let (head, tail) = text.split_at(default.trim_end().len());
        assert_eq!(head, default.trim_end(), "{text}");
        assert!(
            tail.starts_with("\n\ntheme brushed-metal\n\nkeyboard {\n"),
            "{tail}"
        );
        assert!(
            tail.ends_with("}\n\noutput HDMI-A-1 {\n    scale 2.0\n}\n"),
            "{tail}"
        );
        let c = e.config().unwrap();
        assert_eq!(c.theme, "brushed-metal");
        assert_eq!(c.keyboard.layout, "fr");
        assert_eq!(c.output("HDMI-A-1").unwrap().scale, Some(2.0));
        // Replacing an appended node keeps the layout.
        e.set_strings("theme", &["next".into()]).unwrap();
        assert!(
            e.text().contains("\n\ntheme next\n\nkeyboard {\n"),
            "{}",
            e.text()
        );
    }

    /// Every `set_…` method knows how to add its node when it is missing;
    /// an output without settings gets its block removed.
    #[test]
    fn adds_missing_nodes() {
        let mut e = editor("terminal \"foot\"\n");
        e.set_keyboard(&Keyboard {
            layout: "fr".into(),
            variant: "oss".into(),
            options: Some("compose:ralt".into()),
            repeat_delay: 300,
            repeat_rate: 40,
        })
        .unwrap();
        let mut locale = Locale::default();
        locale.set("lang", Some("fr_FR.UTF-8".into()));
        locale.set("paper", Some("fr_FR.UTF-8".into()));
        e.set_locale(&locale).unwrap();
        e.set_language(Language::En).unwrap();
        e.set_workspaces(&["One".into(), "Two".into()]).unwrap();
        e.set_bool("xwayland", false).unwrap();
        e.set_placement(Placement::Center).unwrap();
        e.set_dock(
            &[Launcher {
                app_id: None,
                command: vec!["firefox".into(), "--new-window".into()],
                icon: Some("firefox".into()),
                drawer: None,
            }],
            &[vec!["waystep-clock".into()]],
        )
        .unwrap();
        let c = e.config().unwrap();
        assert_eq!(c.keyboard.layout, "fr");
        assert_eq!(c.keyboard.repeat_rate, 40);
        assert_eq!(
            c.locale.variables(),
            [("LANG", "fr_FR.UTF-8"), ("LC_PAPER", "fr_FR.UTF-8")]
        );
        assert_eq!(c.language, Language::En);
        assert_eq!(c.workspaces, ["One", "Two"]);
        assert!(!c.xwayland);
        assert_eq!(c.placement, Placement::Center);
        assert_eq!(c.dock[0].command, ["firefox", "--new-window"]);
        assert_eq!(c.dockapps, [vec!["waystep-clock".to_owned()]]);
        // Remove the settings of an output.
        e.set_output(&OutputConfig {
            name: "X".into(),
            scale: Some(2.0),
            mode: None,
            transform: None,
            position: None,
        })
        .unwrap();
        assert!(e.config().unwrap().output("X").is_some());
        e.set_output(&OutputConfig {
            name: "X".into(),
            scale: None,
            mode: None,
            transform: None,
            position: None,
        })
        .unwrap();
        assert!(e.config().unwrap().output("X").is_none());
    }

    /// Quotes and backslashes in an argument: `quote` escapes them and
    /// parsing back gives the original string.
    #[test]
    fn quoting_survives_special_characters() {
        let mut e = editor("");
        e.set_strings(
            "terminal",
            &["sh".into(), "-c".into(), "echo \"a\\b\"".into()],
        )
        .unwrap();
        assert_eq!(e.config().unwrap().terminal[2], "echo \"a\\b\"");
    }

    /// First use: file and directory missing. The editor starts from the
    /// embedded configuration, creates the directory and writes a file
    /// that `Config::load_from` parses back.
    #[test]
    fn save_writes_valid_file() {
        let dir = std::env::temp_dir().join(format!("waystep-edit-{}", std::process::id()));
        let path = dir.join("sub/waystep.kdl");
        let mut e = ConfigEditor::open(&path).unwrap();
        // Missing file: start from the default configuration.
        assert_eq!(e.config().unwrap().workspaces.len(), 4);
        e.set_workspaces(&["A".into()]).unwrap();
        e.save().unwrap();
        assert_eq!(Config::load_from(&path).unwrap().workspaces, ["A"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
