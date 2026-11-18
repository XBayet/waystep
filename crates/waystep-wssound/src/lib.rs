//! Sounds for Waystep's events, configured the Window Maker way — the
//! equivalent of the historical `wmsound`, named `wssound` ("Waystep
//! sound").
//!
//! Role in the whole: the compositor broadcasts its events (application
//! started, workspace changed…) as `event <name>` lines on its command
//! socket (see `ipc.rs` in the compositor: a client that sends `events`
//! subscribes). The `waystep-wssound` daemon subscribes and plays a WAV
//! for each event. This library holds everything that can be tested
//! without a session: reading Window Maker's `WMSound` file, matching an
//! event name to a WAV file, finding a player program.
//!
//! The `WMSound` file (in `~/GNUstep/Defaults`) is a GNUstep property
//! list: one key per event (`AppStart`, `Iconify`, `WorkspaceChange`…)
//! whose value is a WAV file name, plus a `SoundPath` key holding the
//! directories where those names are searched — exactly like Window
//! Maker's own file, so a former user keeps their sounds.
//!
//! Structure: [`SoundSet`] is the parsed file (event → file, plus the
//! search path); [`event_key`] translates the compositor's event names
//! into `WMSound` keys; [`find_player`] looks for an external player
//! (Waystep itself has no audio backend, by design: playing a sound is
//! delegated to `paplay`, `pw-play` or `aplay`).
//!
//! Rust notions met here:
//! - `Option` combinators (`?`, `and_then`, `find`) to chain lookups that
//!   can each fail;
//! - a `static` is not needed here, but `const` arrays (`PLAYERS`) are
//!   compile-time constants iterated with `iter()`;
//! - environment variables (`std::env`) and their absence handled as
//!   `Option`s.

use std::path::{Path, PathBuf};

use waystep_config::plist::{self, Plist};

/// Name of the file read in the GNUstep directory.
const FILE_NAME: &str = "WMSound";

/// External players tried in order, by program name looked up in `PATH`.
/// `paplay` (PulseAudio) and `pw-play` (PipeWire) understand WAV out of
/// the box; `aplay` (ALSA) plays PCM WAV files too.
const PLAYERS: [&str; 3] = ["paplay", "pw-play", "aplay"];

/// The parsed `WMSound` file: which WAV for which event, and where to
/// look them up.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundSet {
    /// (`WMSound` key, file name or path) pairs, in file order. The last
    /// one wins when a key is repeated, like in the plist parser.
    sounds: Vec<(String, String)>,
    /// Directories of the `SoundPath` key, with `~` expanded.
    path: Vec<PathBuf>,
}

impl SoundSet {
    /// Interprets a parsed property list. Anything unexpected (a key whose
    /// value is not a string, an empty file name) is ignored: a partly
    /// valid `WMSound` still plays its valid sounds.
    pub fn from_plist(p: &Plist) -> SoundSet {
        let mut set = SoundSet::default();
        let Plist::Dict(pairs) = p else {
            return set;
        };
        for (key, value) in pairs {
            if key == "SoundPath" {
                if let Some(items) = value.as_array() {
                    set.path = items
                        .iter()
                        .filter_map(|i| i.as_str())
                        .map(expand_tilde)
                        .collect();
                }
            } else if let Some(file) = value.as_str() {
                if !file.is_empty() {
                    set.sounds.push((key.clone(), file.to_owned()));
                }
            }
        }
        set
    }

    /// Reads `dir/WMSound`; `None` if the file is absent or unreadable —
    /// the daemon then has nothing to do and says so.
    pub fn load(dir: &Path) -> Option<SoundSet> {
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).ok()?;
        let p = plist::parse(&text).ok()?;
        Some(SoundSet::from_plist(&p))
    }

    /// WAV file of an event (compositor name, e.g. `app-start`), resolved
    /// through `SoundPath`. `None` when the event is unknown, has no sound
    /// configured, or the file cannot be found.
    ///
    /// An absolute path in `WMSound` is used as is; a bare file name is
    /// searched in the `SoundPath` directories, in order, and the first
    /// existing file wins.
    pub fn file_for(&self, event: &str) -> Option<PathBuf> {
        let key = event_key(event)?;
        let file = self
            .sounds
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, f)| f)?;
        let file = Path::new(file);
        if file.is_absolute() {
            return Some(file.to_owned());
        }
        self.path
            .iter()
            .map(|dir| dir.join(file))
            .find(|candidate| candidate.is_file())
    }

    /// No sound configured at all?
    pub fn is_empty(&self) -> bool {
        self.sounds.is_empty()
    }

    /// Number of configured sounds (for the daemon's startup message).
    pub fn sounds_len(&self) -> usize {
        self.sounds.len()
    }
}

