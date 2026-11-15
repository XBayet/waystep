// SPDX-License-Identifier: GPL-3.0-or-later
//! SDK des dock-apps natives de Waystep.
//!
//! Une dock-app implémente [`DockApp`] puis appelle [`run`]. Le SDK gère la
//! connexion Wayland, le protocole `waystep-dockapp-v1`, le scale (entier via
//! `preferred_buffer_scale`, fractionnaire via `wp-fractional-scale-v1` +
//! `wp-viewporter`) et les tampons partagés. La dock-app ne fait que dessiner
//! dans un [`tiny_skia::Pixmap`] à la résolution physique.
//!
//! ```no_run
//! use std::time::Duration;
//! use waystep_dockapp::{tiny_skia::{Color, Pixmap}, DockApp};
//!
//! struct Gris;
//! impl DockApp for Gris {
//!     fn app_id(&self) -> String { "exemple-gris".into() }
//!     fn draw(&mut self, canvas: &mut Pixmap, _scale: f64) {
//!         canvas.fill(Color::from_rgba8(90, 90, 90, 255));
//!     }
//!     fn interval(&self) -> Option<Duration> { None }
//! }
//! fn main() { waystep_dockapp::run(Gris).unwrap(); }
//! ```
//!
//! Place dans l'ensemble : une dock-app est un programme séparé, client
//! Wayland du compositeur Waystep (crate `waystep`). Elle demande, par le
//! protocole maison `waystep-dockapp-v1` (défini dans
//! `protocols/waystep-dockapp-v1.xml` et compilé par `waystep-protocols`),
//! que sa surface soit affichée dans une tuile du dock. Une *surface* est
//! une zone rectangulaire dont le client fournit le contenu sous forme de
//! tampon de pixels ; le compositeur décide où l'afficher. Le module
//! [`widgets`] fournit des éléments de dessin prêts à l'emploi ; le texte
//! passe par `waystep-render`, réexporté ici.
//!
//! Déroulé d'une dock-app :
//! 1. connexion, lecture du registre des globaux, création de la surface
//!    et demande du rôle de dock-app ([`run`]) ;
//! 2. le compositeur envoie `configure` (taille logique de la tuile) ; le
//!    client accuse réception et marque la tuile à redessiner ;
//! 3. la boucle d'événements calloop attend les messages Wayland et les
//!    échéances du minuteur ; après chaque passage, si la tuile est
//!    « sale » (`dirty`), elle est redessinée et envoyée ;
//! 4. l'événement `closed` termine la boucle.
//!
//! Notions rencontrées :
//! - **Traits** : [`DockApp`] est un trait, un contrat de méthodes que le
//!   type de l'application implémente (`impl DockApp for MonApp`). Certaines
//!   méthodes ont un corps par défaut et sont facultatives.
//! - **Génériques** : `State<A: DockApp>` est paramétré par le type de
//!   l'application ; le compilateur produit une version spécialisée pour
//!   chaque dock-app, sans coût d'appel dynamique.
//! - **Boucle d'événements calloop** : bibliothèque qui attend plusieurs
//!   sources à la fois (socket Wayland, minuteur) et appelle pour chacune
//!   une fermeture avec un accès mutable à l'état partagé.
//! - **SCTK** (smithay-client-toolkit) : aide côté client qui gère les
//!   objets Wayland courants (seat, sorties, tampons partagés) et appelle
//!   les traits `*Handler` implémentés plus bas.
//! - **Mémoire partagée (`wl_shm`)** : le client écrit ses pixels dans une
//!   zone mémoire partagée avec le compositeur, sans copie par la socket.
//! - **Macros** : `macro_rules!` (macro écrite dans ce fichier),
//!   `delegate_*!` de SCTK, `#[derive(thiserror::Error)]`.

use std::time::Duration;

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::{registry_queue_init, GlobalList},
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, Proxy, QueueHandle,
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use waystep_protocols::client::dockapp::{
    waystep_dockapp_manager_v1::WaystepDockappManagerV1,
    waystep_dockapp_v1::{self, WaystepDockappV1},
};

/// Éléments de dessin réutilisables (jauges, graphes, texte…).
pub mod widgets;

