// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences window (GTK 4 / libadwaita). Every change is saved to
//! waystep.kdl and then applied immediately by the session; output
//! settings are applied on request, with an automatic revert when they are
//! not confirmed.
//!
//! Place in the whole: this module is called by `main.rs` when the tool is
//! started without arguments. It builds a window with a sidebar where each
//! page matches a group of settings (outputs, keyboard, language,
//! printers, windows, dock, general). The data comes from the crate's
//! library (`outputs`, `xkb`, `locales`, `printers`, `session`) and the KDL
//! file is written through `ConfigEditor` (crate `waystep-config`), just
//! like the command line (`cli.rs`). The dock content is saved separately,
//! in `state.kdl`.
//!
//! # The GTK signal model
//!
//! GTK is an *event-driven* library: once the window is built, the program
//! no longer runs code in a linear way. It hands control to the GLib main
//! loop (started by `app.run…`), which waits for user actions and calls
//! the functions we registered with it. Each widget emits *signals*:
//! `clicked` for a button, `apply` for a validated entry field,
//! `notify::selected` when the selection of a drop-down list changes,
//! `notify::active` for a switch, `notify::value` for a numeric field. The
//! `connect_clicked`, `connect_selected_notify`, etc. methods attach a
//! closure to a signal; GTK calls it on every emission, passing it the
//! widget concerned.
//!
//! Consequences visible in this file:
//! - closures run *later*, after the function that created them has
//!   returned. So they cannot borrow that function's local variables: they
//!   must own what they use, hence the `move` keyword (the closure takes
//!   ownership of the captured variables) and the `'static` bound imposed
//!   by GTK;
//! - a `notify::…` signal is also emitted when the *program* changes the
//!   value. Pages therefore set the initial value of each widget *before*
//!   connecting the signal; otherwise every page opening would rewrite the
//!   configuration;
//! - everything runs on a single thread, GTK's main thread.
//!
//! # Sharing state with `Rc`
//!
//! Several closures need the same state (the configuration editor, the
//! notification area). Since each one must *own* it, we cannot lend it to
//! them with `&`. The solution is `Rc<T>` ("reference counted"): a pointer
//! to a single value that can be cloned at will. `Rc::clone` (or
//! `p.clone()` on an `Rc`) does not copy the value: it adds an owner and
//! increments a counter; the value is freed when the last `Rc` goes away.
//! Hence the pattern found everywhere:
//!
//! ```text
//! let pc = p.clone();                         // one more owner
//! bouton.connect_clicked(move |_| pc.toast("…")); // the closure owns it
//! ```
//!
//! An `Rc` only gives read access (`&T`). To modify a shared value, it is
//! wrapped in a `RefCell<T>`: `borrow()` gives read access, `borrow_mut()`
//! write access, and the "one writer or several readers" rule is checked
//! at run time (panic on violation) instead of at compile time. `Cell<T>`
//! is the variant for small copyable values (`get`/`set`, no borrowing).
//! `Rc` and `RefCell` cannot be used across threads (unlike
//! `Arc`/`Mutex`), which suits single-threaded GTK.
//!
//! GTK widgets themselves are already reference-counted pointers (GObject
//! objects): `widget.clone()` adds a reference to the same widget, it does
//! not create a second one.
//!
//! Other Rust notions met here: traits and `use adw::prelude::*` (imports
//! the traits that give widgets their methods), `upcast` / `downcast`
//! (conversion between widget types in the GObject hierarchy), function
//! pointers (`fn(&Rc<Prefs>) -> gtk::Widget`), `impl FnOnce` as a
//! parameter, `let … else`, `match` patterns on pairs, unit tests.

use std::{cell::RefCell, rc::Rc};

// The libadwaita prelude imports GTK's and Adwaita's extension traits in
// one go: in Rust, a method defined by a trait can only be called when that
// trait is in scope.
use adw::prelude::*;
use gtk::{gio, glib};
use waystep_config::{
    Config, ConfigEditor, ConfigError, Keyboard, Language, Launcher, OutputConfig, OutputMode,
    OutputTransform, Placement,
};
use waystep_i18n::tr;
use waystep_prefs::{locales, outputs, printers, session, xkb};

/// GTK application identifier (reverse domain name form). Among other
/// things it ensures a single instance: starting the tool again re-activates
/// the existing window.
const APP_ID: &str = "org.waystep.Prefs";

/// State shared by every page and every signal handler, always handled
/// through an `Rc<Prefs>`.
///
/// `editor` is in a `RefCell` because it is modified (re-read, edited,
/// saved) from closures that only have shared access to it; so is
/// `window`, because the window only exists after the pages are built.
/// `toasts` (the area for short notifications) and `stack` (the stack of
/// pages) never change: a plain field is enough, since their GTK methods
/// take `&self`.
struct Prefs {
    editor: RefCell<ConfigEditor>,
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    window: RefCell<Option<adw::ApplicationWindow>>,
}

impl Prefs {
    /// Current configuration, typed view; the default configuration if the
    /// document does not parse. `borrow()` borrows the editor for reading
    /// for the duration of the call.
    fn config(&self) -> Config {
        self.editor
            .borrow()
            .config()
            .unwrap_or_else(|_| Config::default())
    }

    /// The session's `state.kdl`, next to the configuration.
    fn state_path(&self) -> std::path::PathBuf {
        waystep_config::State::path_for(self.editor.borrow().path())
    }

    /// Dock content in use: the one from `state.kdl`, which takes
    /// precedence, otherwise the one from the configuration.
    fn dock(&self) -> (Vec<Launcher>, Vec<Vec<String>>) {
        let config = self.config();
        let state = waystep_config::State::load(&self.state_path()).unwrap_or_default();
        (
            state.launchers(&config).to_vec(),
            state.dockapps(&config).to_vec(),
        )
    }

    /// Saves the dock to `state.kdl` and has it applied.
    fn commit_dock(&self, launchers: Vec<Launcher>, dockapps: Vec<Vec<String>>) {
        let path = self.state_path();
        let mut state = waystep_config::State::load(&path).unwrap_or_default();
        state.dock = Some(launchers);
        state.dockapps = Some(dockapps);
        if let Err(err) = state.save(&path) {
            self.toast(&tr("Dock not saved: {err}").replace("{err}", &err.to_string()));
            return;
        }
        if let Err(err) = session::reload() {
            self.toast(
                &tr("Saved; will be applied at the next start ({err})")
                    .replace("{err}", &err.to_string()),
            );
        }
    }

    /// Shows a short notification at the bottom of the window.
    fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }

    /// Applies a change to the file (re-read just before: an edit made by
    /// hand in the meantime is not overwritten), saves it and has the
    /// session re-read it. Returns `true` if it was saved.
    ///
    /// `change` is a closure provided by the caller (`|e| e.set_…(…)`).
    /// `impl FnOnce(…)` accepts any closure that can be called once with
    /// the editor in write mode. This is the funnel for almost every signal
    /// handler in this file.
    fn commit(&self, change: impl FnOnce(&mut ConfigEditor) -> Result<(), ConfigError>) -> bool {
        // Step 1: borrow the editor for writing and re-read the file.
        // `*editor = fresh` replaces the borrowed value.
        let mut editor = self.editor.borrow_mut();
        if let Ok(fresh) = ConfigEditor::open(editor.path()) {
            *editor = fresh;
        }
        // Step 2: change then save; `and_then` only calls `save` if the
        // change succeeded.
        let result = change(&mut editor).and_then(|()| editor.save());
        if let Err(err) = result {
            // Undo the rejected change.
            if let Ok(fresh) = ConfigEditor::open(editor.path()) {
                *editor = fresh;
            }
            // `drop` releases the borrow before going on: the `RefCell` must
            // be free if other code accesses it in what follows.
            drop(editor);
            self.toast(&tr("Setting refused: {err}").replace("{err}", &err.to_string()));
            return false;
        }
        drop(editor);
        // Step 3: reload by the session; its failure undoes nothing.
        if let Err(err) = session::reload() {
            self.toast(
                &tr("Saved; will be applied at the next start ({err})")
                    .replace("{err}", &err.to_string()),
            );
        }
        true
    }
}

/// Starts the application; returns GTK's exit code.
///
/// `connect_activate(build)` attaches the `build` function to the
/// `activate` signal, emitted when the application starts (or is started
/// again). `run…` starts the main loop and only returns on exit. An empty
/// argument list is passed so that GTK does not interpret the process's
/// own arguments (absent here anyway, see `main.rs`).
pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    app.run_with_args::<&str>(&[])
}

/// Function that builds a page. `fn(…) -> …` is a function pointer: an
/// ordinary named function (no captures), stored in a table so a page can
/// be rebuilt from its name.
type PageBuilder = fn(&Rc<Prefs>) -> gtk::Widget;

/// Window pages, in sidebar order: internal name, displayed title
/// (English, translated with `tr` when shown),
/// builder.
const PAGES: [(&str, &str, PageBuilder); 7] = [
    ("screens", "Displays", screens_page),
    ("keyboard", "Keyboard", keyboard_page),
    ("language", "Language & Region", language_page),
    ("printers", "Printers", printers_page),
    ("windows", "Windows & Workspaces", windows_page),
    ("dock", "Dock", dock_page),
    ("general", "General", general_page),
];

/// Builds the window (handler of the `activate` signal).
fn build(app: &adw::Application) {
    // Step 1: open the session's configuration. If it is unreadable, start
    // from a default configuration tied to a non-existent path, so the
    // window still opens.
    let path = session::config_path().unwrap_or_else(|| "waystep.kdl".into());
    let editor = match ConfigEditor::open(&path) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("unreadable configuration ({}): {err}", path.display());
            match ConfigEditor::open(std::path::Path::new("/nonexistent/waystep.kdl")) {
                Ok(e) => e,
                Err(_) => return,
            }
        }
    };
    // Step 2: the page stack and the shared state. The `Stack` is cloned
    // (new reference to the same widget) to be kept in `Prefs`.
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .hexpand(true)
        .build();
    let prefs = Rc::new(Prefs {
        editor: RefCell::new(editor),
        toasts: adw::ToastOverlay::new(),
        stack: stack.clone(),
        window: RefCell::new(None),
    });
    // Each page lives in a stable box: rebuilding it replaces the content
    // of the box, never the Stack's child (GTK 4.14 crashes when removing a
    // page tracked by the sidebar).
    for (name, title, builder) in PAGES {
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        holder.set_vexpand(true);
        holder.append(&builder(&prefs));
        stack.add_titled(&holder, Some(name), tr(title));
    }
    // Step 3: assembly: sidebar, separator and pages, inside the
    // notification area, under a header bar.
    let sidebar = gtk::StackSidebar::builder()
        .stack(&stack)
        .width_request(200)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&sidebar);
    body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    body.append(&stack);
    prefs.toasts.set_child(Some(&body));

    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&prefs.toasts));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(tr("Waystep Preferences"))
        .default_width(900)
        .default_height(640)
        .content(&view)
        .build();
    // Step 4: the window is remembered (dialogs attach to it), then shown.
    // `*prefs.window.borrow_mut() = …` writes through the `RefCell`.
    *prefs.window.borrow_mut() = Some(window.clone());
    window.present();
}

