// SPDX-License-Identifier: GPL-3.0-or-later
//! "Settings…" panel of a dock icon, the equivalent of Window Maker's
//! "Settings…" panel for a docked application.
//!
//! Opened by `waystep-prefs --launcher N` (N = position of the launcher in
//! the dock, from 0, drawers included), which the compositor runs from the
//! menu of a dock tile; the "Dock" page of the preferences opens it too.
//! It edits:
//!
//! - the command (program and arguments, quoted like in a shell);
//! - the icon: a freedesktop icon name or an image file, with a preview
//!   and a file chooser;
//! - the window identifier (`app_id` / X11 class) used for the "running"
//!   indicator, when it differs from the program name;
//! - "launched at startup", stored as an `autostart` node of
//!   `waystep.kdl`;
//! - for a drawer: its name and icon only.
//!
//! The dock lives in `state.kdl` (see `waystep_config::State`); saving
//! writes the changed launcher there, then asks the session to reload,
//! which redraws the tile at once.
//!
//! GTK notions met here (see also `gui.rs`): widgets built with
//! `builder()`, signals connected with closures (`connect_clicked`…), and
//! `Rc` + `clone()` so that several closures share the same widgets.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use waystep_config::{ConfigEditor, Launcher, State};

use crate::gui::split_command;
use waystep_i18n::tr;
use waystep_prefs::session;

