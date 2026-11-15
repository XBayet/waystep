// SPDX-License-Identifier: GPL-3.0-or-later
//! Fenêtre des préférences (GTK 4 / libadwaita). Chaque changement est
//! enregistré dans waystep.kdl puis appliqué aussitôt par la session ; les
//! écrans s'appliquent sur demande, avec retour automatique faute de
//! confirmation.
//!
//! Place dans l'ensemble : ce module est appelé par `main.rs` quand l'outil
//! est lancé sans argument. Il construit une fenêtre à barre latérale dont
//! chaque page correspond à un thème de réglages (écrans, clavier, langue,
//! imprimantes, fenêtres, dock, général). Les données viennent de la
//! bibliothèque du crate (`outputs`, `xkb`, `locales`, `printers`,
//! `session`) et l'écriture du fichier KDL passe par `ConfigEditor`
//! (crate `waystep-config`), comme pour la ligne de commande (`cli.rs`).
//! Le contenu du dock est enregistré à part, dans `state.kdl`.
//!
//! # Le modèle des signaux GTK
//!
//! GTK est une bibliothèque *événementielle* : après la construction de la
//! fenêtre, le programme ne déroule plus de code de façon linéaire. Il
//! rend la main à la boucle principale de GLib (lancée par `app.run…`),
//! qui attend les actions de l'utilisateur et appelle les fonctions qu'on
//! lui a confiées. Chaque widget émet des *signaux* : `clicked` pour un
//! bouton, `apply` pour un champ de saisie validé, `notify::selected` quand
//! la sélection d'une liste déroulante change, `notify::active` pour un
//! interrupteur, `notify::value` pour un champ numérique. Les méthodes
//! `connect_clicked`, `connect_selected_notify`, etc. branchent une
//! fermeture (closure) sur un signal ; GTK l'appelle à chaque émission, en
//! lui passant le widget concerné.
//!
//! Conséquences visibles dans ce fichier :
//! - les fermetures sont exécutées *plus tard*, après la fin de la fonction
//!   qui les a créées. Elles ne peuvent donc pas emprunter des variables
//!   locales de cette fonction : elles doivent posséder ce qu'elles
//!   utilisent, d'où le mot-clé `move` (la fermeture prend possession des
//!   variables capturées) et la contrainte `'static` imposée par GTK ;
//! - un signal `notify::…` est émis aussi quand le *programme* change la
//!   valeur. Les pages fixent donc la valeur initiale de chaque widget
//!   *avant* de brancher le signal, sinon chaque ouverture de page
//!   réécrirait la configuration ;
//! - tout s'exécute sur un seul thread, le thread principal de GTK.
//!
//! # Partage d'état avec `Rc`
//!
//! Plusieurs fermetures ont besoin du même état (l'éditeur de
//! configuration, la zone des notifications). Comme chacune doit le
//! *posséder*, on ne peut pas le leur prêter par `&`. La solution est
//! `Rc<T>` (« reference counted ») : un pointeur vers une valeur unique, que
//! l'on peut cloner à volonté. `Rc::clone` (ou `p.clone()` sur un `Rc`)
//! ne copie pas la valeur : il ajoute un propriétaire et incrémente un
//! compteur ; la valeur est libérée quand le dernier `Rc` disparaît. D'où
//! le motif omniprésent :
//!
//! ```text
//! let pc = p.clone();                         // un propriétaire de plus
//! bouton.connect_clicked(move |_| pc.toast("…")); // la fermeture le possède
//! ```
//!
//! Un `Rc` ne donne qu'un accès en lecture (`&T`). Pour modifier une
//! valeur partagée, on l'enveloppe dans `RefCell<T>` : `borrow()` donne un
//! accès en lecture, `borrow_mut()` un accès en écriture, et la règle
//! « un seul écrivain ou plusieurs lecteurs » est vérifiée à l'exécution
//! (panique en cas de violation) au lieu de la compilation. `Cell<T>` est
//! la variante pour les petites valeurs copiables (`get`/`set`, sans
//! emprunt). `Rc` et `RefCell` ne sont pas utilisables entre threads
//! (contrairement à `Arc`/`Mutex`), ce qui convient à GTK, monothread.
//!
//! Les widgets GTK eux-mêmes sont déjà des pointeurs à compteur de
//! références (objets GObject) : `widget.clone()` ajoute une référence au
//! même widget, il n'en crée pas un second.
//!
//! Autres notions Rust rencontrées : traits et `use adw::prelude::*`
//! (importe les traits qui donnent leurs méthodes aux widgets), `upcast` /
//! `downcast` (conversion entre types de widgets dans la hiérarchie
//! GObject), pointeurs de fonction (`fn(&Rc<Prefs>) -> gtk::Widget`),
//! `impl FnOnce` en paramètre, `let … else`, motifs de `match` sur des
//! couples, tests unitaires.