// Réexportations : une dock-app n'a besoin de dépendre que de ce crate pour
// dessiner (`tiny_skia`) et écrire du texte (`TextRenderer`), avec les mêmes
// versions que le SDK.
pub use tiny_skia;
use tiny_skia::Pixmap;
pub use waystep_render::{theme::Rgba, Align, TextRenderer};

/// Comportement d'une dock-app.
///
/// Seules [`app_id`](DockApp::app_id) et [`draw`](DockApp::draw) sont
/// obligatoires ; les autres méthodes ont un comportement par défaut (pas
/// de minuteur, pas de réaction aux clics). Toutes sont appelées depuis la
/// boucle d'événements de [`run`], jamais en parallèle.
pub trait DockApp {
    /// Identifiant stable (ex. `waystep-clock`).
    ///
    /// Le compositeur s'en sert pour retrouver la position de la dock-app
    /// dans le dock d'une session à l'autre.
    fn app_id(&self) -> String;

    /// Dessine la tuile. `canvas` mesure `taille logique × scale` pixels
    /// (128×128 à 2× pour une tuile de 64 pt) ; il est vidé (transparent)
    /// avant chaque appel.
    fn draw(&mut self, canvas: &mut Pixmap, scale: f64);

    /// Intervalle de l'appel périodique à [`DockApp::tick`] ; `None` = la
    /// tuile n'est redessinée que sur événement (clic, changement de scale).
    ///
    /// Lu une seule fois, au lancement.
    fn interval(&self) -> Option<Duration> {
        None
    }

    /// Appelé à chaque intervalle : c'est ici qu'une dock-app relève ses
    /// mesures. Renvoyer `false` quand l'affichage n'a pas changé évite un
    /// redessin inutile.
    fn tick(&mut self) -> bool {
        true
    }

    /// Clic sur la tuile, en coordonnées logiques. Renvoyer `true` pour redessiner.
    ///
    /// `button` est le code de bouton Linux (`BTN_LEFT` = 0x110…). Les
    /// paramètres préfixés par `_` ne sont pas utilisés par l'implémentation
    /// par défaut ; le préfixe évite l'avertissement du compilateur.
    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        false
    }
}