/// Compositor event name → `WMSound` key.
///
/// The compositor emits short lowercase names (`app-start`); Window
/// Maker's file uses CamelCase keys (`AppStart`). `None` for an event
/// nobody configured a sound for in Window Maker (the daemon stays
/// silent rather than guessing).
pub fn event_key(event: &str) -> Option<&'static str> {
    Some(match event {
        "app-start" => "AppStart",
        "app-exit" => "AppExit",
        "iconify" => "Iconify",
        "deiconify" => "DeIconify",
        "maximize" => "Maximize",
        "unmaximize" => "UnMaximize",
        "window-shade" => "WindowShade",
        "window-unshade" => "WindowUnshade",
        "workspace-change" => "WorkspaceChange",
        "shutdown" => "Shutdown",
        _ => return None,
    })
}

/// Expands a leading `~` into the home directory (`~/GNUstep/...`), like
/// a shell would. Without `HOME`, the path is kept as is: the file will
/// simply not be found.
pub fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(path));
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

/// First external player found in `PATH`, in preference order. `None`
/// means no player is installed: the daemon reports it and gives up —
/// Waystep does not bundle an audio backend, it delegates.
pub fn find_player() -> Option<&'static str> {
    let path = std::env::var_os("PATH")?;
    PLAYERS
        .iter()
        .copied()
        .find(|player| std::env::split_paths(&path).any(|dir| dir.join(player).is_file()))
}

// Tests, all offline: a `WMSound` written in a temporary directory, the
// event → key mapping, `~` expansion, and the resolution through
// `SoundPath`.
#[cfg(test)]
mod tests {
    use super::*;

    /// Temporary directory, unique per run (process id).
    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("waystep-wssound-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An event name maps to its `WMSound` key, and an unknown event to
    /// nothing (the daemon stays silent).
    #[test]
    fn events_map_to_wm_keys() {
        assert_eq!(event_key("app-start"), Some("AppStart"));
        assert_eq!(event_key("workspace-change"), Some("WorkspaceChange"));
        assert_eq!(event_key("window-unshade"), Some("WindowUnshade"));
        assert_eq!(event_key("shutdown"), Some("Shutdown"));
        assert_eq!(event_key("whatever"), None);
    }

    /// A `WMSound` file is read, its sounds resolved through `SoundPath`;
    /// an event without a key, or a key without an existing file, gives
    /// nothing.
    #[test]
    fn sounds_are_loaded_and_resolved() {
        let dir = temp_dir("resolve");
        let sounds_dir = dir.join("Sounds");
        std::fs::create_dir_all(&sounds_dir).unwrap();
        std::fs::write(sounds_dir.join("start.wav"), b"RIFF....").unwrap();
        std::fs::write(
            dir.join("WMSound"),
            format!(
                "{{\n  AppStart = start.wav;\n  Iconify = absent.wav;\n  SoundPath = (\"{}\");\n}}",
                sounds_dir.display()
            ),
        )
        .unwrap();
        let set = SoundSet::load(&dir).unwrap();
        assert!(!set.is_empty());
        assert_eq!(
            set.file_for("app-start"),
            Some(sounds_dir.join("start.wav"))
        );
        // Key present but file not found in SoundPath.
        assert_eq!(set.file_for("iconify"), None);
        // No key for this event.
        assert_eq!(set.file_for("shutdown"), None);
        // Unknown event.
        assert_eq!(set.file_for("whatever"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An absolute path in `WMSound` is used as is, without `SoundPath`.
    #[test]
    fn absolute_paths_skip_sound_path() {
        let dir = temp_dir("absolute");
        let wav = dir.join("direct.wav");
        std::fs::write(&wav, b"RIFF....").unwrap();
        let set = SoundSet::from_plist(
            &plist::parse(&format!("{{ AppStart = \"{}\"; }}", wav.display())).unwrap(),
        );
        assert_eq!(set.file_for("app-start"), Some(wav));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `~` expands to `HOME` (and stays as is without it, or without `~`).
    #[test]
    fn tilde_expands_to_home() {
        let home = temp_dir("home");
        // `set_var` is safe here: no other test reads `HOME` concurrently
        // in this binary (tests run in threads, but this key is only used
        // by this test).
        let saved = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);
        assert_eq!(expand_tilde("~/s.wav"), home.join("s.wav"));
        assert_eq!(expand_tilde("~"), home);
        match saved {
            Some(h) => std::env::set_var("HOME", h),
            None => std::env::remove_var("HOME"),
        }
        assert_eq!(expand_tilde("/tmp/s.wav"), PathBuf::from("/tmp/s.wav"));
        let _ = std::fs::remove_dir_all(&home);
    }
}