use std::{cell::RefCell, rc::Rc};

// Le prélude de libadwaita importe d'un coup les traits d'extension de GTK
// et d'Adwaita : en Rust, une méthode définie par un trait n'est appelable
// que si ce trait est en portée.
use adw::prelude::*;
use gtk::{gio, glib};
use waystep_config::{
    Config, ConfigEditor, ConfigError, Keyboard, Language, Launcher, OutputConfig, OutputMode,
    OutputTransform, Placement,
};
use waystep_prefs::{locales, outputs, printers, session, xkb};

/// Identifiant d'application GTK (forme de nom de domaine inversé). Il sert
/// notamment à n'avoir qu'une instance : relancer l'outil réactive la
/// fenêtre existante.
const APP_ID: &str = "org.waystep.Prefs";

/// État partagé par toutes les pages et tous les gestionnaires de signaux,
/// toujours manipulé à travers un `Rc<Prefs>`.
///
/// `editor` est dans un `RefCell` parce qu'il est modifié (relu, édité,
/// enregistré) depuis des fermetures qui n'en ont qu'un accès partagé ;
/// `window` aussi, parce que la fenêtre n'existe qu'après la construction
/// des pages. `toasts` (zone des notifications brèves) et `stack` (pile
/// des pages) ne changent jamais : un champ simple suffit, leurs méthodes
/// GTK prenant `&self`.
struct Prefs {
    editor: RefCell<ConfigEditor>,
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    window: RefCell<Option<adw::ApplicationWindow>>,
}

impl Prefs {
    /// Configuration actuelle, vue typée ; la configuration par défaut si
    /// le document ne s'analyse pas. `borrow()` emprunte l'éditeur en
    /// lecture le temps de l'appel.
    fn config(&self) -> Config {
        self.editor
            .borrow()
            .config()
            .unwrap_or_else(|_| Config::default())
    }

    /// `state.kdl` de la session, à côté de la configuration.
    fn state_path(&self) -> std::path::PathBuf {
        waystep_config::State::path_for(self.editor.borrow().path())
    }

    /// Contenu du dock en usage : celui de `state.kdl`, qui prime, sinon
    /// celui de la configuration.
    fn dock(&self) -> (Vec<Launcher>, Vec<Vec<String>>) {
        let config = self.config();
        let state = waystep_config::State::load(&self.state_path()).unwrap_or_default();
        (
            state.launchers(&config).to_vec(),
            state.dockapps(&config).to_vec(),
        )
    }

    /// Enregistre le dock dans `state.kdl` et le fait appliquer.
    fn commit_dock(&self, launchers: Vec<Launcher>, dockapps: Vec<Vec<String>>) {
        let path = self.state_path();
        let mut state = waystep_config::State::load(&path).unwrap_or_default();
        state.dock = Some(launchers);
        state.dockapps = Some(dockapps);
        if let Err(err) = state.save(&path) {
            self.toast(&format!("Dock non enregistré : {err}"));
            return;
        }
        if let Err(err) = session::reload() {
            self.toast(&format!(
                "Enregistré ; sera appliqué au prochain démarrage ({err})"
            ));
        }
    }

    /// Affiche une notification brève en bas de la fenêtre.
    fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }

    /// Applique une modification au fichier (relu juste avant : une édition
    /// faite à la main entre-temps n'est pas écrasée), l'enregistre et la fait
    /// relire par la session. Rend `true` si elle est enregistrée.
    ///
    /// `change` est une fermeture fournie par l'appelant (`|e| e.set_…(…)`).
    /// `impl FnOnce(…)` accepte toute fermeture appelable une fois avec
    /// l'éditeur en écriture. C'est le point de passage de presque tous les
    /// gestionnaires de signaux de ce fichier.
    fn commit(&self, change: impl FnOnce(&mut ConfigEditor) -> Result<(), ConfigError>) -> bool {
        // Étape 1 : emprunt en écriture de l'éditeur et relecture du fichier.
        // `*editor = fresh` remplace la valeur empruntée.
        let mut editor = self.editor.borrow_mut();
        if let Ok(fresh) = ConfigEditor::open(editor.path()) {
            *editor = fresh;
        }
        // Étape 2 : modification puis enregistrement ; `and_then` n'appelle
        // `save` que si la modification a réussi.
        let result = change(&mut editor).and_then(|()| editor.save());
        if let Err(err) = result {
            // Annule la modification refusée.
            if let Ok(fresh) = ConfigEditor::open(editor.path()) {
                *editor = fresh;
            }
            // `drop` rend l'emprunt avant de continuer : le `RefCell` doit être
            // libre si un autre code y accède pendant la suite.
            drop(editor);
            self.toast(&format!("Réglage refusé : {err}"));
            return false;
        }
        drop(editor);
        // Étape 3 : rechargement par la session ; son échec n'annule rien.
        if let Err(err) = session::reload() {
            self.toast(&format!(
                "Enregistré ; sera appliqué au prochain démarrage ({err})"
            ));
        }
        true
    }
}