/// Erreurs fatales du SDK.
///
/// `thiserror` génère l'implémentation du trait `std::error::Error` et le
/// message de chaque variante (`#[error(…)]`, où `{0}` désigne le premier
/// champ). `#[from]` génère en plus une conversion automatique : l'opérateur
/// `?` transforme alors une `ConnectError` en `Error::Connect`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("connexion au compositeur impossible : {0}")]
    Connect(#[from] wayland_client::ConnectError),
    #[error("registre Wayland illisible : {0}")]
    Registry(#[from] wayland_client::globals::GlobalError),
    #[error("le compositeur n'expose pas {0} (ce n'est pas Waystep ?)")]
    MissingGlobal(&'static str),
    #[error("boucle d'événements : {0}")]
    EventLoop(String),
}

/// État complet d'une dock-app en cours d'exécution, passé par référence
/// mutable à chaque gestionnaire d'événements.
///
/// Les champs `registry`, `seat`, `outputs` et `shm` sont les états tenus
/// par SCTK ; `surface` et `dockapp` sont la tuile et son rôle ;
/// `fractional` et `viewport` n'existent que si le compositeur gère le
/// scale fractionnaire. `dirty` signale qu'un redessin est nécessaire,
/// `exit` que la boucle doit s'arrêter.
struct State<A: DockApp> {
    registry: RegistryState,
    seat: SeatState,
    outputs: OutputState,
    shm: Shm,
    /// Réserve de mémoire partagée où sont créés les tampons de pixels.
    pool: SlotPool,
    surface: wl_surface::WlSurface,
    dockapp: WaystepDockappV1,
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    /// Taille logique imposée par le compositeur.
    size: Option<(u32, u32)>,
    /// Facteur d'échelle courant (1.0, 1.5, 2.0…).
    scale: f64,
    app: A,
    dirty: bool,
    exit: bool,
}

impl<A: DockApp> State<A> {
    /// Dessine la tuile et l'envoie au compositeur.
    ///
    /// Appelé par la boucle de [`run`] quand `dirty` est vrai. Ne fait rien
    /// tant que le compositeur n'a pas donné de taille (`configure`).
    fn redraw(&mut self) {
        // Étape 1 : taille physique. `let … else` sort si la taille est
        // encore inconnue.
        let Some((w, h)) = self.size else {
            return;
        };
        // Scale entier sans viewporter : la taille physique doit être un multiple exact.
        let scale = if self.viewport.is_some() {
            self.scale
        } else {
            self.scale.round().max(1.0)
        };
        let pw = ((w as f64) * scale).round().max(1.0) as u32;
        let ph = ((h as f64) * scale).round().max(1.0) as u32;
        // Étape 2 : l'application dessine dans une image neuve
        // (transparente). `&mut pixmap` lui prête l'image en écriture le
        // temps de l'appel.
        let Some(mut pixmap) = Pixmap::new(pw, ph) else {
            return;
        };
        self.app.draw(&mut pixmap, scale);

        // Étape 3 : obtenir un tampon en mémoire partagée de même taille
        // (4 octets par pixel) et y recopier l'image.
        let stride = pw as i32 * 4;
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(pw as i32, ph as i32, stride, wl_shm::Format::Argb8888)
        else {
            tracing::warn!("tampon partagé indisponible");
            return;
        };
        // tiny-skia : RGBA prémultiplié ; wl_shm ARGB8888 : octets B, G, R, A.
        // `chunks_exact_mut(4)` découpe en pixels ; `zip` parcourt
        // simultanément destination et source.
        for (dst, src) in canvas
            .chunks_exact_mut(4)
            .zip(pixmap.data().chunks_exact(4))
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        // Étape 4 : indiquer au compositeur comment ramener le tampon à la
        // taille logique. Avec viewporter, on fixe directement la taille de
        // destination (cas fractionnaire) ; sinon, on déclare un facteur
        // entier.
        match &self.viewport {
            Some(viewport) => {
                self.surface.set_buffer_scale(1);
                viewport.set_destination(w as i32, h as i32);
            }
            None => self.surface.set_buffer_scale(scale as i32),
        }
        // Étape 5 : attacher le tampon, déclarer toute la surface modifiée
        // (« damage ») et valider (`commit`). Sous Wayland, les changements
        // d'une surface ne prennent effet qu'au `commit`, ensemble.
        if buffer.attach_to(&self.surface).is_err() {
            return;
        }
        self.surface.damage_buffer(0, 0, pw as i32, ph as i32);
        self.surface.commit();
        self.dirty = false;
    }
}

/// Lance la dock-app jusqu'à ce que le compositeur la retire.
///
/// Prend possession de `app` (passée par valeur) et ne rend la main qu'à la
/// fermeture ou sur erreur. La contrainte `'static` exige que `A` ne
/// contienne pas de référence empruntée à durée limitée : l'état est
/// confié à la boucle d'événements pour toute la durée du programme.
pub fn run<A: DockApp + 'static>(app: A) -> Result<(), Error> {
    // Étape 1 : connexion et registre des globaux. Les erreurs sont
    // converties en `Error` par `?` grâce aux `#[from]`.
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init::<State<A>>(&conn)?;
    let qh = event_queue.handle();

    // Étape 2 : lier les globaux indispensables. Sans le gestionnaire de
    // dock-apps, le compositeur n'est pas Waystep.
    let compositor =
        CompositorState::bind(&globals, &qh).map_err(|_| Error::MissingGlobal("wl_compositor"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|_| Error::MissingGlobal("wl_shm"))?;
    let manager: WaystepDockappManagerV1 = globals
        .bind(&qh, 1..=1, ManagerData)
        .map_err(|_| Error::MissingGlobal("waystep_dockapp_manager_v1"))?;

    // Étape 3 : créer la surface, préparer le scale fractionnaire si
    // possible, et donner à la surface le rôle de dock-app. Le premier
    // `commit` sans tampon déclenche l'envoi du `configure`.
    let surface = compositor.create_surface(&qh);
    let (fractional, viewport) = bind_scaling(&globals, &qh, &surface);
    let dockapp = manager.get_dockapp(&surface, app.app_id(), &qh, DockappData);
    surface.commit();

    // Étape 4 : réserve de mémoire partagée (taille initiale pour une tuile
    // de 256×256 pixels, agrandie au besoin) et assemblage de l'état.
    let pool = SlotPool::new(256 * 256 * 4, &shm).map_err(|e| Error::EventLoop(e.to_string()))?;
    let interval = app.interval();
    let mut state = State {
        registry: RegistryState::new(&globals),
        seat: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        surface,
        dockapp,
        fractional,
        viewport,
        size: None,
        scale: 1.0,
        app,
        dirty: true,
        exit: false,
    };

    // Étape 5 : boucle d'événements calloop. La file Wayland y est
    // branchée comme source ; ses événements sont dispatchés vers `state`.
    let mut event_loop: EventLoop<State<A>> =
        EventLoop::try_new().map_err(|e| Error::EventLoop(e.to_string()))?;
    WaylandSource::new(conn, event_queue)
        .insert(event_loop.handle())
        .map_err(|e| Error::EventLoop(e.to_string()))?;
    // Minuteur périodique facultatif. La fermeture `move` capture `every`
    // par valeur (elle doit vivre aussi longtemps que la boucle) ; elle
    // reçoit l'état et réarme le minuteur pour l'intervalle suivant.
    if let Some(every) = interval {
        event_loop
            .handle()
            .insert_source(Timer::from_duration(every), move |_, _, state| {
                if state.app.tick() {
                    state.dirty = true;
                }
                TimeoutAction::ToDuration(every)
            })
            .map_err(|e| Error::EventLoop(e.to_string()))?;
    }

    // Étape 6 : tourner jusqu'à `closed`. `dispatch` attend au plus 500 ms
    // un événement ; le redessin est fait une fois après chaque passage,
    // même si plusieurs événements l'ont demandé.
    while !state.exit {
        event_loop
            .dispatch(Duration::from_millis(500), &mut state)
            .map_err(|e| Error::EventLoop(e.to_string()))?;
        if state.dirty {
            state.redraw();
        }
    }
    // Le protocole demande de détruire l'objet dock-app après `closed`.
    state.dockapp.destroy();
    Ok(())
}

/// Prépare le scale fractionnaire : il faut à la fois
/// `wp_fractional_scale_manager_v1` (le compositeur annonce un scale comme
/// 1,5) et `wp_viewporter` (le client présente un tampon plus grand à une
/// taille logique donnée). Si l'un manque, on renvoie `(None, None)` et le
/// SDK se rabat sur le scale entier.
fn bind_scaling<A: DockApp + 'static>(
    globals: &GlobalList,
    qh: &QueueHandle<State<A>>,
    surface: &wl_surface::WlSurface,
) -> (Option<WpFractionalScaleV1>, Option<WpViewport>) {
    let fm: Option<WpFractionalScaleManagerV1> = globals.bind(qh, 1..=1, Unit).ok();
    let vp: Option<WpViewporter> = globals.bind(qh, 1..=1, Unit).ok();
    match (fm, vp) {
        (Some(fm), Some(vp)) => (
            Some(fm.get_fractional_scale(surface, qh, FractionalData)),
            Some(vp.get_viewport(surface, qh, Unit)),
        ),
        _ => (None, None),
    }
}

// --- Objets du protocole --------------------------------------------------
//
// Avec `Dispatch2` (SCTK), le traitement des événements d'un objet Wayland
// est porté par le type de sa donnée utilisateur : chaque structure vide
// ci-dessous sert d'étiquette qui choisit le gestionnaire. La macro
// `delegate_dispatch2!` en fin de fichier relie ces implémentations à la
// file d'événements.

/// Étiquette du gestionnaire de dock-apps (aucun événement).
struct ManagerData;
/// Étiquette de l'objet dock-app (`configure`, `closed`).
struct DockappData;
/// Étiquette de l'objet de scale fractionnaire (`preferred_scale`).
struct FractionalData;
/// Étiquette des objets dont on ignore les événements.
struct Unit;

/// Le gestionnaire n'émet aucun événement.
impl<A: DockApp> Dispatch2<WaystepDockappManagerV1, State<A>> for ManagerData {
    fn event(
        &self,
        _: &mut State<A>,
        _: &WaystepDockappManagerV1,
        _: <WaystepDockappManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State<A>>,
    ) {
    }
}

/// Événements de la tuile : nouvelle taille ou retrait du dock.
impl<A: DockApp> Dispatch2<WaystepDockappV1, State<A>> for DockappData {
    fn event(
        &self,
        state: &mut State<A>,
        proxy: &WaystepDockappV1,
        event: waystep_dockapp_v1::Event,
        _: &Connection,
        _: &QueueHandle<State<A>>,
    ) {
        match event {
            // `configure` : on accuse réception avec le sérial reçu (le
            // compositeur sait ainsi à quelle demande le prochain tampon
            // répond), on retient la taille (au moins 1×1) et on demande un
            // redessin, qui fera le `commit`.
            waystep_dockapp_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                proxy.ack_configure(serial);
                state.size = Some((width.max(1), height.max(1)));
                state.dirty = true;
            }
            waystep_dockapp_v1::Event::Closed => state.exit = true,
            _ => {}
        }
    }
}