/// Rebuilds a page (after an addition or removal in a list).
///
/// The page's box is found by its name in the `Stack`, then emptied and
/// given a fresh page, re-read from the configuration.
/// `downcast::<gtk::Box>()` converts the generic `gtk::Widget` returned by
/// `child_by_name` into its real type; it fails if it is not one.
/// `while let` loops as long as the pattern matches (here: as long as the
/// box still has a first child).
fn rebuild(p: &Rc<Prefs>, name: &str) {
    let Some((_, _, builder)) = PAGES.iter().find(|(n, _, _)| *n == name) else {
        return;
    };
    let Some(holder) = p
        .stack
        .child_by_name(name)
        .and_then(|c| c.downcast::<gtk::Box>().ok())
    else {
        return;
    };
    while let Some(child) = holder.first_child() {
        holder.remove(&child);
    }
    holder.append(&builder(p));
}

/// GTK list model built from strings (for drop-down lists).
fn string_list(items: &[String]) -> gtk::StringList {
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    gtk::StringList::new(&refs)
}

/// Drop-down list row, with search beyond 12 items. The `selected` index
/// is clamped to the last item.
fn combo(title: &str, items: &[String], selected: usize) -> adw::ComboRow {
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&string_list(items))
        .enable_search(items.len() > 12)
        .build();
    row.set_selected(selected.min(items.len().saturating_sub(1)) as u32);
    row
}

/// Bounded numeric input row, with step and number of decimals.
fn spin(title: &str, min: f64, max: f64, step: f64, value: f64, digits: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_title(title);
    row.set_digits(digits);
    row.set_value(value);
    row
}

/// Titled group of rows, with an optional description.
fn group(title: &str, description: Option<&str>) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    if let Some(d) = description {
        g.set_description(Some(d));
    }
    g
}

/// Finalizes a page: vertically expandable (it scrolls by itself), and
/// converted to a generic `gtk::Widget` (`upcast`), the type expected by
/// the [`PAGES`] table.
fn scrolled(page: adw::PreferencesPage) -> gtk::Widget {
    page.set_vexpand(true);
    page.upcast()
}

// ── Outputs ───────────────────────────────────────────────────────────────
//
// Output settings are not saved on every change: they are applied to the
// session through the `wlr-output-management` protocol (module `outputs`)
// on an "Apply" click, then a dialog asks for confirmation. Without an
// answer within 15 s, the previous settings come back, so that a mode that
// no longer displays anything does not leave the user without a screen.
// Only confirmed settings are written to the file.

/// Offered orientations: label and matching rotation.
const ROTATIONS: [(&str, outputs::Transform); 4] = [
    ("Landscape", outputs::Transform::Normal),
    ("Portrait (90°)", outputs::Transform::_90),
    ("Landscape flipped (180°)", outputs::Transform::_180),
    ("Portrait (270°)", outputs::Transform::_270),
];

/// An output as read when the page was opened, and the widgets that
/// configure it. The page keeps the list to build the settings on click.
struct ScreenRows {
    head: outputs::Head,
    mode: adw::ComboRow,
    rotation: adw::ComboRow,
    scale: adw::SpinRow,
    x: adw::SpinRow,
    y: adw::SpinRow,
}

impl ScreenRows {
    /// Settings chosen in the widgets. `copied()` turns the
    /// `Option<&Mode>` into an `Option<Mode>` (the type is `Copy`).
    fn setting(&self) -> outputs::Setting {
        let mode = self.head.modes.get(self.mode.selected() as usize).copied();
        outputs::Setting {
            name: self.head.name.clone(),
            mode: mode.map(|m| (m.width, m.height, m.refresh)),
            position: Some((self.x.value() as i32, self.y.value() as i32)),
            transform: ROTATIONS
                .get(self.rotation.selected() as usize)
                .map(|r| r.1),
            scale: Some(self.scale.value()),
        }
    }

    /// The output's settings as they were when the page was opened, so we
    /// can go back to them.
    fn previous(&self) -> outputs::Setting {
        outputs::Setting {
            name: self.head.name.clone(),
            mode: self.head.current.map(|m| (m.width, m.height, m.refresh)),
            position: Some(self.head.position),
            transform: Some(self.head.transform),
            scale: Some(self.head.scale),
        }
    }
}

/// "Outputs" page: one group per output (resolution, orientation, scale,
/// position) and the Refresh / Apply buttons.
fn screens_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    // Step 1: read the outputs. On failure (compositor without the
    // protocol, no Wayland session), the page only shows the error.
    let heads = match outputs::list() {
        Ok(h) => h,
        Err(err) => {
            let g = group(
                tr("Displays"),
                Some(&tr("Cannot read the displays: {err}").replace("{err}", &err.to_string())),
            );
            page.add(&g);
            return scrolled(page);
        }
    };
    // Step 2: one group of widgets per output, prefilled with the current
    // state. `into_iter().map(…).collect()` turns each `Head` into a
    // `ScreenRows` (the `Head` is moved into it). The whole is put in an
    // `Rc` to be shared with the handler of the "Apply" button.
    let rows: Rc<Vec<ScreenRows>> = Rc::new(
        heads
            .into_iter()
            .map(|head| {
                let g = group(&head.name, Some(&head.description));
                let labels: Vec<String> = head
                    .modes
                    .iter()
                    .map(|m| {
                        if m.preferred {
                            tr("{} (recommended)").replacen("{}", &m.label().to_string(), 1)
                        } else {
                            m.label()
                        }
                    })
                    .collect();
                let current = head
                    .current
                    .and_then(|c| head.modes.iter().position(|m| *m == c))
                    .unwrap_or(0);
                let mode = combo(tr("Resolution"), &labels, current);
                let rot_labels: Vec<String> =
                    ROTATIONS.iter().map(|r| tr(r.0).to_owned()).collect();
                let rot_now = ROTATIONS
                    .iter()
                    .position(|r| r.1 == head.transform)
                    .unwrap_or(0);
                let rotation = combo(tr("Orientation"), &rot_labels, rot_now);
                // Same bounds as the configuration (1 to 4).
                let scale = spin(tr("Scale"), 1.0, 4.0, 0.25, head.scale, 2);
                let x = spin(
                    tr("Horizontal position"),
                    -16384.0,
                    16384.0,
                    1.0,
                    head.position.0 as f64,
                    0,
                );
                let y = spin(
                    tr("Vertical position"),
                    -16384.0,
                    16384.0,
                    1.0,
                    head.position.1 as f64,
                    0,
                );
                // `upcast_ref` views each row as a `gtk::Widget` so they can
                // be stored in the same array (the elements of an array must
                // all have the same type).
                for r in [
                    mode.upcast_ref::<gtk::Widget>(),
                    rotation.upcast_ref(),
                    scale.upcast_ref(),
                    x.upcast_ref(),
                    y.upcast_ref(),
                ] {
                    g.add(r);
                }
                page.add(&g);
                ScreenRows {
                    head,
                    mode,
                    rotation,
                    scale,
                    x,
                    y,
                }
            })
            .collect(),
    );

    // Step 3: action buttons.
    let actions = group(
        "",
        Some(tr("Settings apply at once; without confirmation within 15 seconds, the previous ones come back.")),
    );
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_halign(gtk::Align::End);
    let refresh = gtk::Button::with_label(tr("Refresh"));
    let apply = gtk::Button::with_label(tr("Apply"));
    apply.add_css_class("suggested-action");
    buttons.append(&refresh);
    buttons.append(&apply);
    actions.add(&buttons);
    page.add(&actions);

    // Step 4: signals. Each closure gets its own clone of the `Rc<Prefs>`
    // (`pr`, `pa`); `rows` is moved into the second one. On an "Apply"
    // click: immediate application, then a confirmation dialog with the
    // wanted and previous settings.
    let pr = p.clone();
    refresh.connect_clicked(move |_| rebuild(&pr, "screens"));
    let pa = p.clone();
    apply.connect_clicked(move |_| {
        let wanted: Vec<_> = rows.iter().map(ScreenRows::setting).collect();
        let previous: Vec<_> = rows.iter().map(ScreenRows::previous).collect();
        if let Err(err) = outputs::apply(&wanted) {
            pa.toast(&err);
            return;
        }
        confirm_screens(&pa, wanted, previous);
    });
    scrolled(page)
}

/// "Keep these settings?" — automatic revert after 15 s.
///
/// Two event sources cooperate: a GLib timer that counts down every second,
/// and the dialog's `response` signal. They share two small values,
/// `remaining` (seconds left) and `decided` (the user answered), in
/// `Rc<Cell<…>>`s: shared between two closures and modifiable, with no
/// borrow to manage (`Cell` copies values in and out with `get`/`set`).
fn confirm_screens(p: &Rc<Prefs>, wanted: Vec<outputs::Setting>, previous: Vec<outputs::Setting>) {
    let dialog = adw::AlertDialog::new(
        Some(tr("Keep these display settings?")),
        Some(tr("Reverting to the previous settings in 15 seconds.")),
    );
    dialog.add_responses(&[("revert", tr("Revert")), ("keep", tr("Keep"))]);
    dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("revert"));
    dialog.set_close_response("revert");
    // Step 1: countdown. `timeout_add_seconds_local` calls the closure
    // every second on the main thread, as long as it returns
    // `ControlFlow::Continue`. The `{ … }` block creates local clones, to be
    // moved into the closure, without shadowing the originals used
    // afterwards.
    let remaining = Rc::new(std::cell::Cell::new(15));
    let decided = Rc::new(std::cell::Cell::new(false));
    {
        let (dialog, remaining, decided) = (dialog.clone(), remaining.clone(), decided.clone());
        glib::timeout_add_seconds_local(1, move || {
            if decided.get() {
                return glib::ControlFlow::Break;
            }
            let left = remaining.get() - 1;
            remaining.set(left);
            if left <= 0 {
                // Same as a click on "Revert".
                dialog.set_close_response("revert");
                dialog.close();
                return glib::ControlFlow::Break;
            }
            dialog.set_body(
                &tr("Reverting to the previous settings in {left} seconds.")
                    .replace("{left}", &left.to_string()),
            );
            glib::ControlFlow::Continue
        });
    }
    // Step 2: answer (button, Escape, close or end of the countdown).
    // `None`: listen to every response, not a single one.
    let pc = p.clone();
    dialog.connect_response(None, move |_, response| {
        decided.set(true);
        // Outside the dialog's signal: the outputs page is rebuilt.
        let (pc, wanted, previous, keep) = (
            pc.clone(),
            wanted.clone(),
            previous.clone(),
            response == "keep",
        );
        // `idle_add_local_once` defers the work until the main loop is
        // idle: we do not destroy the page (and its widgets) while the
        // dialog is still emitting its signal.
        glib::idle_add_local_once(move || {
            // Keep: save each configured output to the file, starting from
            // its existing block. Revert: re-apply the previous settings to
            // the session, without writing anything.
            if keep {
                let saved = pc.commit(|e| {
                    for s in &wanted {
                        let current = e.config().ok().and_then(|c| c.output(&s.name).cloned());
                        e.set_output(&output_config(s, current))?;
                    }
                    Ok(())
                });
                if saved {
                    pc.toast(tr("Display settings saved"));
                }
            } else {
                match outputs::apply(&previous) {
                    Ok(()) => pc.toast(tr("Previous settings restored")),
                    Err(err) => {
                        pc.toast(&tr("Cannot revert: {err}").replace("{err}", &err.to_string()))
                    }
                }
            }
            rebuild(&pc, "screens");
        });
    });
    // Step 3: show the dialog on top of the window.
    if let Some(w) = p.window.borrow().as_ref() {
        dialog.present(Some(w));
    }
}

