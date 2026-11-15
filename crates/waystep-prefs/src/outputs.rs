// SPDX-License-Identifier: GPL-3.0-or-later
//! Écrans de la session, lus et réglés par `wlr-output-management`
//! (comme wlr-randr) : résolution, rotation, échelle, position.
//!
//! Sous Wayland, un programme ordinaire (un « client ») ne règle pas les
//! écrans lui-même : il le demande au compositeur par un *protocole*,
//! c'est-à-dire un jeu de messages typés échangés sur la socket Wayland.
//! Le protocole `wlr-output-management` décrit chaque écran (« head ») et
//! ses modes, puis permet de soumettre une configuration complète que le
//! compositeur accepte ou refuse en bloc. Ce module en est le côté client,
//! utilisé par la page « Écrans » de `gui.rs` et par `cli.rs`. (La
//! configuration persistante, elle, est écrite dans le fichier KDL par
//! `ConfigEditor::set_output`, ailleurs.)
//!
//! Fonctionnement avec la bibliothèque `wayland-client` :
//! - chaque objet du protocole (gestionnaire, écran, mode, configuration)
//!   est un *proxy* côté client ; les messages du compositeur arrivent
//!   comme des événements sur ces proxys ;
//! - les événements sont accumulés dans une file (`EventQueue`) et
//!   distribués par `blocking_dispatch` à l'état de l'application
//!   (`State`), via le trait `Dispatch` implémenté une fois par type
//!   d'objet ;
//! - chaque proxy peut porter une donnée utilisateur (« user data »),
//!   ici un `Arc<Mutex<…>>` où s'accumulent les informations de l'écran ou
//!   du mode à mesure que les événements arrivent ;
//! - l'événement `done` du gestionnaire, accompagné d'un *sérial* (numéro
//!   qui identifie l'état décrit), marque la fin d'une description
//!   cohérente. Une configuration soumise avec un sérial périmé est
//!   annulée par le compositeur.
//!
//! Notions Rust rencontrées : traits (`impl Dispatch<…> for State`),
//! génériques, `Arc<Mutex<…>>` (partage entre propriétaires multiples avec
//! verrou ; exigé par la bibliothèque, qui veut des données utilisateur
//! partageables entre threads), `let … else`, `if let`, macros
//! (`event_created_child!`), `#[derive]`, `pub use` (réexportation).

use std::sync::{Arc, Mutex};

// `pub use` réexporte `Transform` : les autres modules (gui, cli) peuvent
// écrire `outputs::Transform` sans dépendre directement de `wayland-client`.
pub use wayland_client::protocol::wl_output::Transform;
use wayland_client::{
    event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::wl_registry,
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};

/// Un mode d'affichage proposé par un écran (résolution et fréquence).
///
/// `Copy` (dans le `derive`) rend la copie implicite, comme pour un
/// entier : le type est petit et ne possède aucune ressource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    /// mHz.
    pub refresh: i32,
    /// Mode recommandé par l'écran (souvent sa résolution native).
    pub preferred: bool,
}

impl Mode {
    /// Libellé affiché : `1920 × 1080 — 60.00 Hz` (fréquence convertie de
    /// mHz en Hz).
    pub fn label(&self) -> String {
        format!(
            "{} × {} — {:.2} Hz",
            self.width,
            self.height,
            self.refresh as f64 / 1000.0
        )
    }
}

/// Un écran tel que la session le décrit.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    /// Nom du connecteur (`DP-1`, `HDMI-A-1`…), clé des réglages.
    pub name: String,
    /// Fabricant et modèle, pour l'affichage.
    pub description: String,
    pub enabled: bool,
    pub modes: Vec<Mode>,
    /// Mode en cours ; `None` si l'écran est éteint ou le mode inconnu.
    pub current: Option<Mode>,
    /// Position dans l'espace global, en pixels logiques.
    pub position: (i32, i32),
    pub transform: Transform,
    pub scale: f64,
}

/// Réglages voulus pour un écran.
///
/// Chaque champ à `None` signifie « ne pas changer ». `mode` est un triplet
/// (largeur, hauteur, fréquence en mHz) ; une fréquence nulle signifie
/// « n'importe laquelle ».
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub name: String,
    pub mode: Option<(i32, i32, i32)>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