/// Lance l'application ; rend le code de sortie de GTK.
///
/// `connect_activate(build)` branche la fonction `build` sur le signal
/// `activate`, émis quand l'application démarre (ou est relancée). `run…`
/// démarre la boucle principale et ne rend la main qu'à la fermeture. On
/// passe une liste d'arguments vide pour que GTK n'interprète pas ceux du
/// processus (de toute façon absents ici, voir `main.rs`).
pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    app.run_with_args::<&str>(&[])
}

/// Fonction qui construit une page. `fn(…) -> …` est un pointeur de
/// fonction : une fonction nommée ordinaire (sans capture), rangée dans une
/// table pour pouvoir reconstruire une page d'après son nom.
type PageBuilder = fn(&Rc<Prefs>) -> gtk::Widget;

/// Pages de la fenêtre, dans l'ordre de la barre latérale : nom interne,
/// titre affiché, constructeur.
const PAGES: [(&str, &str, PageBuilder); 7] = [
    ("screens", "Écrans", screens_page),
    ("keyboard", "Clavier", keyboard_page),
    ("language", "Langue et région", language_page),
    ("printers", "Imprimantes", printers_page),
    ("windows", "Fenêtres et bureaux", windows_page),
    ("dock", "Dock", dock_page),
    ("general", "Général", general_page),
];

/// Construit la fenêtre (gestionnaire du signal `activate`).
fn build(app: &adw::Application) {
    // Étape 1 : ouvrir la configuration de la session. Si elle est
    // illisible, on part d'une configuration par défaut associée à un
    // chemin inexistant, pour que la fenêtre s'ouvre quand même.
    let path = session::config_path().unwrap_or_else(|| "waystep.kdl".into());
    let editor = match ConfigEditor::open(&path) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("configuration illisible ({}) : {err}", path.display());
            match ConfigEditor::open(std::path::Path::new("/nonexistent/waystep.kdl")) {
                Ok(e) => e,
                Err(_) => return,
            }
        }
    };
    // Étape 2 : la pile des pages et l'état partagé. Le `Stack` est cloné
    // (nouvelle référence au même widget) pour être gardé dans `Prefs`.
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
    // Chaque page vit dans une boîte stable : la reconstruire remplace le
    // contenu de la boîte, jamais l'enfant du Stack (GTK 4.14 plante en
    // retirant une page suivie par la barre latérale).
    for (name, title, builder) in PAGES {
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        holder.set_vexpand(true);
        holder.append(&builder(&prefs));
        stack.add_titled(&holder, Some(name), title);
    }
    // Étape 3 : assemblage : barre latérale, séparateur et pages, dans la
    // zone des notifications, sous une barre d'en-tête.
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
        .title("Préférences de Waystep")
        .default_width(900)
        .default_height(640)
        .content(&view)
        .build();
    // Étape 4 : la fenêtre est mémorisée (les dialogues s'y rattachent),
    // puis affichée.
    *prefs.window.borrow_mut() = Some(window.clone());
    window.present();
}

/// Reconstruit une page (après un ajout ou un retrait dans une liste).
///
/// On retrouve la boîte de la page par son nom dans le `Stack`, puis on la
/// vide et on y place une page neuve, relue depuis la configuration.
/// `downcast::<gtk::Box>()` convertit le `gtk::Widget` générique renvoyé
/// par `child_by_name` en son type réel ; il échoue si ce n'en est pas un.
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

/// Modèle de liste GTK construit à partir de chaînes (pour les listes
/// déroulantes).
fn string_list(items: &[String]) -> gtk::StringList {
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    gtk::StringList::new(&refs)
}

/// Ligne à liste déroulante, avec recherche au-delà de 12 éléments.
/// L'indice `selected` est borné au dernier élément.
fn combo(title: &str, items: &[String], selected: usize) -> adw::ComboRow {
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&string_list(items))
        .enable_search(items.len() > 12)
        .build();
    row.set_selected(selected.min(items.len().saturating_sub(1)) as u32);
    row
}

/// Ligne de saisie numérique bornée, avec pas et nombre de décimales.
fn spin(title: &str, min: f64, max: f64, step: f64, value: f64, digits: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_title(title);
    row.set_digits(digits);
    row.set_value(value);
    row
}