/// Dialog of the installed wallpapers, as thumbnails with their names; a
/// click puts the image in the Wallpaper row (`row`) and applies it.
fn wallpaper_gallery(anchor: &gtk::Button, row: adw::EntryRow) {
    let found = waystep_prefs::wallpapers::installed();
    let dialog = adw::Dialog::builder()
        .title(tr("Installed wallpapers"))
        .content_width(760)
        .content_height(540)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    if found.is_empty() {
        let status = adw::StatusPage::builder()
            .icon_name("image-missing-symbolic")
            .title(tr("No installed wallpaper found"))
            .build();
        view.set_content(Some(&status));
    } else {
        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .activate_on_single_click(true)
            .homogeneous(true)
            .min_children_per_line(2)
            .max_children_per_line(6)
            .row_spacing(12)
            .column_spacing(12)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .valign(gtk::Align::Start)
            .build();
        for w in &found {
            let picture = gtk::Picture::builder()
                .width_request(192)
                .height_request(108)
                .content_fit(gtk::ContentFit::Cover)
                .build();
            let label = gtk::Label::builder()
                .label(&w.name)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(22)
                .build();
            let tile = gtk::Box::new(gtk::Orientation::Vertical, 4);
            tile.append(&picture);
            tile.append(&label);
            tile.set_tooltip_text(Some(&w.path.to_string_lossy()));
            flow.append(&tile);
            load_thumbnail(&picture, w.path.clone());
        }
        let paths: Vec<std::path::PathBuf> = found.into_iter().map(|w| w.path).collect();
        let d = dialog.clone();
        flow.connect_child_activated(move |_, child| {
            if let Some(path) = usize::try_from(child.index())
                .ok()
                .and_then(|i| paths.get(i))
            {
                row.set_text(&path.to_string_lossy());
                row.emit_by_name::<()>("apply", &[]);
            }
            d.close();
        });
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&flow)
            .build();
        view.set_content(Some(&scroll));
    }
    dialog.set_child(Some(&view));
    dialog.present(Some(anchor));
}

/// Loads a small version of the image `path` into `picture`, off the main
/// thread: gdk-pixbuf decodes at the reduced size (JPEG decodes directly
/// at a fraction of its size), so a folder of 4K photos neither blocks the
/// window nor fills the memory. A file gdk-pixbuf cannot read leaves the
/// thumbnail empty.
fn load_thumbnail(picture: &gtk::Picture, path: std::path::PathBuf) {
    let picture = picture.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let decoded = gio::spawn_blocking(move || {
            let p = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, 384, 216, true).ok()?;
            Some((
                p.read_pixel_bytes(),
                p.width(),
                p.height(),
                p.rowstride(),
                p.has_alpha(),
            ))
        })
        .await;
        let (Ok(Some((bytes, w, h, stride, alpha))), Some(picture)) = (decoded, picture.upgrade())
        else {
            return;
        };
        let format = if alpha {
            gtk::gdk::MemoryFormat::R8g8b8a8
        } else {
            gtk::gdk::MemoryFormat::R8g8b8
        };
        let texture = gtk::gdk::MemoryTexture::new(w, h, format, &bytes, stride as usize);
        picture.set_paintable(Some(&texture));
    });
}

/// Translates an applied setting (`outputs::Setting`, protocol vocabulary)
/// into an `output` block of the configuration (`OutputConfig`), starting
/// from the existing block if there is one. The rotation goes through its
/// textual name, shared by both representations.
fn output_config(s: &outputs::Setting, current: Option<OutputConfig>) -> OutputConfig {
    let mut o = current.unwrap_or(OutputConfig {
        name: s.name.clone(),
        scale: None,
        mode: None,
        transform: None,
        position: None,
    });
    if let Some((w, h, r)) = s.mode {
        o.mode = Some(OutputMode {
            width: w,
            height: h,
            refresh_mhz: r,
        });
    }
    o.scale = s.scale;
    o.position = s.position;
    o.transform = s
        .transform
        .and_then(|t| outputs::transform_name(t).parse::<OutputTransform>().ok());
    o
}

// ── Keyboard ──────────────────────────────────────────────────────────────

/// Offered XKB option groups, each as a drop-down list: prefix of the
/// option name (`grp:…`) and title.
const OPTION_GROUPS: [(&str, &str); 3] = [
    ("grp", "Switch layout"),
    ("compose", "Compose key"),
    ("caps", "Caps Lock"),
];

/// "Keyboard" page: main layout and variant, secondary layout, common
/// options, key repeat, and a field to try it out.
///
/// The configuration stores everything in comma-separated strings
/// (`layout "fr,us"`, `variant "oss,"`, `options "…"`). The page splits
/// them to prefill the widgets, and a single `save` closure puts
/// everything back together on each change.
fn keyboard_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    // Step 1: XKB registry (shared through `Rc` with several closures) and
    // splitting of the current settings.
    let reg = Rc::new(xkb::Registry::load());
    let kb = p.config().keyboard;
    let layouts: Vec<&str> = kb.layout.split(',').map(str::trim).collect();
    let variants: Vec<&str> = kb.variant.split(',').map(str::trim).collect();
    let options: Vec<String> = kb
        .options
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    // Step 2: layout lists. The secondary one starts with "None"
    // (none), hence the index offset of 1. `index_of` is a closure that
    // borrows `reg`: it is only used during construction, not in a signal.
    let layout_labels: Vec<String> = reg.layouts.iter().map(|l| l.description.clone()).collect();
    let index_of = |name: &str| reg.layouts.iter().position(|l| l.name == name);

    let g = group(tr("Layout"), None);
    let main = combo(
        tr("Main layout"),
        &layout_labels,
        index_of(layouts.first().copied().unwrap_or("us"))
            .or_else(|| index_of("us"))
            .unwrap_or(0),
    );
    let variant = adw::ComboRow::builder().title(tr("Variant")).build();
    let mut second_labels = vec![tr("None").to_owned()];
    second_labels.extend(layout_labels.iter().cloned());
    let second = combo(
        tr("Secondary layout"),
        &second_labels,
        layouts
            .get(1)
            .and_then(|n| index_of(n))
            .map_or(0, |i| i + 1),
    );
    second.set_enable_search(true);
    g.add(&main);
    g.add(&variant);
    g.add(&second);
    page.add(&g);

    // Step 3: `fill_variants` fills the variant list for a given layout and
    // returns their technical names (the index in the displayed list
    // matches the index in this vector; 0 = "Default", empty name).
    // The `{ … }` block prepares the clones captured by the `move` closure.
    // The names are kept in an `Rc<RefCell<…>>` because they change with
    // the main layout and are read by `save`.
    let fill_variants = {
        let reg = reg.clone();
        let variant = variant.clone();
        move |layout_index: usize, chosen: &str| {
            let mut labels = vec![tr("Default").to_owned()];
            let mut names = vec![String::new()];
            if let Some(l) = reg.layouts.get(layout_index) {
                for v in &l.variants {
                    labels.push(v.description.clone());
                    names.push(v.name.clone());
                }
            }
            variant.set_model(Some(&string_list(&labels)));
            variant.set_enable_search(labels.len() > 12);
            variant.set_selected(names.iter().position(|n| n == chosen).unwrap_or(0) as u32);
            names
        }
    };
    let variant_names = Rc::new(RefCell::new(fill_variants(
        main.selected() as usize,
        variants.first().copied().unwrap_or(""),
    )));

    // Step 4: one list per option group, with the XKB options whose name
    // starts with the group's prefix. For each, we keep the row and the
    // matching technical names.
    let og = group(tr("Options"), None);
    let mut option_rows = Vec::new();
    for (grp, title) in OPTION_GROUPS {
        let prefix = format!("{grp}:");
        let choices: Vec<&xkb::XkbOption> = reg
            .options
            .iter()
            .filter(|o| o.name.starts_with(&prefix))
            .collect();
        let mut labels = vec![tr("None").to_owned()];
        labels.extend(choices.iter().map(|o| o.description.clone()));
        let names: Vec<String> = choices.iter().map(|o| o.name.clone()).collect();
        let current = names
            .iter()
            .position(|n| options.contains(n))
            .map_or(0, |i| i + 1);
        let row = combo(tr(title), &labels, current);
        og.add(&row);
        option_rows.push((row, names));
    }
    page.add(&og);

    // Step 5: key repeat and test field. The test field is connected to
    // nothing: it is only there to type with the layout that was just
    // applied.
    let rg = group(tr("Repeat"), None);
    let delay = spin(
        tr("Delay before repeat (ms)"),
        100.0,
        2000.0,
        50.0,
        kb.repeat_delay as f64,
        0,
    );
    let rate = spin(
        tr("Repeats per second"),
        1.0,
        100.0,
        1.0,
        kb.repeat_rate as f64,
        0,
    );
    rg.add(&delay);
    rg.add(&rate);
    let test = adw::EntryRow::builder()
        .title(tr("Try the keyboard here"))
        .build();
    rg.add(&test);
    page.add(&rg);

    // Options from other groups, kept as they are.
    let other_options: Vec<String> = options
        .iter()
        .filter(|o| {
            !OPTION_GROUPS
                .iter()
                .any(|(g, _)| o.starts_with(&format!("{g}:")))
        })
        .cloned()
        .collect();
    // Step 6: the `save` closure, shared by all the page's signals, hence
    // `Rc::new(move || …)`: each signal gets a clone of it. It re-reads the
    // state of every widget and rebuilds the `keyboard` block. With a
    // secondary layout, the variant becomes `"main_variant,"` (no variant
    // for the second one).
    let option_rows = Rc::new(option_rows);
    let save = {
        let (p, reg, main, variant, second, delay, rate, option_rows, variant_names) = (
            p.clone(),
            reg.clone(),
            main.clone(),
            variant.clone(),
            second.clone(),
            delay.clone(),
            rate.clone(),
            option_rows.clone(),
            variant_names.clone(),
        );
        Rc::new(move || {
            let main_name = reg
                .layouts
                .get(main.selected() as usize)
                .map(|l| l.name.clone())
                .unwrap_or_else(|| "us".into());
            let var = variant_names
                .borrow()
                .get(variant.selected() as usize)
                .cloned()
                .unwrap_or_default();
            let (layout, variant) = match (second.selected() as usize).checked_sub(1) {
                Some(i) => match reg.layouts.get(i) {
                    Some(l) => (format!("{main_name},{}", l.name), format!("{var},")),
                    None => (main_name, var),
                },
                None => (main_name, var),
            };
            let mut opts = other_options.clone();
            for (row, names) in option_rows.iter() {
                if let Some(i) = (row.selected() as usize).checked_sub(1) {
                    if let Some(n) = names.get(i) {
                        opts.push(n.clone());
                    }
                }
            }
            let kb = Keyboard {
                layout,
                variant: if variant.trim_matches(',').is_empty() {
                    String::new()
                } else {
                    variant
                },
                options: (!opts.is_empty()).then(|| opts.join(",")),
                repeat_delay: delay.value() as i32,
                repeat_rate: rate.value() as i32,
            };
            p.commit(|e| e.set_keyboard(&kb));
        })
    };
    // Step 7: connect the signals, after prefilling. Changing the main
    // layout first replaces the variant list (new layout, default
    // variant), then saves.
    {
        let (save, fill, names) = (save.clone(), fill_variants.clone(), variant_names.clone());
        main.connect_selected_notify(move |row| {
            *names.borrow_mut() = fill(row.selected() as usize, "");
            save();
        });
    }
    {
        let save = save.clone();
        variant.connect_selected_notify(move |_| save());
    }
    {
        let save = save.clone();
        second.connect_selected_notify(move |_| save());
    }
    for (row, _) in option_rows.iter() {
        let save = save.clone();
        row.connect_selected_notify(move |_| save());
    }
    for row in [&delay, &rate] {
        let save = save.clone();
        row.connect_value_notify(move |_| save());
    }
    scrolled(page)
}