/// Donnée attachée à chaque proxy d'écran, remplie au fil des événements.
///
/// On garde à côté de chaque `Mode` le proxy correspondant, car pour
/// choisir un mode il faut renvoyer ce proxy au compositeur, et
/// l'événement « mode courant » ne désigne le mode que par son proxy.
#[derive(Default)]
struct HeadData {
    head: Option<Head>,
    modes: Vec<(ZwlrOutputModeV1, Arc<Mutex<Mode>>)>,
    current: Option<ZwlrOutputModeV1>,
}

/// État de l'application vu par la file d'événements Wayland : tous les
/// écrans annoncés, le dernier sérial reçu et le résultat d'une
/// configuration soumise (`None` tant que le compositeur n'a pas répondu).
#[derive(Default)]
struct State {
    heads: Vec<(ZwlrOutputHeadV1, Arc<Mutex<HeadData>>)>,
    serial: Option<u32>,
    result: Option<Result<(), String>>,
}

/// Connexion Wayland ouverte le temps d'une lecture ou d'un réglage.
///
/// Elle n'est pas conservée : chaque appel à [`list`] ou [`apply`] se
/// reconnecte, ce qui garantit une description à jour.
struct Client {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    manager: ZwlrOutputManagerV1,
}

impl Client {
    /// Se connecte au compositeur et attend la description complète des
    /// écrans (premier événement `done`).
    fn connect() -> Result<Client, String> {
        // Étape 1 : connexion à la socket désignée par `WAYLAND_DISPLAY`.
        let conn =
            Connection::connect_to_env().map_err(|e| format!("pas de session Wayland : {e}"))?;
        // Étape 2 : lecture du registre. Le compositeur y annonce ses
        // « globaux », les points d'entrée de chaque protocole qu'il gère.
        // `::<State>` précise le paramètre générique (le type d'état).
        let (globals, mut queue) =
            registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        // Étape 3 : lier le gestionnaire d'écrans, en acceptant les
        // versions 1 à 4 du protocole. Absent : le compositeur ne permet
        // pas ce réglage (ce n'est pas propre à Waystep).
        let manager: ZwlrOutputManagerV1 = globals
            .bind(&qh, 1..=4, ())
            .map_err(|_| "le compositeur ne permet pas de régler les écrans".to_owned())?;
        // Étape 4 : traiter les événements jusqu'au `done`, qui fournit le
        // sérial. Entre-temps arrivent les écrans et leurs modes, dispatchés
        // vers les implémentations de `Dispatch` plus bas.
        let mut state = State::default();
        while state.serial.is_none() {
            queue
                .blocking_dispatch(&mut state)
                .map_err(|e| e.to_string())?;
        }
        Ok(Client {
            conn,
            queue,
            state,
            manager,
        })
    }

    /// Instantané des écrans connus, sous forme de valeurs simples
    /// détachées des proxys.
    fn heads(&self) -> Vec<Head> {
        // Pour chaque écran : on verrouille sa donnée (`lock()`), on copie
        // la description, on y range les modes, puis on retrouve le mode
        // courant en comparant les proxys. `unwrap()` sur `lock()` ne
        // panique que si un autre détenteur du verrou a lui-même paniqué.
        self.state
            .heads
            .iter()
            .filter_map(|(_, d)| {
                let d = d.lock().unwrap();
                let mut h = d.head.clone()?;
                h.modes = d.modes.iter().map(|(_, m)| *m.lock().unwrap()).collect();
                h.current = d.current.as_ref().and_then(|c| {
                    d.modes
                        .iter()
                        .find(|(p, _)| p == c)
                        .map(|(_, m)| *m.lock().unwrap())
                });
                Some(h)
            })
            .collect()
    }
}

/// Écrans de la session.
pub fn list() -> Result<Vec<Head>, String> {
    Ok(Client::connect()?.heads())
}