/// Groupe de lignes titré, avec description facultative.
fn group(title: &str, description: Option<&str>) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    if let Some(d) = description {
        g.set_description(Some(d));
    }
    g
}

/// Finalise une page : extensible en hauteur (elle défile d'elle-même),
/// et convertie en `gtk::Widget` générique (`upcast`), le type attendu par
/// la table [`PAGES`].
fn scrolled(page: adw::PreferencesPage) -> gtk::Widget {
    page.set_vexpand(true);
    page.upcast()
}

// ── Écrans ────────────────────────────────────────────────────────────────

const ROTATIONS: [(&str, outputs::Transform); 4] = [
    ("Paysage", outputs::Transform::Normal),
    ("Portrait (90°)", outputs::Transform::_90),
    ("Paysage retourné (180°)", outputs::Transform::_180),
    ("Portrait (270°)", outputs::Transform::_270),
];

struct ScreenRows {
    head: outputs::Head,
    mode: adw::ComboRow,
    rotation: adw::ComboRow,
    scale: adw::SpinRow,
    x: adw::SpinRow,
    y: adw::SpinRow,
}

impl ScreenRows {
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

fn screens_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let heads = match outputs::list() {
        Ok(h) => h,
        Err(err) => {
            let g = group(
                "Écrans",
                Some(&format!("Impossible de lire les écrans : {err}")),
            );
            page.add(&g);
            return scrolled(page);
        }
    };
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
                            format!("{} (recommandée)", m.label())
                        } else {
                            m.label()
                        }
                    })
                    .collect();
                let current = head
                    .current
                    .and_then(|c| head.modes.iter().position(|m| *m == c))
                    .unwrap_or(0);
                let mode = combo("Résolution", &labels, current);
                let rot_labels: Vec<String> = ROTATIONS.iter().map(|r| r.0.to_owned()).collect();
                let rot_now = ROTATIONS
                    .iter()
                    .position(|r| r.1 == head.transform)
                    .unwrap_or(0);
                let rotation = combo("Orientation", &rot_labels, rot_now);
                // Mêmes bornes que la configuration (1 à 4).
                let scale = spin("Échelle", 1.0, 4.0, 0.25, head.scale, 2);
                let x = spin(
                    "Position horizontale",
                    -16384.0,
                    16384.0,
                    1.0,
                    head.position.0 as f64,
                    0,
                );
                let y = spin(
                    "Position verticale",
                    -16384.0,
                    16384.0,
                    1.0,
                    head.position.1 as f64,
                    0,
                );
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

    let actions = group(
        "",
        Some("Les réglages s'appliquent tout de suite ; sans confirmation dans les 15 secondes, les précédents reviennent."),
    );
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_halign(gtk::Align::End);
    let refresh = gtk::Button::with_label("Actualiser");
    let apply = gtk::Button::with_label("Appliquer");
    apply.add_css_class("suggested-action");
    buttons.append(&refresh);
    buttons.append(&apply);
    actions.add(&buttons);
    page.add(&actions);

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

/// « Garder ces réglages ? » — retour automatique au bout de 15 s.
fn confirm_screens(p: &Rc<Prefs>, wanted: Vec<outputs::Setting>, previous: Vec<outputs::Setting>) {
    let dialog = adw::AlertDialog::new(
        Some("Garder ces réglages d'écran ?"),
        Some("Retour aux réglages précédents dans 15 secondes."),
    );
    dialog.add_responses(&[("revert", "Revenir"), ("keep", "Garder")]);
    dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("revert"));
    dialog.set_close_response("revert");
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
                // Comme un clic sur « Revenir ».
                dialog.set_close_response("revert");
                dialog.close();
                return glib::ControlFlow::Break;
            }
            dialog.set_body(&format!(
                "Retour aux réglages précédents dans {left} secondes."
            ));
            glib::ControlFlow::Continue
        });
    }
    let pc = p.clone();
    dialog.connect_response(None, move |_, response| {
        decided.set(true);
        // Hors du signal du dialogue : la page des écrans est reconstruite.
        let (pc, wanted, previous, keep) = (
            pc.clone(),
            wanted.clone(),
            previous.clone(),
            response == "keep",
        );
        glib::idle_add_local_once(move || {
            if keep {
                let saved = pc.commit(|e| {
                    for s in &wanted {
                        let current = e.config().ok().and_then(|c| c.output(&s.name).cloned());
                        e.set_output(&output_config(s, current))?;
                    }
                    Ok(())
                });
                if saved {
                    pc.toast("Réglages d'écran enregistrés");
                }
            } else {
                match outputs::apply(&previous) {
                    Ok(()) => pc.toast("Réglages précédents rétablis"),
                    Err(err) => pc.toast(&format!("Retour impossible : {err}")),
                }
            }
            rebuild(&pc, "screens");
        });
    });
    if let Some(w) = p.window.borrow().as_ref() {
        dialog.present(Some(w));
    }
}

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