// ── Language and region ───────────────────────────────────────────────────

/// Locale categories that can be set separately: configuration key and
/// label.
const FORMATS: [(&str, &str); 5] = [
    ("time", "Dates and times"),
    ("numeric", "Numbers"),
    ("monetary", "Currency"),
    ("paper", "Paper format"),
    ("measurement", "Measurement units"),
];

/// "Language and region" page: language of Waystep's interface, then the
/// applications' locale (general language and formats per category).
fn language_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let config = p.config();
    let available = Rc::new(locales::available());

    // Step 1: Waystep's language. The order of the list and that of the two
    // `match`es (reading and writing) must agree.
    let g = group("Waystep", None);
    let ui = combo(
        tr("Waystep language"),
        &[
            tr("Automatic (from the applications language)").into(),
            "Français".into(),
            "English".into(),
            "Deutsch".into(),
            "Italiano".into(),
            "Español".into(),
            "Português".into(),
        ],
        match config.language {
            Language::Auto => 0,
            Language::Fr => 1,
            Language::En => 2,
            Language::De => 3,
            Language::It => 4,
            Language::Es => 5,
            Language::Pt => 6,
        },
    );
    g.add(&ui);
    page.add(&g);
    let pc = p.clone();
    ui.connect_selected_notify(move |row| {
        let l = match row.selected() {
            1 => Language::Fr,
            2 => Language::En,
            3 => Language::De,
            4 => Language::It,
            5 => Language::Es,
            6 => Language::Pt,
            _ => Language::Auto,
        };
        pc.commit(|e| e.set_language(l));
    });

    // Step 2: application locales. Each list starts with an "inherited"
    // choice (index 0 = no value in the configuration), followed by the
    // installed locales. `row_for` is a local closure that builds these
    // rows.
    let desc = if available.is_empty() {
        tr("No UTF-8 locale is installed (see locale-gen or the distribution's language packages).")
    } else {
        tr("Applies to applications launched after the change.")
    };
    let lg = group(tr("Applications"), Some(desc));
    let row_for = |title: &str, first: &str, key: &str| {
        let mut items = vec![first.to_owned()];
        items.extend(available.iter().cloned());
        let current = config
            .locale
            .get(key)
            .and_then(|v| available.iter().position(|a| a == v))
            .map_or(0, |i| i + 1);
        combo(title, &items, current)
    };
    let lang = row_for(tr("Language"), tr("System default"), "lang");
    lg.add(&lang);
    let formats = adw::ExpanderRow::builder()
        .title(tr("Formats"))
        .subtitle(tr("Dates, numbers, currency, paper, units"))
        .build();
    let mut rows = vec![("lang", lang)];
    for (key, title) in FORMATS {
        let r = row_for(tr(title), tr("Same as the language"), key);
        formats.add_row(&r);
        rows.push((key, r));
    }
    lg.add(&formats);
    page.add(&lg);
    // Step 3: one signal per row. The key (`lang`, `time`…) is captured by
    // the closure; the locale is re-read from the configuration at the time
    // of the change, so only one category is modified.
    for (key, row) in rows {
        let (pc, available) = (p.clone(), available.clone());
        row.connect_selected_notify(move |row| {
            let value = (row.selected() as usize)
                .checked_sub(1)
                .and_then(|i| available.get(i).cloned());
            let mut locale = pc.config().locale;
            locale.set(key, value);
            pc.commit(|e| e.set_locale(&locale));
        });
    }
    scrolled(page)
}

// ── Printers ──────────────────────────────────────────────────────────────

/// "Printers" page: list of CUPS printers, choice of the user's default
/// printer, access to the system tool.
fn printers_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    // Step 1: "Manage…" button, present in every case. If CUPS is not
    // running, the page stops at a help message.
    let manage = gtk::Button::with_label(tr("Manage printers…"));
    let pm = p.clone();
    manage.connect_clicked(move |_| match printers::open_manager() {
        Ok(tool) => pm.toast(&tr("Opening {tool}").replace("{tool}", tool)),
        Err(err) => pm.toast(&err),
    });
    if !printers::available() {
        let g = group(
            tr("Printers"),
            Some(tr("The CUPS printing service is not installed or not running. Install \"cups\", enable the cups service, then come back here.")),
        );
        g.set_header_suffix(Some(&manage));
        page.add(&g);
        return scrolled(page);
    }
    // Step 2: list and header buttons.
    let list = printers::list();
    let g = group(
        tr("Printers"),
        Some(if list.is_empty() {
            tr("No printers. \"Manage printers…\" opens the system tool to add one.")
        } else {
            tr("The default printer chosen here applies to your account (lpoptions). Adding and configuring printers: system tool.")
        }),
    );
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some(tr("Refresh")));
    actions.append(&refresh);
    actions.append(&manage);
    g.set_header_suffix(Some(&actions));
    let pr = p.clone();
    refresh.connect_clicked(move |_| rebuild(&pr, "printers"));
    // Step 3: one row per printer, with a check box. All boxes are put in
    // the group of the first one (`set_group`), which makes them mutually
    // exclusive like radio buttons. The `toggled` signal is emitted both
    // for the box being checked and for the one being unchecked; only the
    // former triggers `lpoptions`. `first` is an `Option` that stays `None`
    // until the first box has been created.
    let mut first: Option<gtk::CheckButton> = None;
    for printer in list {
        let row = adw::ActionRow::builder()
            .title(&printer.name)
            .subtitle(tr(&printer.status))
            .build();
        let check = gtk::CheckButton::builder()
            .tooltip_text(tr("Default printer"))
            .valign(gtk::Align::Center)
            .active(printer.default)
            .build();
        if let Some(f) = &first {
            check.set_group(Some(f));
        } else {
            first = Some(check.clone());
        }
        row.add_suffix(&check);
        row.set_activatable_widget(Some(&check));
        let (pc, name) = (p.clone(), printer.name.clone());
        check.connect_toggled(move |c| {
            if c.is_active() {
                match printers::set_default(&name) {
                    Ok(()) => pc.toast(
                        &tr("{name} is the default printer").replace("{name}", &name.to_string()),
                    ),
                    Err(err) => pc.toast(&err),
                }
            }
        });
        g.add(&row);
    }
    page.add(&g);
    scrolled(page)
}

// ── Windows and workspaces ────────────────────────────────────────────────