/// Applique des réglages (les écrans non cités gardent les leurs). Renvoie
/// une erreur lisible si la session refuse (mode inconnu de l'écran…).
///
/// Le protocole exige une configuration complète : chaque écran doit y
/// être soit activé, soit désactivé. Tous les écrans connus sont donc
/// ajoutés comme activés ; seuls ceux cités dans `settings` reçoivent de
/// nouvelles valeurs, les autres conservent les leurs.
pub fn apply(settings: &[Setting]) -> Result<(), String> {
    // Étape 1 : connexion fraîche et création d'un objet configuration lié
    // au sérial courant (le compositeur annule si l'état a changé depuis).
    let mut client = Client::connect()?;
    let qh = client.queue.handle();
    let serial = client.state.serial.unwrap_or(0);
    let config = client.manager.create_configuration(serial, &qh, ());
    // Étape 2 : une entrée par écran. `let … else` déstructure ou, à
    // défaut, exécute le bloc `else` qui doit quitter l'itération
    // (`continue`) : écran sans description, ou écran sans réglage demandé.
    for (head, data) in &client.state.heads {
        let d = data.lock().unwrap();
        let Some(info) = &d.head else { continue };
        let ch = config.enable_head(head, &qh, ());
        let Some(s) = settings.iter().find(|s| s.name == info.name) else {
            continue;
        };
        // Mode : on cherche parmi les modes annoncés celui qui a la bonne
        // taille et une fréquence à 0,5 Hz près (ou n'importe laquelle si
        // la fréquence demandée est nulle). Sinon, mode personnalisé, que
        // l'écran peut refuser.
        if let Some((w, h, r)) = s.mode {
            let known = d.modes.iter().find(|(_, m)| {
                let m = m.lock().unwrap();
                m.width == w && m.height == h && (r == 0 || (m.refresh - r).abs() <= 500)
            });
            match known {
                Some((proxy, _)) => ch.set_mode(proxy),
                None => ch.set_custom_mode(w, h, r),
            }
        }
        // Autres réglages, seulement s'ils sont demandés.
        if let Some((x, y)) = s.position {
            ch.set_position(x, y);
        }
        if let Some(t) = s.transform {
            ch.set_transform(t);
        }
        if let Some(sc) = s.scale {
            ch.set_scale(sc);
        }
    }
    // Étape 3 : soumettre et attendre la réponse (succès, échec ou
    // annulation), rangée dans `state.result` par `Dispatch` plus bas.
    config.apply();
    while client.state.result.is_none() {
        client
            .queue
            .blocking_dispatch(&mut client.state)
            .map_err(|e| e.to_string())?;
    }
    let _ = client.conn.flush();
    // `take()` sort la valeur de l'`Option` en y laissant `None`.
    client.state.result.take().unwrap_or(Ok(()))
}

/// Nom de rotation tel qu'écrit dans la configuration.
///
/// Le bras `_` couvre `Normal` et les valeurs que la bibliothèque pourrait
/// ajouter plus tard : l'`enum` étant marqué non exhaustif, le compilateur
/// exige un bras par défaut.
pub fn transform_name(t: Transform) -> &'static str {
    match t {
        Transform::_90 => "90",
        Transform::_180 => "180",
        Transform::_270 => "270",
        Transform::Flipped => "flipped",
        Transform::Flipped90 => "flipped-90",
        Transform::Flipped180 => "flipped-180",
        Transform::Flipped270 => "flipped-270",
        _ => "normal",
    }
}

/// Inverse de [`transform_name`] ; accepte aussi `0` pour `normal`.
/// `None` pour un nom inconnu (le `return None` sort de la fonction depuis
/// l'intérieur du `match`).
pub fn transform_from_name(s: &str) -> Option<Transform> {
    Some(match s {
        "normal" | "0" => Transform::Normal,
        "90" => Transform::_90,
        "180" => Transform::_180,
        "270" => Transform::_270,
        "flipped" => Transform::Flipped,
        "flipped-90" => Transform::Flipped90,
        "flipped-180" => Transform::Flipped180,
        "flipped-270" => Transform::Flipped270,
        _ => return None,
    })
}

// Implémentations de `Dispatch` : une par type d'objet du protocole. Chaque
// `impl Dispatch<Objet, Donnée> for State` dit à la file d'événements quoi
// faire d'un événement reçu sur un `Objet` portant une `Donnée`
// utilisateur. Le compilateur refuse de créer un objet dont les événements
// n'auraient pas de traitement.