// ── Clavier ───────────────────────────────────────────────────────────────

const OPTION_GROUPS: [(&str, &str); 3] = [
    ("grp", "Changer de disposition"),
    ("compose", "Touche Compose"),
    ("caps", "Verrouillage majuscules"),
];

fn keyboard_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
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

    let layout_labels: Vec<String> = reg.layouts.iter().map(|l| l.description.clone()).collect();
    let index_of = |name: &str| reg.layouts.iter().position(|l| l.name == name);

    let g = group("Disposition", None);
    let main = combo(
        "Disposition principale",
        &layout_labels,
        index_of(layouts.first().copied().unwrap_or("us"))
            .or_else(|| index_of("us"))
            .unwrap_or(0),
    );
    let variant = adw::ComboRow::builder().title("Variante").build();
    let mut second_labels = vec!["Aucune".to_owned()];
    second_labels.extend(layout_labels.iter().cloned());
    let second = combo(
        "Disposition secondaire",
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

    let fill_variants = {
        let reg = reg.clone();
        let variant = variant.clone();
        move |layout_index: usize, chosen: &str| {
            let mut labels = vec!["Par défaut".to_owned()];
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

    let og = group("Options", None);
    let mut option_rows = Vec::new();
    for (grp, title) in OPTION_GROUPS {
        let prefix = format!("{grp}:");
        let choices: Vec<&xkb::XkbOption> = reg
            .options
            .iter()
            .filter(|o| o.name.starts_with(&prefix))
            .collect();
        let mut labels = vec!["Aucune".to_owned()];
        labels.extend(choices.iter().map(|o| o.description.clone()));
        let names: Vec<String> = choices.iter().map(|o| o.name.clone()).collect();
        let current = names
            .iter()
            .position(|n| options.contains(n))
            .map_or(0, |i| i + 1);
        let row = combo(title, &labels, current);
        og.add(&row);
        option_rows.push((row, names));
    }
    page.add(&og);

    let rg = group("Répétition", None);
    let delay = spin(
        "Délai avant répétition (ms)",
        100.0,
        2000.0,
        50.0,
        kb.repeat_delay as f64,
        0,
    );
    let rate = spin(
        "Répétitions par seconde",
        1.0,
        100.0,
        1.0,
        kb.repeat_rate as f64,
        0,
    );
    rg.add(&delay);
    rg.add(&rate);
    let test = adw::EntryRow::builder()
        .title("Essayer le clavier ici")
        .build();
    rg.add(&test);
    page.add(&rg);

    // Options d'autres groupes, conservées telles quelles.
    let other_options: Vec<String> = options
        .iter()
        .filter(|o| {
            !OPTION_GROUPS
                .iter()
                .any(|(g, _)| o.starts_with(&format!("{g}:")))
        })
        .cloned()
        .collect();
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

// ── Langue et région ──────────────────────────────────────────────────────

const FORMATS: [(&str, &str); 5] = [
    ("time", "Dates et heures"),
    ("numeric", "Nombres"),
    ("monetary", "Monnaie"),
    ("paper", "Format de papier"),
    ("measurement", "Unités de mesure"),
];

fn language_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let config = p.config();
    let available = Rc::new(locales::available());

    let g = group("Waystep", None);
    let ui = combo(
        "Langue de Waystep",
        &[
            "Automatique (d'après la langue des applications)".into(),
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

    let desc = if available.is_empty() {
        "Aucune locale UTF-8 n'est installée (voir locale-gen ou le paquet de langues de la distribution)."
    } else {
        "S'applique aux applications lancées après le changement."
    };
    let lg = group("Applications", Some(desc));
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
    let lang = row_for("Langue", "Celle du système", "lang");
    lg.add(&lang);
    let formats = adw::ExpanderRow::builder()
        .title("Formats")
        .subtitle("Dates, nombres, monnaie, papier, unités")
        .build();
    let mut rows = vec![("lang", lang)];
    for (key, title) in FORMATS {
        let r = row_for(title, "Comme la langue", key);
        formats.add_row(&r);
        rows.push((key, r));
    }
    lg.add(&formats);
    page.add(&lg);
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

// ── Imprimantes ───────────────────────────────────────────────────────────

fn printers_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let manage = gtk::Button::with_label("Gérer les imprimantes…");
    let pm = p.clone();
    manage.connect_clicked(move |_| match printers::open_manager() {
        Ok(tool) => pm.toast(&format!("Ouverture de {tool}")),
        Err(err) => pm.toast(&err),
    });
    if !printers::available() {
        let g = group(
            "Imprimantes",
            Some("Le service d'impression CUPS n'est pas installé ou pas démarré. Installez « cups » et activez le service cups, puis revenez ici."),
        );
        g.set_header_suffix(Some(&manage));
        page.add(&g);
        return scrolled(page);
    }
    let list = printers::list();
    let g = group(
        "Imprimantes",
        Some(if list.is_empty() {
            "Aucune imprimante. « Gérer les imprimantes… » ouvre l'outil du système pour en ajouter."
        } else {
            "L'imprimante par défaut choisie ici vaut pour votre compte (lpoptions). Ajout et réglages : outil du système."
        }),
    );
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some("Actualiser"));
    actions.append(&refresh);
    actions.append(&manage);
    g.set_header_suffix(Some(&actions));
    let pr = p.clone();
    refresh.connect_clicked(move |_| rebuild(&pr, "printers"));
    let mut first: Option<gtk::CheckButton> = None;
    for printer in list {
        let row = adw::ActionRow::builder()
            .title(&printer.name)
            .subtitle(&printer.status)
            .build();
        let check = gtk::CheckButton::builder()
            .tooltip_text("Imprimante par défaut")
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
                    Ok(()) => pc.toast(&format!("{name} est l'imprimante par défaut")),
                    Err(err) => pc.toast(&err),
                }
            }
        });
        g.add(&row);
    }
    page.add(&g);
    scrolled(page)
}