/// "Windows and workspaces" page: theme, placement and edge snapping of
/// new windows, focus and moving, hot corners, workspace names.
fn windows_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let config = p.config();
    // Theme: the `THEMES` table provides both the displayed labels and the
    // names written to the configuration (`next` by default). It is a
    // constant array, copied into the closure by `move`.
    let g = group(tr("Appearance"), None);
    let themes = waystep_config::THEMES;
    let theme = combo(
        tr("Theme"),
        &themes
            .iter()
            .map(|(_, l)| (*l).to_owned())
            .collect::<Vec<_>>(),
        themes
            .iter()
            .position(|(n, _)| *n == config.theme)
            .unwrap_or(0),
    );
    theme.set_subtitle(tr(
        "Applied at once; distribution themes show its logo when installed.",
    ));
    g.add(&theme);
    page.add(&g);
    let pc = p.clone();
    theme.connect_selected_notify(move |row| {
        let t = themes
            .get(row.selected() as usize)
            .map_or("next", |(n, _)| *n);
        pc.commit(|e| e.set_strings("theme", &[t.into()]));
    });
    // Window Maker theme (`wm-theme`): a `Name.themed` directory or a
    // `.style` file, loaded over the built-in theme chosen above. The
    // compositor applies it as soon as the configuration is reloaded
    // (waystep-prefs triggers that reload on every commit); an empty
    // field removes the key from the configuration.
    let wm = adw::EntryRow::builder()
        .title(tr("Window Maker theme"))
        .text(config.wm_theme.clone().unwrap_or_default())
        .show_apply_button(true)
        .build();
    g.add(&wm);
    // An `EntryRow` has no `subtitle` property: the hint is a plain
    // label below, dimmed like the other captions of the panel.
    let hint = gtk::Label::new(Some(tr(
        "Path of a .themed directory or a .style file; empty to load none.",
    )));
    hint.add_css_class("dim-label");
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    g.add(&hint);
    let pc = p.clone();
    wm.connect_apply(move |row| {
        let text = row.text().trim().to_owned();
        pc.commit(|e| {
            if text.is_empty() {
                e.remove("wm-theme", None);
                Ok(())
            } else {
                e.set_strings("wm-theme", &[text])
            }
        });
    });

    // Wallpaper (`backdrop`, Window Maker's `wmsetbg`): the image shown
    // behind every workspace that has no wallpaper of its own; one per
    // workspace is set in the configuration (`backdrop N "path"`) or with
    // `waystep msg set-backdrop N path`. Empty field: no wallpaper.
    let global = config
        .backdrops
        .iter()
        .rev()
        .find(|b| b.workspace.is_none())
        .map(|b| b.path.clone())
        .unwrap_or_default();
    let wall = adw::EntryRow::builder()
        .title(tr("Wallpaper"))
        .text(global)
        .show_apply_button(true)
        .build();
    let choose = gtk::Button::from_icon_name("document-open-symbolic");
    choose.set_valign(gtk::Align::Center);
    choose.set_tooltip_text(Some(tr("Choose an image file…")));
    choose.add_css_class("flat");
    wall.add_suffix(&choose);
    // Thumbnails of the wallpapers installed by the distribution and the
    // desktops (`wallpapers.rs`).
    let gallery = gtk::Button::from_icon_name("view-grid-symbolic");
    gallery.set_valign(gtk::Align::Center);
    gallery.set_tooltip_text(Some(tr("Installed wallpapers…")));
    gallery.add_css_class("flat");
    wall.add_suffix(&gallery);
    g.add(&wall);
    let hint = gtk::Label::new(Some(tr(
        "Image for every workspace (PNG, JPEG, SVG, XPM…), scaled to cover the screen; empty for none. One per workspace: backdrop N \"path\" in the configuration.",
    )));
    hint.add_css_class("dim-label");
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    g.add(&hint);
    // Without an image: the gradient in the distribution's colors (the
    // default) or the plain color (`background`).
    let gradient = adw::SwitchRow::builder()
        .title(tr("Gradient in the distribution's colors"))
        .subtitle(tr(
            "Behind a workspace without an image; otherwise the plain background color.",
        ))
        .active(config.background == waystep_config::Background::Gradient)
        .build();
    g.add(&gradient);
    let pc = p.clone();
    gradient.connect_active_notify(move |r| {
        let v = if r.is_active() { "gradient" } else { "plain" };
        pc.commit(|e| e.set_strings("background", &[v.into()]));
    });
    let row = wall.clone();
    gallery.connect_clicked(move |button| wallpaper_gallery(button, row.clone()));
    let pc = p.clone();
    wall.connect_apply(move |row| {
        let text = row.text().trim().to_owned();
        pc.commit(|e| e.set_backdrop(None, (!text.is_empty()).then_some(text.as_str())));
    });
    let row = wall.clone();
    choose.connect_clicked(move |button| {
        let dialog = gtk::FileDialog::builder()
            .title(tr("Wallpaper"))
            .modal(true)
            .build();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(tr("Images")));
        filter.add_pixbuf_formats();
        filter.add_suffix("svg");
        filter.add_suffix("xpm");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        let row = row.clone();
        let window = button.root().and_downcast::<gtk::Window>();
        dialog.open(window.as_ref(), gio::Cancellable::NONE, move |result| {
            if let Some(path) = result.ok().and_then(|f| f.path()) {
                row.set_text(&path.to_string_lossy());
                row.emit_by_name::<()>("apply", &[]);
            }
        });
    });

    // Placement and edge snapping.
    let g = group(tr("New windows"), None);
    let placement = combo(
        tr("Placement"),
        &[
            tr("First free place").into(),
            tr("Cascade").into(),
            tr("Centered").into(),
        ],
        match config.placement {
            Placement::Smart => 0,
            Placement::Cascade => 1,
            Placement::Center => 2,
        },
    );
    g.add(&placement);
    let snapping = adw::SwitchRow::builder()
        .title(tr("Snapping to screen edges"))
        .subtitle(tr("Dropped against an edge, a window takes half of the screen; in a corner, a quarter; at the top, the whole screen."))
        .active(config.edge_snapping)
        .build();
    g.add(&snapping);
    page.add(&g);
    let pc = p.clone();
    snapping.connect_active_notify(move |row| {
        let on = row.is_active();
        pc.commit(|e| e.set_bool("edge-snapping", on));
    });
    let pc = p.clone();
    placement.connect_selected_notify(move |row| {
        let pl = match row.selected() {
            1 => Placement::Cascade,
            2 => Placement::Center,
            _ => Placement::Smart,
        };
        pc.commit(|e| e.set_placement(pl));
    });

    focus_group(p, &page, &config);
    hot_corners_group(p, &page, &config);

    // Workspace names: validated by the field's apply button (`apply`
    // signal), not on every keystroke. An empty list is rejected.
    let wg = group(
        tr("Workspaces"),
        Some(tr(
            "One name per workspace. The windows of a removed workspace move to the last one.",
        )),
    );
    let names = adw::EntryRow::builder()
        .title(tr("Names, separated by commas"))
        .text(config.workspaces.join(", "))
        .show_apply_button(true)
        .build();
    wg.add(&names);
    page.add(&wg);
    let pc = p.clone();
    names.connect_apply(move |row| {
        let list: Vec<String> = row
            .text()
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if list.is_empty() {
            pc.toast(tr("At least one workspace is needed"));
            return;
        }
        pc.commit(|e| e.set_workspaces(&list));
    });
    scrolled(page)
}

/// Focus, moving windows, balloons, Clip.
///
/// Adds its group to `page`. The three numeric settings and the two
/// switches are connected in a loop: only the configuration key changes
/// from one row to the next, and each closure captures its own.
fn focus_group(p: &Rc<Prefs>, page: &adw::PreferencesPage, config: &waystep_config::Config) {
    let g = group(tr("Focus and moving"), None);
    let focus = combo(
        tr("Focus"),
        &[tr("Click").into(), tr("Hover").into()],
        // A boolean converted to an integer (0 or 1) gives the index directly.
        (config.focus_mode == waystep_config::FocusMode::Sloppy) as usize,
    );
    g.add(&focus);
    let raise = spin(
        tr("Raise on hover after (ms)"),
        0.0,
        10_000.0,
        50.0,
        config.raise_delay as f64,
        0,
    );
    raise.set_subtitle(tr(
        "0: the hovered window takes the focus without being raised.",
    ));
    g.add(&raise);
    let resistance = spin(
        tr("Edge resistance (pt)"),
        0.0,
        64.0,
        1.0,
        config.edge_resistance as f64,
        0,
    );
    resistance.set_subtitle(tr(
        "A moved window sticks to the edges of the screen and of the other windows.",
    ));
    g.add(&resistance);
    let push = spin(
        tr("Switch workspace by pushing a window to the edge (ms)"),
        0.0,
        5_000.0,
        50.0,
        config.edge_workspace_delay as f64,
        0,
    );
    push.set_subtitle(tr("Delay against the left or right edge; 0: never."));
    g.add(&push);
    let dclick = spin(
        tr("Double-click delay (ms)"),
        100.0,
        2_000.0,
        10.0,
        config.double_click_delay as f64,
        0,
    );
    dclick.set_subtitle(tr(
        "Longest interval between the two clicks on a title bar, a tile or an icon.",
    ));
    g.add(&dclick);
    let slide = adw::SwitchRow::builder()
        .title(tr("Slide between workspaces"))
        .subtitle(tr(
            "The windows of the new workspace slide in from the side.",
        ))
        .active(config.workspace_animation == waystep_config::WorkspaceAnimation::Slide)
        .build();
    g.add(&slide);
    let balloons = adw::SwitchRow::builder()
        .title(tr("Help balloons"))
        .subtitle(tr("Dock icon names and truncated titles, on hover."))
        .active(config.balloons)
        .build();
    g.add(&balloons);
    let menu_icons = adw::SwitchRow::builder()
        .title(tr("Icons in menus"))
        .subtitle(tr(
            "Application icons in front of the Applications, Windows and launch entries.",
        ))
        .active(config.menu_icons)
        .build();
    g.add(&menu_icons);
    let side = adw::SwitchRow::builder()
        .title(tr("Resize from the window sides"))
        .subtitle(tr(
            "Besides the bottom bar (Window Maker's only handles); Alt + right drag resizes too.",
        ))
        .active(config.side_resize)
        .build();
    g.add(&side);
    let attract = adw::SwitchRow::builder()
        .title(tr("The Clip attracts icons"))
        .subtitle(tr(
            "Applications opened on a workspace show up next to its Clip.",
        ))
        .active(config.clip_attract)
        .build();
    g.add(&attract);
    page.add(&g);

    let pc = p.clone();
    focus.connect_selected_notify(move |row| {
        let v = if row.selected() == 1 {
            "sloppy"
        } else {
            "click"
        };
        pc.commit(|e| e.set_strings("focus-mode", &[v.into()]));
    });
    for (row, key) in [
        (raise, "raise-delay"),
        (resistance, "edge-resistance"),
        (push, "edge-workspace-delay"),
        (dclick, "double-click-delay"),
    ] {
        let pc = p.clone();
        row.connect_value_notify(move |r| {
            let v = r.value().round() as i64;
            pc.commit(|e| e.set_int(key, v));
        });
    }
    let pc = p.clone();
    slide.connect_active_notify(move |r| {
        let v = if r.is_active() { "slide" } else { "none" };
        pc.commit(|e| e.set_strings("workspace-animation", &[v.into()]));
    });
    for (row, key) in [
        (balloons, "balloons"),
        (menu_icons, "menu-icons"),
        (side, "side-resize"),
        (attract, "clip-attract"),
    ] {
        let pc = p.clone();
        row.connect_active_notify(move |r| {
            let on = r.is_active();
            pc.commit(|e| e.set_bool(key, on));
        });
    }
}