/// Command written back as one line, quoting the arguments that contain
/// spaces (the reverse of [`split_command`]).
pub fn join_command(command: &[String]) -> String {
    command
        .iter()
        .map(|a| {
            if a.is_empty() || a.contains(char::is_whitespace) || a.contains(['"', '\'']) {
                format!("\"{}\"", a.replace('"', "'"))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Launcher `index` of the dock in use, and the paths it comes from.
fn load(index: usize) -> Option<(Launcher, std::path::PathBuf, std::path::PathBuf)> {
    let config_path = session::config_path().unwrap_or_else(|| "waystep.kdl".into());
    let config = ConfigEditor::open(&config_path)
        .ok()
        .and_then(|e| e.config().ok())
        .unwrap_or_default();
    let state_path = State::path_for(&config_path);
    let state = State::load(&state_path).unwrap_or_default();
    let launcher = state.launchers(&config).get(index)?.clone();
    Some((launcher, config_path, state_path))
}

/// Writes the launcher back at `index` and, for an application, its
/// "launched at startup" setting. Returns an error message if something
/// could not be saved.
fn save(
    index: usize,
    launcher: Launcher,
    old_command: &[String],
    autostart: bool,
    config_path: &std::path::Path,
    state_path: &std::path::Path,
) -> Result<(), String> {
    // Step 1: the dock, in state.kdl (filled from the configuration the
    // first time, like the compositor does).
    let mut editor = ConfigEditor::open(config_path).map_err(|e| e.to_string())?;
    let config = editor.config().map_err(|e| e.to_string())?;
    let mut state = State::load(state_path).map_err(|e| e.to_string())?;
    let mut launchers = state.launchers(&config).to_vec();
    let Some(slot) = launchers.get_mut(index) else {
        return Err("launcher not found (the dock changed)".into());
    };
    let command = launcher.command.clone();
    *slot = launcher;
    state.dock = Some(launchers);
    if state.dockapps.is_none() {
        state.dockapps = Some(config.dockapps.clone());
    }
    state.save(state_path).map_err(|e| e.to_string())?;
    // Step 2: autostart, keyed by the program (first word): the old entry
    // goes, the new one is written if requested.
    if let Some(old) = old_command.first() {
        editor.remove("autostart", Some(old));
    }
    if autostart {
        if let Some(prog) = command.first() {
            let args: Vec<String> = command
                .iter()
                .map(|a| waystep_config::edit::quote(a))
                .collect();
            editor
                .put_node(Some(prog), &format!("autostart {}", args.join(" ")))
                .map_err(|e| e.to_string())?;
        }
    }
    editor.save().map_err(|e| e.to_string())?;
    // Step 3: the session redraws the dock (not fatal if it is not running).
    let _ = session::reload();
    Ok(())
}

/// Opens the panel for launcher `index`; returns GTK's exit code.
///
/// `NON_UNIQUE`: the panel runs as its own process even when the
/// preferences window is open (same application identifier otherwise).
pub fn run(index: usize) -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("org.waystep.Prefs.Launcher")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| build(app, index));
    app.run_with_args::<&str>(&[])
}

/// Builds the panel window.
fn build(app: &adw::Application, index: usize) {
    let Some((launcher, config_path, state_path)) = load(index) else {
        eprintln!("waystep-prefs: no launcher number {index} in the dock");
        return;
    };
    let is_drawer = launcher.drawer.is_some();
    let config = ConfigEditor::open(&config_path)
        .ok()
        .and_then(|e| e.config().ok())
        .unwrap_or_default();
    let autostart_on = config
        .autostart
        .iter()
        .any(|a| a.first() == launcher.command.first() && !launcher.command.is_empty());

    // Step 1: the fields.
    let group = adw::PreferencesGroup::new();
    let command = adw::EntryRow::builder().title(tr("Command")).build();
    command.set_text(&join_command(&launcher.command));
    let name = adw::EntryRow::builder().title(tr("Drawer name")).build();
    if let Some(d) = &launcher.drawer {
        name.set_text(&d.name);
    }
    let icon = adw::EntryRow::builder()
        .title(tr("Icon (theme name or image file)"))
        .build();
    icon.set_text(launcher.icon.as_deref().unwrap_or_default());
    let preview = gtk::Image::builder().pixel_size(48).build();
    icon.add_prefix(&preview);
    let choose = gtk::Button::from_icon_name("document-open-symbolic");
    choose.set_valign(gtk::Align::Center);
    choose.set_tooltip_text(Some(tr("Choose an image file…")));
    choose.add_css_class("flat");
    icon.add_suffix(&choose);
    let app_id = adw::EntryRow::builder()
        .title(tr("Window identifier (app_id or X11 class)"))
        .build();
    app_id.set_text(launcher.app_id.as_deref().unwrap_or_default());
    let autostart = adw::SwitchRow::builder()
        .title(tr("Launch when Waystep starts"))
        .active(autostart_on)
        .build();
    if is_drawer {
        group.add(&name);
        group.add(&icon);
    } else {
        group.add(&command);
        group.add(&icon);
        group.add(&app_id);
        group.add(&autostart);
    }

    // Step 2: the icon preview follows what is typed: a file path is shown
    // as a file, anything else as a theme icon name; empty → the program
    // name, as the dock does.
    let update_preview = {
        let preview = preview.clone();
        let command = command.clone();
        move |text: &str| {
            let name = if text.is_empty() {
                split_command(&command.text())
                    .first()
                    .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned())
                    .unwrap_or_default()
            } else {
                text.to_owned()
            };
            if name.contains('/') {
                preview.set_from_file(Some(&name));
            } else {
                preview.set_icon_name(Some(&name));
            }
        }
    };
    update_preview(&icon.text());
    let up = update_preview.clone();
    icon.connect_changed(move |row| up(&row.text()));

    // Step 3: the window, with Cancel / Save in the header bar.
    let header = adw::HeaderBar::new();
    let cancel = gtk::Button::with_label(tr("Cancel"));
    let save_button = gtk::Button::with_label(tr("Save"));
    save_button.add_css_class("suggested-action");
    header.pack_start(&cancel);
    header.pack_end(&save_button);
    let toasts = adw::ToastOverlay::new();
    let page = adw::PreferencesPage::new();
    page.add(&group);
    toasts.set_child(Some(&page));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));
    let title = if is_drawer {
        tr("Drawer settings")
    } else {
        tr("Icon settings")
    };
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(title)
        .default_width(560)
        .default_height(360)
        .content(&view)
        .build();

    // Return in a text field saves, as the tr("Save") button does.
    window.set_default_widget(Some(&save_button));
    for row in [&command, &name, &icon, &app_id] {
        row.set_activates_default(true);
    }

    // Step 4: the signals. `Rc` shares the original launcher between the
    // closures; each closure gets its own clones of the widgets it uses.
    let original = Rc::new(launcher);
    let w = window.clone();
    cancel.connect_clicked(move |_| w.close());

    let w = window.clone();
    let icon_row = icon.clone();
    choose.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder()
            .title(tr("Icon"))
            .modal(true)
            .build();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(tr("Images")));
        filter.add_pixbuf_formats();
        filter.add_suffix("svg");
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        let icon_row = icon_row.clone();
        dialog.open(Some(&w), gtk::gio::Cancellable::NONE, move |result| {
            if let Some(path) = result.ok().and_then(|f| f.path()) {
                icon_row.set_text(&path.to_string_lossy());
            }
        });
    });

    let w = window.clone();
    save_button.connect_clicked(move |_| {
        let mut l = (*original).clone();
        let text = |s: glib::GString| {
            let s = s.trim().to_owned();
            (!s.is_empty()).then_some(s)
        };
        l.icon = text(icon.text());
        if let Some(d) = l.drawer.as_mut() {
            if let Some(n) = text(name.text()) {
                d.name = n;
            }
        } else {
            let cmd = split_command(&command.text());
            if cmd.is_empty() {
                toasts.add_toast(adw::Toast::new(tr("The command is empty.")));
                return;
            }
            l.command = cmd;
            l.app_id = text(app_id.text());
        }
        match save(
            index,
            l,
            &original.command,
            autostart.is_active() && original.drawer.is_none(),
            &config_path,
            &state_path,
        ) {
            Ok(()) => w.close(),
            Err(e) => toasts.add_toast(adw::Toast::new(
                &tr("Not saved: {e}").replace("{e}", &e.to_string()),
            )),
        }
    });
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writing a command back then splitting it gives the same words.
    #[test]
    fn command_round_trip() {
        let cmd: Vec<String> = ["foot", "-e", "htop -d 5", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let line = join_command(&cmd);
        assert_eq!(line, r#"foot -e "htop -d 5" """#);
        assert_eq!(split_command(&line), cmd);
    }
}