/// Scale fractionnaire préféré, transmis en 120es (180 = 1,5).
impl<A: DockApp> Dispatch2<WpFractionalScaleV1, State<A>> for FractionalData {
    fn event(
        &self,
        state: &mut State<A>,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<State<A>>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.scale = scale as f64 / 120.0;
            state.dirty = true;
        }
    }
}

/// Macro locale : génère, pour chaque interface citée, une implémentation
/// de `Dispatch2` qui ignore tous ses événements. `$($iface:ty),*` accepte
/// une liste de types séparés par des virgules, et `$( … )*` répète le
/// bloc pour chacun.
macro_rules! ignore_events {
    ($($iface:ty),*) => {$(
        impl<A: DockApp> Dispatch2<$iface, State<A>> for Unit {
            fn event(&self, _: &mut State<A>, _: &$iface, _: <$iface as Proxy>::Event, _: &Connection, _: &QueueHandle<State<A>>) {}
        }
    )*};
}
ignore_events!(WpFractionalScaleManagerV1, WpViewporter, WpViewport);

// --- Gestionnaires SCTK ------------------------------------------------------
//
// SCTK traite lui-même les objets Wayland courants et appelle ces traits
// pour les événements qui intéressent l'application. La plupart des
// méthodes sont vides : le trait les exige, mais une dock-app n'en a pas
// l'usage.