/// Hot corners: one action per corner, among the most common ones.
///
/// The offered actions are values of the `Action` `enum` from
/// `waystep-config`, to compare them with the configuration read, and
/// their KDL name for writing (`kdl`). An action set by hand that is not in
/// the list is added in last position; choosing it again changes nothing.
fn hot_corners_group(p: &Rc<Prefs>, page: &adw::PreferencesPage, config: &waystep_config::Config) {
    use waystep_config::{Action, HotCorners};
    let g = group(
        tr("Hot corners"),
        Some(tr(
            "The pointer pushed into a screen corner triggers an action.",
        )),
    );
    let presets: [(&str, Option<Action>); 6] = [
        (tr("No action"), None),
        (tr("Next workspace"), Some(Action::WorkspaceNext)),
        (tr("Previous workspace"), Some(Action::WorkspacePrevious)),
        (tr("Next window"), Some(Action::FocusNext)),
        (tr("Open a terminal"), Some(Action::Terminal)),
        (tr("Miniaturize the window"), Some(Action::Miniaturize)),
    ];
    let kdl = |a: &Option<Action>| -> Option<&'static str> {
        match a {
            Some(Action::WorkspaceNext) => Some("workspace-next"),
            Some(Action::WorkspacePrevious) => Some("workspace-previous"),
            Some(Action::FocusNext) => Some("focus-next"),
            Some(Action::Terminal) => Some("terminal"),
            Some(Action::Miniaturize) => Some("miniaturize"),
            _ => None,
        }
    };
    let titles = [
        tr("Top left"),
        tr("Top right"),
        tr("Bottom left"),
        tr("Bottom right"),
    ];
    // The order of the titles follows that of `HotCorners::NAMES` and of
    // `hot_corners.actions`: index `c` designates the same corner everywhere.
    for (c, title) in titles.into_iter().enumerate() {
        let current = &config.hot_corners.actions[c];
        let mut items: Vec<String> = presets.iter().map(|(l, _)| (*l).to_owned()).collect();
        let selected = match presets.iter().position(|(_, a)| a == current) {
            Some(i) => i,
            None => {
                // Action set by hand: shown, kept as long as it is not changed.
                items.push(describe_action(current.as_ref().expect("current action")));
                items.len() - 1
            }
        };
        let row = combo(title, &items, selected);
        g.add(&row);
        let pc = p.clone();
        let actions: Vec<Option<&'static str>> = presets.iter().map(|(_, a)| kdl(a)).collect();
        row.connect_selected_notify(move |r| {
            let i = r.selected() as usize;
            if i >= actions.len() {
                return;
            }
            let action = actions[i];
            pc.commit(|e| e.set_hot_corner(HotCorners::NAMES[c], action));
        });
    }
    let delay = spin(
        tr("Delay (ms)"),
        0.0,
        5_000.0,
        50.0,
        config.hot_corners.delay as f64,
        0,
    );
    g.add(&delay);
    let pc = p.clone();
    delay.connect_value_notify(move |r| {
        let v = r.value().round() as u32;
        pc.commit(|e| e.set_hot_corner_delay(v));
    });
    page.add(&g);
}

// ── Dock ──────────────────────────────────────────────────────────────────
//
// The dock content (launchers and dock-apps) is not in waystep.kdl but in
// `state.kdl`, which the compositor also updates when the dock is
// rearranged with the mouse. The page therefore reads and writes that file
// (`Prefs::dock`, `Prefs::commit_dock`) and rebuilds itself after each
// change.

/// Splits a typed command: spaces, single or double quotes.
///
/// Small state machine: `quote` remembers the open quote (or `None`),
/// `cur` the current word. `any` records that a quote was seen in the
/// word, to keep an empty argument written `""`. There is no escape
/// character. The `match` is on the (state, character) pair; the
/// `if c == q` guards refine the patterns.
pub fn split_command(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    // `mem::take` returns the content of `cur` and replaces
                    // it with an empty string, without a copy.
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Dialog of the installed dock-apps (`waystep_config::dockapps`): one
/// row each with its description and an "in the dock" switch. A switch
/// saves the dock at once and the compositor applies it on the reload
/// (the dock-app starts or stops); the Dock page is rebuilt when the
/// dialog closes.
fn dockapp_gallery(p: &Rc<Prefs>, anchor: &adw::ActionRow) {
    let own = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let installed = waystep_config::dockapps::installed(own.as_deref());
    let dialog = adw::Dialog::builder()
        .title(tr("Installed dock-apps"))
        .content_width(640)
        .content_height(560)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    if installed.is_empty() {
        let status = adw::StatusPage::builder()
            .icon_name("application-x-executable-symbolic")
            .title(tr("No installed dock-app found"))
            .build();
        view.set_content(Some(&status));
    } else {
        let page = adw::PreferencesPage::new();
        let g = adw::PreferencesGroup::new();
        let (_, in_dock) = p.dock();
        let mut thumbnails = Vec::new();
        // Waystep's own dock-apps can draw a preview tile; X11 ones cannot.
        let natives: Vec<String> = installed
            .iter()
            .filter(|d| !d.x11)
            .map(|d| d.command.clone())
            .collect();
        for d in installed {
            let about = match (d.about, d.x11) {
                (Some(a), _) => capitalized(tr(a)),
                (None, true) => capitalized(tr("Window Maker dock-app (X11).")),
                (None, false) => String::new(),
            };
            let row = adw::ActionRow::builder()
                .title(&d.command)
                .subtitle(&about)
                .build();
            let docked = in_dock
                .iter()
                .any(|c| c.first().map(String::as_str) == Some(d.command.as_str()));
            // Its live tile while it is in the dock, otherwise an icon.
            let thumbnail = dock_thumbnail(docked);
            row.add_prefix(&thumbnail);
            thumbnails.push((thumbnail, Shown::Program(d.command.clone())));
            let switch = gtk::Switch::builder()
                .valign(gtk::Align::Center)
                .tooltip_text(tr("In the dock"))
                .active(docked)
                .build();
            row.add_suffix(&switch);
            row.set_activatable_widget(Some(&switch));
            g.add(&row);
            let pc = p.clone();
            let command = d.command.clone();
            switch.connect_active_notify(move |sw| {
                let (launchers, mut apps) = pc.dock();
                let at = apps
                    .iter()
                    .position(|c| c.first().map(String::as_str) == Some(command.as_str()));
                match (sw.is_active(), at) {
                    (true, None) => apps.push(vec![command.clone()]),
                    (false, Some(i)) => {
                        apps.remove(i);
                    }
                    _ => return,
                }
                pc.commit_dock(launchers, apps);
            });
        }
        page.add(&g);
        view.set_content(Some(&page));
        dock_thumbnails(p, thumbnails, dock_previews(natives));
    }
    dialog.set_child(Some(&view));
    let pc = p.clone();
    dialog.connect_closed(move |_| rebuild(&pc, "dock"));
    dialog.present(Some(anchor));
}

/// `text` with its first letter in upper case (the catalog's descriptions
/// start in lower case, to follow "name: " in `--help`).
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "Dock" page: launchers (list, removal, addition by command) and
/// dock-apps (list, removal, addition from the installed dock-apps or by
/// command).
///
/// Each handler re-reads the dock at click time (`pc.dock()`), modifies
/// it, saves it, then rebuilds the page. Removal buttons capture the index
/// of their row (`i`).
/// One of the two lists of the dock that can be reordered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DockList {
    Launchers,
    DockApps,
}

impl DockList {
    /// Tag carried by a dragged row, so a row only lands in its own list.
    fn tag(self) -> &'static str {
        match self {
            DockList::Launchers => "launcher",
            DockList::DockApps => "dockapp",
        }
    }
}

/// Moves entry `from` of `list` to insertion rank `slot`
/// (`waystep_config::state::moved`), saves the dock and redraws the page.
/// The page is rebuilt once the current event is over: the widget that
/// received it is part of the page.
fn move_dock_entry(p: &Rc<Prefs>, list: DockList, from: usize, slot: usize) {
    let (mut launchers, mut apps) = p.dock();
    let changed = match list {
        DockList::Launchers => waystep_config::state::moved(&launchers, from, slot)
            .map(|l| launchers = l)
            .is_some(),
        DockList::DockApps => waystep_config::state::moved(&apps, from, slot)
            .map(|a| apps = a)
            .is_some(),
    };
    if changed {
        p.commit_dock(launchers, apps);
        let pc = p.clone();
        glib::idle_add_local_once(move || rebuild(&pc, "dock"));
    }
}

/// ↑ and ↓ buttons on row `i` of a list of `len` entries, and dragging the
/// row onto another row of the same list (dropped on the upper half of a
/// row: before it; on the lower half: after it).
fn reorder_controls(p: &Rc<Prefs>, row: &adw::ActionRow, list: DockList, i: usize, len: usize) {
    for (icon, tip, slot, enabled) in [
        ("go-up-symbolic", tr("Move up"), i.saturating_sub(1), i > 0),
        ("go-down-symbolic", tr("Move down"), i + 2, i + 1 < len),
    ] {
        let button = gtk::Button::from_icon_name(icon);
        button.set_valign(gtk::Align::Center);
        button.set_tooltip_text(Some(tip));
        button.add_css_class("flat");
        button.set_sensitive(enabled);
        row.add_suffix(&button);
        let pc = p.clone();
        button.connect_clicked(move |_| move_dock_entry(&pc, list, i, slot));
    }
    let source = gtk::DragSource::new();
    source.set_actions(gtk::gdk::DragAction::MOVE);
    let tag = format!("{}:{i}", list.tag());
    source.connect_prepare(move |_, _, _| {
        Some(gtk::gdk::ContentProvider::for_value(&tag.to_value()))
    });
    row.add_controller(source);
    let target = gtk::DropTarget::new(glib::Type::STRING, gtk::gdk::DragAction::MOVE);
    let pc = p.clone();
    let r = row.downgrade();
    target.connect_drop(move |_, value, _, y| {
        let Ok(text) = value.get::<String>() else {
            return false;
        };
        let Some(from) = text
            .strip_prefix(list.tag())
            .and_then(|t| t.strip_prefix(':'))
            .and_then(|n| n.parse::<usize>().ok())
        else {
            return false;
        };
        let lower = r.upgrade().is_some_and(|r| y > r.height() as f64 / 2.0);
        move_dock_entry(&pc, list, from, i + lower as usize);
        true
    });
    row.add_controller(target);
}

/// Side of a dock-app thumbnail on the Dock page, in logical pixels.
const THUMBNAIL: i32 = 40;

/// Icon of a dock-app with neither tile nor preview: the first of these
/// names that the icon theme has (Breeze has no symbolic variant; GTK
/// would show its "missing image" sign).
fn no_tile_icon() -> &'static str {
    const NAMES: [&str; 3] = [
        "application-x-executable-symbolic",
        "application-x-executable",
        "system-run",
    ];
    gtk::gdk::Display::default()
        .map(|d| gtk::IconTheme::for_display(&d))
        .and_then(|theme| NAMES.into_iter().find(|n| theme.has_icon(n)))
        .unwrap_or(NAMES[1])
}

/// Thumbnail for a dock-app row, filled by [`dock_thumbnails`]: the
/// generic icon unless `in_dock` (then empty until its tile is known, so
/// a dock-app in the dock does not flash the icon first).
fn dock_thumbnail(in_dock: bool) -> gtk::Image {
    let image = gtk::Image::builder()
        .pixel_size(THUMBNAIL)
        .valign(gtk::Align::Center)
        .build();
    if !in_dock {
        image.set_icon_name(Some(no_tile_icon()));
    }
    image
}

/// Previews of dock-apps, by program name: tiles drawn without the
/// compositor (`--preview`), shown for those out of the dock.
type Previews = Rc<RefCell<std::collections::HashMap<String, gtk::gdk::Texture>>>;