// ── Fenêtres et bureaux ───────────────────────────────────────────────────

fn windows_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let config = p.config();
    let g = group("Apparence", None);
    let themes = waystep_config::THEMES;
    let theme = combo(
        "Thème",
        &themes
            .iter()
            .map(|(_, l)| (*l).to_owned())
            .collect::<Vec<_>>(),
        themes
            .iter()
            .position(|(n, _)| *n == config.theme)
            .unwrap_or(0),
    );
    theme.set_subtitle(
        "Appliqué aussitôt ; les thèmes de distribution montrent son logo s'il est installé.",
    );
    g.add(&theme);
    page.add(&g);
    let pc = p.clone();
    theme.connect_selected_notify(move |row| {
        let t = themes
            .get(row.selected() as usize)
            .map_or("next", |(n, _)| *n);
        pc.commit(|e| e.set_strings("theme", &[t.into()]));
    });

    let g = group("Nouvelles fenêtres", None);
    let placement = combo(
        "Placement",
        &[
            "Première place libre".into(),
            "En cascade".into(),
            "Au centre".into(),
        ],
        match config.placement {
            Placement::Smart => 0,
            Placement::Cascade => 1,
            Placement::Center => 2,
        },
    );
    g.add(&placement);
    let snapping = adw::SwitchRow::builder()
        .title("Ancrage aux bords de l'écran")
        .subtitle("Lâchée contre un bord, une fenêtre occupe la moitié de l'écran ; dans un coin, le quart ; en haut, tout l'écran.")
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

    let wg = group(
        "Bureaux virtuels",
        Some("Un nom par bureau. Les fenêtres d'un bureau retiré passent sur le dernier."),
    );
    let names = adw::EntryRow::builder()
        .title("Noms, séparés par des virgules")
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
            pc.toast("Il faut au moins un bureau");
            return;
        }
        pc.commit(|e| e.set_workspaces(&list));
    });
    scrolled(page)
}

/// Focus, déplacement des fenêtres, bulles, Clip.
fn focus_group(p: &Rc<Prefs>, page: &adw::PreferencesPage, config: &waystep_config::Config) {
    let g = group("Focus et déplacement", None);
    let focus = combo(
        "Focus",
        &["Au clic".into(), "Au survol".into()],
        (config.focus_mode == waystep_config::FocusMode::Sloppy) as usize,
    );
    g.add(&focus);
    let raise = spin(
        "Premier plan au survol après (ms)",
        0.0,
        10_000.0,
        50.0,
        config.raise_delay as f64,
        0,
    );
    raise.set_subtitle("0 : la fenêtre survolée prend le focus sans passer devant.");
    g.add(&raise);
    let resistance = spin(
        "Attraction des bords (pt)",
        0.0,
        64.0,
        1.0,
        config.edge_resistance as f64,
        0,
    );
    resistance
        .set_subtitle("Une fenêtre déplacée se colle aux bords de l'écran et des autres fenêtres.");
    g.add(&resistance);
    let push = spin(
        "Changer de bureau en poussant une fenêtre au bord (ms)",
        0.0,
        5_000.0,
        50.0,
        config.edge_workspace_delay as f64,
        0,
    );
    push.set_subtitle("Délai contre le bord gauche ou droit ; 0 : jamais.");
    g.add(&push);
    let balloons = adw::SwitchRow::builder()
        .title("Bulles d'aide")
        .subtitle("Nom des icônes du dock et titres tronqués, au survol.")
        .active(config.balloons)
        .build();
    g.add(&balloons);
    let attract = adw::SwitchRow::builder()
        .title("Le Clip attire les icônes")
        .subtitle("Les applications ouvertes sur un bureau s'affichent à côté de son Clip.")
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
    ] {
        let pc = p.clone();
        row.connect_value_notify(move |r| {
            let v = r.value().round() as i64;
            pc.commit(|e| e.set_int(key, v));
        });
    }
    for (row, key) in [(balloons, "balloons"), (attract, "clip-attract")] {
        let pc = p.clone();
        row.connect_active_notify(move |r| {
            let on = r.is_active();
            pc.commit(|e| e.set_bool(key, on));
        });
    }
}