/// Surface : seul le changement de scale entier compte.
impl<A: DockApp + 'static> CompositorHandler for State<A> {
    /// Scale entier préféré (`preferred_buffer_scale`). Ignoré quand le
    /// scale fractionnaire est disponible, plus précis.
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if self.fractional.is_none() {
            self.scale = new_factor.max(1) as f64;
            self.dirty = true;
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

/// Sorties (écrans) : suivies par SCTK pour le calcul du scale, sans action
/// propre de la dock-app.
impl<A: DockApp + 'static> OutputHandler for State<A> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

/// Seat : l'ensemble des périphériques d'entrée d'un utilisateur (clavier,
/// pointeur…). Seul le pointeur intéresse une dock-app, pour les clics.
impl<A: DockApp + 'static> SeatHandler for State<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    /// Dès que le seat annonce un pointeur, on demande à en recevoir les
    /// événements.
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            let _ = self.seat.get_pointer(qh, &seat);
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        _: Capability,
    ) {
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

/// Pointeur : les événements arrivent groupés par « frame » ; seuls les
/// appuis de bouton sur notre surface sont transmis à
/// [`DockApp::on_click`].
impl<A: DockApp + 'static> PointerHandler for State<A> {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            if e.surface != self.surface {
                continue;
            }
            // `if let` avec motif partiel : `..` ignore les autres champs de
            // la variante `Press`.
            if let PointerEventKind::Press { button, .. } = e.kind {
                if self.app.on_click(e.position.0, e.position.1, button) {
                    self.dirty = true;
                }
            }
        }
    }
}

/// Mémoire partagée : SCTK a seulement besoin d'accéder à l'état `Shm`.
impl<A: DockApp + 'static> ShmHandler for State<A> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

/// Registre : SCTK y suit l'apparition et la disparition des sorties et
/// des seats (`registry_handlers!`).
impl<A: DockApp + 'static> ProvidesRegistryState for State<A> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

// Ces macros génèrent les implémentations de `Dispatch` (trait de
// `wayland-client`) qui renvoient chaque événement vers SCTK ou vers les
// `Dispatch2` ci-dessus. `@<A: …>` transmet le paramètre générique.
delegate_registry!(@<A: DockApp + 'static> State<A>);
smithay_client_toolkit::delegate_dispatch2!(@<A: DockApp + 'static> State<A>);