/// Asks each of Waystep's dock-apps in `programs` for a preview tile
/// (`PROGRAM --preview FILE`, all at once, in the background) and stores
/// each one in the returned map as it is ready. A dock-app that fails, or
/// takes more than ten seconds, gets none.
fn dock_previews(programs: Vec<String>) -> Previews {
    let previews = Previews::default();
    let dir = glib::user_runtime_dir().join(format!(
        "waystep-dockapp-previews-{}-{}",
        std::process::id(),
        glib::monotonic_time()
    ));
    if programs.is_empty() || std::fs::create_dir_all(&dir).is_err() {
        return previews;
    }
    let own = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let mut running: Vec<(String, std::path::PathBuf, std::process::Child)> = programs
        .into_iter()
        .filter_map(|program| {
            // The copy next to this program first, as the compositor does.
            let exe = own
                .as_ref()
                .map(|d| d.join(&program))
                .filter(|p| p.is_file())
                .unwrap_or_else(|| program.clone().into());
            let file = dir.join(format!("{program}.png"));
            std::process::Command::new(exe)
                .arg("--preview")
                .arg(&file)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()
                .map(|child| (program, file, child))
        })
        .collect();
    let started = std::time::Instant::now();
    let found = previews.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
        let late = started.elapsed() > std::time::Duration::from_secs(10);
        running.retain_mut(|(program, file, child)| match child.try_wait() {
            Ok(None) if !late => true,
            Ok(Some(status)) if status.success() => {
                if let Ok(texture) = gtk::gdk::Texture::from_filename(&*file) {
                    found.borrow_mut().insert(program.clone(), texture);
                }
                false
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                false
            }
        });
        if running.is_empty() {
            let _ = std::fs::remove_dir_all(&dir);
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    previews
}

/// Thumbnail for a launcher row, filled by [`dock_thumbnails`]: its icon
/// (theme name or file, as the dock finds it) until the first image of the
/// dock, empty if neither exists.
fn launcher_thumbnail(launcher: &Launcher) -> gtk::Image {
    let image = gtk::Image::builder()
        .pixel_size(THUMBNAIL)
        .valign(gtk::Align::Center)
        .build();
    let name = launcher
        .icon
        .clone()
        .or_else(|| launcher.command.first().cloned())
        .unwrap_or_default();
    let in_theme = gtk::gdk::Display::default()
        .is_some_and(|d| gtk::IconTheme::for_display(&d).has_icon(&name));
    if name.contains('/') && std::path::Path::new(&name).is_file() {
        image.set_from_file(Some(&name));
    } else if in_theme {
        image.set_icon_name(Some(&name));
    }
    image
}

/// Rank of each dock-app's tile in the dock image, `None` for those that
/// cannot start (they have no tile), and the number of tiles of the
/// image: the logo and the Clip, then the launchers, then the dock-apps
/// that run, in that order (`waystep msg dock-image`).
fn dock_tiles(launchers: usize, runnable: &[bool]) -> (Vec<Option<usize>>, usize) {
    let mut next = 2 + launchers;
    let ranks = runnable
        .iter()
        .map(|&run| {
            run.then(|| {
                next += 1;
                next - 1
            })
        })
        .collect();
    (ranks, next)
}

/// Which dock-app a thumbnail shows.
#[derive(Clone)]
enum Shown {
    /// Launcher `i` (rows of the Dock page, rebuilt after every change).
    Launcher(usize),
    /// Entry `i` of the dock-app list (rows of the Dock page, rebuilt
    /// after every change).
    Entry(usize),
    /// The first dock-app running this program (rows of the installed
    /// dock-apps, whose switches add and remove it while they are shown).
    Program(String),
}

/// Keeps launcher and dock-app thumbnails live: every second and a half
/// while one of them is shown, the session writes the dock as one column
/// of tiles (`waystep msg dock-image`), and each thumbnail shows its
/// tile, so a clock ticks in its row as in the dock. The dock is read
/// again at each tick; an image of a different number of tiles (the dock
/// changed in the meantime) is skipped. A dock-app out of the dock shows
/// its preview (`previews`) once there is one, otherwise, like one that
/// cannot start, the generic icon. The loop ends with the thumbnails.
fn dock_thumbnails(p: &Rc<Prefs>, pictures: Vec<(gtk::Image, Shown)>, previews: Previews) {
    if pictures.is_empty() {
        return;
    }
    let path = glib::user_runtime_dir().join(format!(
        "waystep-dock-thumbnails-{}-{}.png",
        std::process::id(),
        glib::monotonic_time()
    ));
    // Without a session the loop goes on: previews still come.
    let _ = session::dock_image(&path);
    let pictures: Vec<_> = pictures
        .into_iter()
        .map(|(picture, shown)| (picture.downgrade(), shown))
        .collect();
    let own = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let pc = p.clone();
    let icon = no_tile_icon();
    let tick = move || {
        let alive: Vec<_> = pictures
            .iter()
            .filter_map(|(weak, shown)| weak.upgrade().map(|p| (p, shown)))
            .collect();
        if alive.is_empty() {
            let _ = std::fs::remove_file(&path);
            return glib::ControlFlow::Break;
        }
        if !alive.iter().any(|(p, _)| p.is_mapped()) {
            return glib::ControlFlow::Continue;
        }
        let (launchers, apps) = pc.dock();
        let programs: Vec<&str> = apps
            .iter()
            .map(|d| d.first().map(String::as_str).unwrap_or_default())
            .collect();
        let runnable: Vec<bool> = programs
            .iter()
            .map(|program| waystep_config::dockapps::runnable(program, own.as_deref()))
            .collect();
        let (ranks, tiles) = dock_tiles(launchers.len(), &runnable);
        let rank = |shown: &Shown| match shown {
            // After the logo and the Clip.
            Shown::Launcher(i) => (*i < launchers.len()).then_some(2 + i),
            Shown::Entry(i) => ranks.get(*i).copied().flatten(),
            Shown::Program(name) => programs
                .iter()
                .position(|p| p == name)
                .and_then(|i| ranks[i]),
        };
        // The dock tiles, cut from the image: side, stride, format, pixels.
        let column = gtk::gdk_pixbuf::Pixbuf::from_file(&path)
            .ok()
            .filter(|i| i.width() > 0 && i.height() == i.width() * tiles as i32)
            .map(|image| {
                let format = if image.has_alpha() {
                    gtk::gdk::MemoryFormat::R8g8b8a8
                } else {
                    gtk::gdk::MemoryFormat::R8g8b8
                };
                (
                    image.width(),
                    image.rowstride() as usize,
                    format,
                    image.read_pixel_bytes(),
                )
            });
        for (picture, shown) in &alive {
            match (rank(shown), &column) {
                (Some(rank), Some((side, stride, format, bytes))) => {
                    let tile_bytes = *side as usize * stride;
                    let start = rank * tile_bytes;
                    // The last row of a pixbuf may be shorter than the
                    // stride.
                    let end = (start + tile_bytes).min(bytes.len());
                    if start < end {
                        let tile = glib::Bytes::from_bytes(bytes, start..end);
                        let texture =
                            gtk::gdk::MemoryTexture::new(*side, *side, *format, &tile, *stride);
                        picture.set_paintable(Some(&texture));
                    }
                }
                // In the dock, its tile not in this image: kept as it is.
                (Some(_), None) => {}
                (None, _) => {
                    let preview = match shown {
                        Shown::Program(name) => previews.borrow().get(name).cloned(),
                        Shown::Launcher(_) | Shown::Entry(_) => None,
                    };
                    match preview {
                        Some(texture) => picture.set_paintable(Some(&texture)),
                        None => picture.set_icon_name(Some(icon)),
                    }
                }
            }
        }
        let _ = session::dock_image(&path);
        glib::ControlFlow::Continue
    };
    let first = tick.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
        first();
    });
    glib::timeout_add_local(std::time::Duration::from_millis(1500), tick);
}

fn dock_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let (launchers, dockapps) = p.dock();
    // Thumbnails of the launchers and dock-apps, kept live together.
    let mut thumbnails = Vec::new();

    // Launchers.
    let lg = group(
        tr("Launchers"),
        Some(tr("Double-click a tile to launch it. In the dock itself: drag a tile to move it, out of the dock to remove it, an appicon onto it to dock it. Here: drag a row, or use the arrows, to reorder.")),
    );
    for (i, l) in launchers.iter().enumerate() {
        let row = adw::ActionRow::builder()
            .title(l.command.join(" "))
            .subtitle(l.icon.clone().unwrap_or_default())
            .build();
        // Its live tile, as in the dock; its icon until the first image.
        let thumbnail = launcher_thumbnail(l);
        row.add_prefix(&thumbnail);
        thumbnails.push((thumbnail, Shown::Launcher(i)));
        // tr("Settings…"): the icon's settings panel, in its own process
        // (`waystep-prefs --launcher i`, see `launcher.rs`).
        let settings = gtk::Button::from_icon_name("emblem-system-symbolic");
        settings.set_valign(gtk::Align::Center);
        settings.set_tooltip_text(Some(tr("Settings…")));
        settings.add_css_class("flat");
        row.add_suffix(&settings);
        settings.connect_clicked(move |_| {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe)
                    .args(["--launcher", &i.to_string()])
                    .spawn();
            }
        });
        reorder_controls(p, &row, DockList::Launchers, i, launchers.len());
        let remove = gtk::Button::from_icon_name("user-trash-symbolic");
        remove.set_valign(gtk::Align::Center);
        remove.set_tooltip_text(Some(tr("Remove")));
        remove.add_css_class("flat");
        row.add_suffix(&remove);
        lg.add(&row);
        let pc = p.clone();
        remove.connect_clicked(move |_| {
            let (mut launchers, apps) = pc.dock();
            if i < launchers.len() {
                launchers.remove(i);
            }
            pc.commit_dock(launchers, apps);
            rebuild(&pc, "dock");
        });
    }
    let add = adw::EntryRow::builder()
        .title(tr("Add a launcher (command)"))
        .show_apply_button(true)
        .build();
    lg.add(&add);
    page.add(&lg);
    let pc = p.clone();
    add.connect_apply(move |row| {
        let command = split_command(&row.text());
        if command.is_empty() {
            return;
        }
        let (mut launchers, apps) = pc.dock();
        launchers.push(Launcher {
            app_id: None,
            command,
            icon: None,
            drawer: None,
        });
        pc.commit_dock(launchers, apps);
        rebuild(&pc, "dock");
    });

    // Dock-apps.
    let dg = group(
        tr("Dock-apps"),
        Some(tr(
            "Small applications in the dock tiles; additions, removals and moves apply at once. In the dock itself: Alt + drag a dock-app to move it.",
        )),
    );
    let own = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let runnable: Vec<bool> = dockapps
        .iter()
        .map(|d| {
            let program = d.first().map(String::as_str).unwrap_or_default();
            waystep_config::dockapps::runnable(program, own.as_deref())
        })
        .collect();
    for (i, d) in dockapps.iter().enumerate() {
        let row = adw::ActionRow::builder().title(d.join(" ")).build();
        // Its live tile, as in the dock (an icon if it cannot start).
        let thumbnail = dock_thumbnail(runnable[i]);
        row.add_prefix(&thumbnail);
        // An entry the compositor cannot start (typo, program removed,
        // `waystep-clock.d` build file) stays an empty slot: say so, so
        // that it gets removed.
        thumbnails.push((thumbnail, Shown::Entry(i)));
        if !runnable[i] {
            row.set_subtitle(tr("Not installed: this dock-app cannot start"));
            row.add_css_class("error");
        }
        reorder_controls(p, &row, DockList::DockApps, i, dockapps.len());
        let remove = gtk::Button::from_icon_name("user-trash-symbolic");
        remove.set_valign(gtk::Align::Center);
        remove.set_tooltip_text(Some(tr("Remove")));
        remove.add_css_class("flat");
        row.add_suffix(&remove);
        dg.add(&row);
        let pc = p.clone();
        remove.connect_clicked(move |_| {
            let (launchers, mut apps) = pc.dock();
            if i < apps.len() {
                apps.remove(i);
            }
            pc.commit_dock(launchers, apps);
            rebuild(&pc, "dock");
        });
    }
    dock_thumbnails(p, thumbnails, Previews::default());
    // Installed dock-apps, with their description and an "in the dock"
    // switch, in a dialog of their own (`dockapp_gallery`).
    let gallery = adw::ActionRow::builder()
        .title(tr("Installed dock-apps"))
        .activatable(true)
        .build();
    gallery.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    dg.add(&gallery);
    let pc = p.clone();
    gallery.connect_activated(move |row| dockapp_gallery(&pc, row));
    let other = adw::EntryRow::builder()
        .title(tr("Other dock-app (command, e.g. wmclock)"))
        .show_apply_button(true)
        .build();
    dg.add(&other);
    page.add(&dg);
    let pc = p.clone();
    other.connect_apply(move |row| {
        let command = split_command(&row.text());
        let Some(program) = command.first() else {
            return;
        };
        let own = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        if !waystep_config::dockapps::runnable(program, own.as_deref()) {
            pc.toast(&tr("\"{}\" is not an installed program").replacen("{}", program, 1));
            row.add_css_class("error");
            return;
        }
        row.remove_css_class("error");
        let (launchers, mut apps) = pc.dock();
        apps.push(command);
        pc.commit_dock(launchers, apps);
        rebuild(&pc, "dock");
    });
    scrolled(page)
}