/// Registre : rien à faire, `registry_queue_init` a déjà relevé la liste
/// des globaux au démarrage.
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Gestionnaire d'écrans : annonce de chaque écran, puis `done` avec le
/// sérial.
impl Dispatch<ZwlrOutputManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            // Nouvel écran : on mémorise son proxy et un clone de sa donnée
            // partagée (`Arc::clone` ne copie pas le contenu, il ajoute un
            // propriétaire). Les événements de l'écran rempliront la même
            // donnée.
            zwlr_output_manager_v1::Event::Head { head } => {
                let data = head
                    .data::<Arc<Mutex<HeadData>>>()
                    .cloned()
                    .unwrap_or_default();
                state.heads.push((head, data));
            }
            zwlr_output_manager_v1::Event::Done { serial } => state.serial = Some(serial),
            _ => {}
        }
    }

    // Le compositeur crée lui-même les objets écran (événement `head`). Cette
    // macro indique, pour cet événement, le type de l'objet créé et la
    // donnée utilisateur à y attacher : une `HeadData` dont la description
    // est initialisée à vide, puis complétée par les événements suivants.
    event_created_child!(State, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, Arc::new(Mutex::new(HeadData {
            head: Some(Head {
                name: String::new(),
                description: String::new(),
                enabled: false,
                modes: Vec::new(),
                current: None,
                position: (0, 0),
                transform: Transform::Normal,
                scale: 1.0,
            }),
            ..Default::default()
        })))
    ]);
}

/// Écran : ses modes, son mode courant et ses propriétés, chacun dans un
/// événement distinct.
impl Dispatch<ZwlrOutputHeadV1, Arc<Mutex<HeadData>>> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        data: &Arc<Mutex<HeadData>>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_head_v1::Event;
        let mut d = data.lock().unwrap();
        // Premier tri : les événements qui concernent les modes sont rangés
        // dans `HeadData` directement, puis on sort.
        match event {
            Event::Mode { mode } => {
                let m = mode
                    .data::<Arc<Mutex<Mode>>>()
                    .cloned()
                    .unwrap_or_else(|| Arc::new(Mutex::new(empty_mode())));
                d.modes.push((mode, m));
                return;
            }
            Event::CurrentMode { mode } => {
                d.current = Some(mode);
                return;
            }
            _ => {}
        }
        // Les autres complètent la description de l'écran. Le motif
        // `WEnum::Value(t)` ne retient qu'une rotation connue de la
        // bibliothèque ; une valeur inconnue est ignorée.
        let Some(h) = d.head.as_mut() else { return };
        match event {
            Event::Name { name } => h.name = name,
            Event::Description { description } => h.description = description,
            Event::Enabled { enabled } => h.enabled = enabled != 0,
            Event::Position { x, y } => h.position = (x, y),
            Event::Transform {
                transform: WEnum::Value(t),
            } => h.transform = t,
            Event::Scale { scale } => h.scale = scale,
            _ => {}
        }
    }

    // Comme pour les écrans : les objets mode sont créés par le compositeur
    // (événement `mode`), avec un `Mode` vide comme donnée de départ.
    event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, Arc::new(Mutex::new(empty_mode())))
    ]);
}

/// Mode vierge, rempli ensuite par les événements du mode.
fn empty_mode() -> Mode {
    Mode {
        width: 0,
        height: 0,
        refresh: 0,
        preferred: false,
    }
}

/// Mode : taille, fréquence et marque « préféré ».
impl Dispatch<ZwlrOutputModeV1, Arc<Mutex<Mode>>> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        data: &Arc<Mutex<Mode>>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut m = data.lock().unwrap();
        match event {
            zwlr_output_mode_v1::Event::Size { width, height } => {
                m.width = width;
                m.height = height;
            }
            zwlr_output_mode_v1::Event::Refresh { refresh } => m.refresh = refresh,
            zwlr_output_mode_v1::Event::Preferred => m.preferred = true,
            _ => {}
        }
    }
}

/// Configuration soumise : réponse du compositeur. Un événement inattendu
/// laisse `result` à `None` (le `return` sort avant l'affectation), et
/// [`apply`] continue d'attendre.
impl Dispatch<ZwlrOutputConfigurationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.result = Some(match event {
            zwlr_output_configuration_v1::Event::Succeeded => Ok(()),
            zwlr_output_configuration_v1::Event::Failed => {
                Err("réglage refusé par l'écran (mode non pris en charge ?)".into())
            }
            zwlr_output_configuration_v1::Event::Cancelled => {
                Err("les écrans ont changé entre-temps : réessayez".into())
            }
            _ => return,
        });
    }
}

/// Entrée d'écran dans une configuration : le protocole ne lui envoie aucun
/// événement, mais le trait doit exister pour pouvoir la créer.
impl Dispatch<ZwlrOutputConfigurationHeadV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrOutputConfigurationHeadV1,
        _: <ZwlrOutputConfigurationHeadV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