/// Coins actifs : une action par coin, parmi les plus courantes.
fn hot_corners_group(p: &Rc<Prefs>, page: &adw::PreferencesPage, config: &waystep_config::Config) {
    use waystep_config::{Action, HotCorners};
    let g = group(
        "Coins actifs",
        Some("Le pointeur poussé dans un coin de l'écran déclenche une action."),
    );
    let presets: [(&str, Option<Action>); 6] = [
        ("Aucune action", None),
        ("Bureau suivant", Some(Action::WorkspaceNext)),
        ("Bureau précédent", Some(Action::WorkspacePrevious)),
        ("Fenêtre suivante", Some(Action::FocusNext)),
        ("Ouvrir un terminal", Some(Action::Terminal)),
        ("Miniaturiser la fenêtre", Some(Action::Miniaturize)),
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
        "En haut à gauche",
        "En haut à droite",
        "En bas à gauche",
        "En bas à droite",
    ];
    for (c, title) in titles.into_iter().enumerate() {
        let current = &config.hot_corners.actions[c];
        let mut items: Vec<String> = presets.iter().map(|(l, _)| (*l).to_owned()).collect();
        let selected = match presets.iter().position(|(_, a)| a == current) {
            Some(i) => i,
            None => {
                // Action réglée à la main : affichée, gardée tant qu'on n'en change pas.
                items.push(describe_action(current.as_ref().expect("action présente")));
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
        "Délai (ms)",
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

/// Découpe une commande saisie : espaces, guillemets simples ou doubles.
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

/// Dock-apps de Waystep installées (waystep-clock…).
fn installed_dockapps() -> Vec<String> {
    let mut found: Vec<String> = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .filter_map(|d| std::fs::read_dir(d).ok())
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| {
                    n.starts_with("waystep-")
                        && !matches!(n.as_str(), "waystep-prefs" | "waystep-testclient")
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found.dedup();
    found
}

fn dock_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let (launchers, dockapps) = p.dock();

    let lg = group(
        "Lanceurs",
        Some("Double-clic sur une tuile pour lancer. Dans le dock même : glisser une tuile pour la déplacer, hors du dock pour la retirer, une appicon dessus pour l'ancrer."),
    );
    for (i, l) in launchers.iter().enumerate() {
        let row = adw::ActionRow::builder()
            .title(l.command.join(" "))
            .subtitle(l.icon.clone().unwrap_or_default())
            .build();
        let remove = gtk::Button::from_icon_name("user-trash-symbolic");
        remove.set_valign(gtk::Align::Center);
        remove.set_tooltip_text(Some("Retirer"));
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
        .title("Ajouter un lanceur (commande)")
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

    let dg = group(
        "Dock-apps",
        Some("Petites applications dans les tuiles du dock. Ajouts et retraits prennent effet au prochain démarrage de Waystep."),
    );
    for (i, d) in dockapps.iter().enumerate() {
        let row = adw::ActionRow::builder().title(d.join(" ")).build();
        let remove = gtk::Button::from_icon_name("user-trash-symbolic");
        remove.set_valign(gtk::Align::Center);
        remove.set_tooltip_text(Some("Retirer"));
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
    let installed = installed_dockapps();
    if !installed.is_empty() {
        let mut items = vec!["Ajouter une dock-app…".to_owned()];
        items.extend(installed.iter().cloned());
        let choose = combo("Dock-apps installées", &items, 0);
        dg.add(&choose);
        let pc = p.clone();
        choose.connect_selected_notify(move |row| {
            let Some(name) = (row.selected() as usize)
                .checked_sub(1)
                .and_then(|i| installed.get(i).cloned())
            else {
                return;
            };
            let (launchers, mut apps) = pc.dock();
            apps.push(vec![name]);
            pc.commit_dock(launchers, apps);
            rebuild(&pc, "dock");
        });
    }
    let other = adw::EntryRow::builder()
        .title("Autre dock-app (commande, ex. wmclock)")
        .show_apply_button(true)
        .build();
    dg.add(&other);
    page.add(&dg);
    let pc = p.clone();
    other.connect_apply(move |row| {
        let command = split_command(&row.text());
        if command.is_empty() {
            return;
        }
        let (launchers, mut apps) = pc.dock();
        apps.push(command);
        pc.commit_dock(launchers, apps);
        rebuild(&pc, "dock");
    });
    scrolled(page)
}

// ── Général ───────────────────────────────────────────────────────────────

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

fn describe_action(a: &waystep_config::Action) -> String {
    use waystep_config::Action::*;
    match a {
        Terminal => "Ouvrir un terminal".into(),
        Spawn(cmd) => format!("Lancer « {} »", cmd.join(" ")),
        Close => "Fermer la fenêtre".into(),
        Quit => "Quitter Waystep".into(),
        Maximize => "Maximiser / restaurer".into(),
        Fullscreen => "Plein écran".into(),
        Miniaturize => "Miniaturiser".into(),
        Workspace(i) => format!("Aller au bureau {}", i + 1),
        MoveToWorkspace(i) => format!("Envoyer la fenêtre au bureau {}", i + 1),
        WorkspaceNext => "Bureau suivant".into(),
        WorkspacePrevious => "Bureau précédent".into(),
        Snap(zone) => format!(
            "Ancrer la fenêtre : {}",
            match zone {
                waystep_config::SnapZone::Left => "moitié gauche",
                waystep_config::SnapZone::Right => "moitié droite",
                waystep_config::SnapZone::Top => "moitié haute",
                waystep_config::SnapZone::Bottom => "moitié basse",
                waystep_config::SnapZone::TopLeft => "quart haut gauche",
                waystep_config::SnapZone::TopRight => "quart haut droit",
                waystep_config::SnapZone::BottomLeft => "quart bas gauche",
                waystep_config::SnapZone::BottomRight => "quart bas droit",
            }
        ),
        Restore => "Rendre sa taille libre à la fenêtre".into(),
        FocusNext => "Fenêtre suivante (sélecteur)".into(),
        KeepOnTop => "Fenêtre toujours au-dessus".into(),
        KeepAtBottom => "Fenêtre toujours en dessous".into(),
        Omnipresent => "Fenêtre sur tous les bureaux".into(),
        FocusPrevious => "Fenêtre précédente (sélecteur)".into(),
    }
}

fn general_page(p: &Rc<Prefs>) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let config = p.config();

    let g = group("Applications", None);
    let terminal = adw::EntryRow::builder()
        .title("Terminal")
        .text(config.terminal.join(" "))
        .show_apply_button(true)
        .build();
    g.add(&terminal);
    let pc = p.clone();
    terminal.connect_apply(move |row| {
        let cmd = split_command(&row.text());
        if !cmd.is_empty() {
            pc.commit(|e| e.set_strings("terminal", &cmd));
        }
    });
    let themes = icon_themes();
    if !themes.is_empty() {
        let mut items = vec!["Automatique".to_owned()];
        items.extend(themes.iter().cloned());
        let current = config
            .icon_theme
            .as_ref()
            .and_then(|t| themes.iter().position(|x| x == t))
            .map_or(0, |i| i + 1);
        let row = combo("Thème d'icônes du dock", &items, current);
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
        .title("Applications X11 (XWayland)")
        .subtitle("Et dock-apps Window Maker d'origine. Prise en compte au prochain démarrage.")
        .active(config.xwayland)
        .build();
    g.add(&xwayland);
    let pc = p.clone();
    xwayland.connect_active_notify(move |row| {
        let on = row.is_active();
        pc.commit(|e| e.set_bool("xwayland", on));
    });
    page.add(&g);

    let bg = group(
        "Raccourcis clavier",
        Some("À modifier dans le fichier de configuration (section binds)."),
    );
    for b in &config.binds {
        let mut combo = String::new();
        for (on, name) in [
            (b.mods.logo, "Super+"),
            (b.mods.ctrl, "Ctrl+"),
            (b.mods.alt, "Alt+"),
            (b.mods.shift, "Maj+"),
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

    let fg = group("Fichier de configuration", None);
    let path = p.editor.borrow().path().to_path_buf();
    let row = adw::ActionRow::builder()
        .title(path.display().to_string())
        .build();
    let open = gtk::Button::with_label("Ouvrir");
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
            pc.toast(&format!("Ouverture impossible : {err}"));
        }
    });
    scrolled(page)
}

#[cfg(test)]
mod tests {
    use super::*;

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