// ── General ───────────────────────────────────────────────────────────────

/// Installed icon themes (system and user): directories containing an
/// `index.theme`, except `default` and `hicolor` (common fallback theme).
fn icon_themes() -> Vec<String> {
    let mut dirs = vec![std::path::PathBuf::from("/usr/share/icons")];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(std::path::PathBuf::from(home).join(".local/share/icons"));
    }
    let mut themes: Vec<String> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| e.path().join("index.theme").exists())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n != "default" && n != "hicolor")
        .collect();
    themes.sort();
    themes.dedup();
    themes
}

/// French label of a configuration action, for hot corners and the list
/// of shortcuts.
///
/// `use Action::*` imports the variants so they can be written without a
/// prefix. The `match` covers every variant, with no `_` arm: if an action
/// is added to `waystep-config`, compilation fails here until it has a
/// label.
fn describe_action(a: &waystep_config::Action) -> String {
    use waystep_config::Action::*;
    match a {
        Terminal => tr("Open a terminal").into(),
        Spawn(cmd) => tr("Launch \"{}\"").replacen("{}", &cmd.join(" "), 1),
        Close => tr("Close the window").into(),
        Quit => tr("Exit Waystep").into(),
        Maximize => tr("Maximize / restore").into(),
        MaximizeVertical => tr("Maximize vertically / restore").into(),
        MaximizeHorizontal => tr("Maximize horizontally / restore").into(),
        MoveResize => tr("Move / resize with the keyboard").into(),
        Fullscreen => tr("Fullscreen").into(),
        Miniaturize => tr("Miniaturize").into(),
        Workspace(i) => tr("Go to workspace {}").replacen("{}", &(i + 1).to_string(), 1),
        MoveToWorkspace(i) => {
            tr("Send the window to workspace {}").replacen("{}", &(i + 1).to_string(), 1)
        }
        WorkspaceNext => tr("Next workspace").into(),
        WorkspacePrevious => tr("Previous workspace").into(),
        Snap(zone) => tr("Snap the window: {}").replacen(
            "{}",
            match zone {
                waystep_config::SnapZone::Left => tr("left half"),
                waystep_config::SnapZone::Right => tr("right half"),
                waystep_config::SnapZone::Top => tr("top half"),
                waystep_config::SnapZone::Bottom => tr("bottom half"),
                waystep_config::SnapZone::TopLeft => tr("top-left quarter"),
                waystep_config::SnapZone::TopRight => tr("top-right quarter"),
                waystep_config::SnapZone::BottomLeft => tr("bottom-left quarter"),
                waystep_config::SnapZone::BottomRight => tr("bottom-right quarter"),
            },
            1,
        ),
        Restore => tr("Give the window its free size back").into(),
        FocusNext => tr("Next window (switcher)").into(),
        KeepOnTop => tr("Window always on top").into(),
        KeepAtBottom => tr("Window always at the bottom").into(),
        Omnipresent => tr("Window on all workspaces").into(),
        FocusPrevious => tr("Previous window (switcher)").into(),
        Suspend => tr("Suspend the computer").into(),
        Hibernate => tr("Hibernate the computer").into(),
        Reboot => tr("Reboot the computer").into(),
        PowerOff => tr("Shut down the computer").into(),
    }
}

/// "General" page: terminal, dock icon theme, XWayland, list of keyboard
/// shortcuts (read-only) and access to the configuration file.
fn general_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let config = p.config();

    // Applications: terminal (validated by the field's button), icon theme
    // ("Automatic" removes the setting), XWayland. XWayland is the X11
    // server started by the compositor for legacy X11 applications; it only
    // starts when the session opens.
    let g = group(tr("Applications"), None);
    // Empty: the first installed terminal (`Config::terminal_command`),
    // named in the field's title.
    let detected = config.terminal_command().command.join(" ");
    let terminal = adw::EntryRow::builder()
        .title(format!(
            "{} ({}: {detected})",
            tr("Terminal"),
            tr("automatic")
        ))
        .text(config.terminal.join(" "))
        .show_apply_button(true)
        .build();
    g.add(&terminal);
    let pc = p.clone();
    terminal.connect_apply(move |row| {
        let cmd = split_command(&row.text());
        if cmd.is_empty() {
            pc.commit(|e| {
                e.remove("terminal", None);
                Ok(())
            });
        } else {
            pc.commit(|e| e.set_strings("terminal", &cmd));
        }
    });
    let themes = icon_themes();
    if !themes.is_empty() {
        let mut items = vec![tr("Automatic").to_owned()];
        items.extend(themes.iter().cloned());
        let current = config
            .icon_theme
            .as_ref()
            .and_then(|t| themes.iter().position(|x| x == t))
            .map_or(0, |i| i + 1);
        let row = combo(tr("Dock icon theme"), &items, current);
        g.add(&row);
        let pc = p.clone();
        row.connect_selected_notify(move |row| {
            match (row.selected() as usize)
                .checked_sub(1)
                .and_then(|i| themes.get(i))
            {
                Some(t) => pc.commit(|e| e.set_strings("icon-theme", std::slice::from_ref(t))),
                None => pc.commit(|e| {
                    e.remove("icon-theme", None);
                    Ok(())
                }),
            };
        });
    }
    let xwayland = adw::SwitchRow::builder()
        .title(tr("X11 applications (XWayland)"))
        .subtitle(tr(
            "And original Window Maker dock-apps. Taken into account at the next start.",
        ))
        .active(config.xwayland)
        .build();
    g.add(&xwayland);
    let pc = p.clone();
    xwayland.connect_active_notify(move |row| {
        let on = row.is_active();
        pc.commit(|e| e.set_bool("xwayland", on));
    });
    page.add(&g);

    // Shortcuts: display only, the key combination is rebuilt from the
    // modifiers (`+=` appends to a `String`).
    let bg = group(
        tr("Keyboard shortcuts"),
        Some(tr(
            "To be changed in the configuration file (binds section).",
        )),
    );
    for b in &config.binds {
        let mut combo = String::new();
        for (on, name) in [
            (b.mods.logo, "Super+"),
            (b.mods.ctrl, "Ctrl+"),
            (b.mods.alt, "Alt+"),
            (b.mods.shift, tr("Shift+")),
        ] {
            if on {
                combo += name;
            }
        }
        combo += &b.key;
        let row = adw::ActionRow::builder()
            .title(describe_action(&b.action))
            .build();
        let label = gtk::Label::new(Some(&combo));
        label.add_css_class("dim-label");
        row.add_suffix(&label);
        bg.add(&row);
    }
    page.add(&bg);

    // Configuration file: opened with the default associated application
    // (through GIO, GLib's system layer). The path is copied
    // (`to_path_buf`) to be moved into the closure: no borrow of the editor
    // is kept beyond this line.
    let fg = group(tr("Configuration file"), None);
    let path = p.editor.borrow().path().to_path_buf();
    let row = adw::ActionRow::builder()
        .title(path.display().to_string())
        .build();
    let open = gtk::Button::with_label(tr("Open"));
    open.set_valign(gtk::Align::Center);
    row.add_suffix(&open);
    fg.add(&row);
    page.add(&fg);
    let pc = p.clone();
    open.connect_clicked(move |_| {
        let file = gio::File::for_path(&path);
        if let Err(err) =
            gio::AppInfo::launch_default_for_uri(&file.uri(), None::<&gio::AppLaunchContext>)
        {
            pc.toast(&tr("Cannot open: {err}").replace("{err}", &err.to_string()));
        }
    });
    scrolled(page)
}

/// Tests of the parts of this module that need no graphical interface.
#[cfg(test)]
mod tests {
    use super::*;

    /// Dock-app tiles come after the logo, the Clip and the launchers;
    /// a dock-app that cannot start has no tile and shifts none.
    #[test]
    fn dock_app_tiles_skip_those_that_cannot_start() {
        let (ranks, tiles) = dock_tiles(3, &[true, false, true]);
        assert_eq!(ranks, [Some(5), None, Some(6)]);
        assert_eq!(tiles, 7);
        assert_eq!(dock_tiles(0, &[]), (vec![], 2));
    }

    /// Command splitting: simple words, double and single quotes keeping
    /// spaces, empty argument `""` kept, empty input.
    #[test]
    fn command_splitting() {
        assert_eq!(split_command("foot -e htop"), ["foot", "-e", "htop"]);
        assert_eq!(
            split_command(r#"sh -c "echo a b" 'x y'"#),
            ["sh", "-c", "echo a b", "x y"]
        );
        assert_eq!(split_command(r#"prog """#), ["prog", ""]);
        assert!(split_command("   ").is_empty());
    }
}
