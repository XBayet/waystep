// SPDX-License-Identifier: GPL-3.0-or-later
//! Adding, removing and renaming workspaces on the fly, from the Clip's
//! menu (or the root menu's "Workspaces" submenu), as Window Maker's Clip
//! menu does ("New", "Destroy last", "Rename").
//!
//! Every change goes through the list of names: the running
//! configuration and `waystep.kdl` are updated, then
//! `apply_workspace_names` (`ipc.rs`, also used when the configuration is
//! reloaded) adds or removes workspaces. A removed workspace never loses
//! windows: they move to the last remaining workspace.
//!
//! Renaming needs some text: a small **prompt** takes the keyboard (as an
//! open menu does), shows the name being typed in a balloon over the Clip,
//! and ends with Return (kept) or Escape (cancelled). The prompt lives in
//! `Waystep::prompt`; `input.rs` hands it the keys and the characters they
//! produce.

use smithay::input::keyboard::keysyms as k;

use crate::Waystep;

/// Most workspaces accepted by the configuration.
pub const MAX_WORKSPACES: usize = 32;

/// Text prompt in progress.
pub struct Prompt {
    /// Workspace being renamed.
    pub workspace: usize,
    /// Text typed so far.
    pub text: String,
}

/// What a key does to the prompt's text: `Some(true)` = done (keep),
/// `Some(false)` = cancelled, `None` = still typing.
pub fn edit_text(text: &mut String, keysym: u32, ch: Option<char>) -> Option<bool> {
    match keysym {
        k::KEY_Return | k::KEY_KP_Enter => Some(true),
        k::KEY_Escape => Some(false),
        k::KEY_BackSpace => {
            text.pop();
            None
        }
        _ => {
            // Printable characters only (no control characters), and a
            // reasonable length for a name shown in the Clip.
            if let Some(c) = ch.filter(|c| !c.is_control()) {
                if text.chars().count() < 40 {
                    text.push(c);
                }
            }
            None
        }
    }
}

impl Waystep {
    /// Current names, in order.
    fn workspace_names(&self) -> Vec<String> {
        self.workspaces.iter().map(|w| w.name.clone()).collect()
    }

    /// Applies a new list of names: running state, then configuration file.
    fn set_workspace_names(&mut self, names: Vec<String>) {
        self.apply_workspace_names(&names);
        self.config.workspaces = names.clone();
        if let Some(path) = self.config_path() {
            let saved = waystep_config::ConfigEditor::open(&path).and_then(|mut e| {
                e.set_workspaces(&names)?;
                e.save()
            });
            if let Err(err) = saved {
                tracing::warn!(%err, "workspaces not saved in the configuration");
            }
        }
        self.persist_state();
        self.refresh_pointer_focus();
        crate::udev::wake(self);
    }

    /// "New workspace": a workspace is added at the end and shown.
    pub fn add_workspace(&mut self) {
        let mut names = self.workspace_names();
        if names.len() >= MAX_WORKSPACES {
            return;
        }
        names.push(waystep_i18n::default_workspace_name(names.len() + 1));
        let last = names.len() - 1;
        self.set_workspace_names(names);
        self.switch_workspace(last);
    }

    /// "Remove last workspace": its windows go to the one before it.
    pub fn remove_last_workspace(&mut self) {
        let mut names = self.workspace_names();
        if names.len() <= 1 {
            return;
        }
        names.pop();
        self.set_workspace_names(names);
    }

    /// "Renommer le bureau": opens the prompt with the current name.
    pub fn start_rename_workspace(&mut self, index: usize) {
        let Some(ws) = self.workspaces.get(index) else {
            return;
        };
        self.prompt = Some(Prompt {
            workspace: index,
            text: crate::i18n::workspace_name(&ws.name),
        });
        self.show_prompt();
    }

    /// A key while the prompt is open.
    pub fn prompt_key(&mut self, keysym: u32, ch: Option<char>) {
        let Some(p) = self.prompt.as_mut() else {
            return;
        };
        match edit_text(&mut p.text, keysym, ch) {
            None => self.show_prompt(),
            Some(keep) => {
                let p = self.prompt.take().expect("prompt open");
                self.hide_balloon();
                let name = p.text.trim().to_owned();
                if keep && !name.is_empty() {
                    let mut names = self.workspace_names();
                    if let Some(n) = names.get_mut(p.workspace) {
                        *n = name;
                    }
                    self.set_workspace_names(names);
                }
                crate::udev::wake(self);
            }
        }
    }

    /// Shows the prompt in a balloon over the Clip (tile 1 of the dock),
    /// with a bar as the text cursor.
    fn show_prompt(&mut self) {
        let Some(p) = self.prompt.as_ref() else {
            return;
        };
        let text = format!("{}: {}▏", crate::i18n::tr("Workspace name"), p.text);
        let Some(rect) = self.dock_tile_rect(1).or_else(|| {
            let g = self.primary_output_geometry()?;
            Some(smithay::utils::Rectangle::new(
                (g.loc.x + g.size.w / 2, g.loc.y + g.size.h / 2).into(),
                (1, 1).into(),
            ))
        }) else {
            return;
        };
        let at = (
            rect.loc.x as f64 + rect.size.w as f64 / 2.0,
            rect.loc.y as f64,
        )
            .into();
        self.show_balloon(text, rect, at);
        crate::udev::wake(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_a_name() {
        let mut t = String::from("Workspace 1");
        assert_eq!(edit_text(&mut t, k::KEY_BackSpace, None), None);
        assert_eq!(edit_text(&mut t, k::KEY_A, Some('A')), None);
        assert_eq!(t, "Workspace A");
        // A control character (Tab) is ignored.
        assert_eq!(edit_text(&mut t, k::KEY_Tab, Some('\t')), None);
        assert_eq!(t, "Workspace A");
        assert_eq!(edit_text(&mut t, k::KEY_Return, None), Some(true));
        assert_eq!(edit_text(&mut t, k::KEY_Escape, None), Some(false));
    }

    /// Names are capped at 40 characters.
    #[test]
    fn names_are_capped() {
        let mut t = "x".repeat(40);
        edit_text(&mut t, k::KEY_y, Some('y'));
        assert_eq!(t.len(), 40);
    }
}
