// SPDX-License-Identifier: GPL-3.0-or-later
//! Client Wayland de test pour Waystep. Il ouvre une fenêtre ou une surface
//! layer-shell remplie d'une couleur unie et écrit chaque événement reçu sur
//! la sortie standard, une ligne par événement, pour les tests de bout en bout.
//!
//! ```text
//! waystep-testclient window [--title T] [--color RRGGBB] [--size LxH]
//!                           [--maximize] [--fullscreen] [--popup]
//! waystep-testclient layer  [--layer background|bottom|top|overlay]
//!                           [--anchor top,bottom,left,right] [--size LxH]
//!                           [--exclusive N] [--keyboard none|exclusive|ondemand]
//!                           [--color RRGGBB]
//! waystep-testclient lock   [--color RRGGBB]
//! ```
//!
//! `lock` verrouille la session (ext-session-lock) avec une surface unie sur
//! la première sortie ; la touche `u` déverrouille et quitte.
//!
//! `--popup` : un clic gauche dans la fenêtre ouvre un menu (popup avec grab)
//! de 120×80 au point cliqué ; un clic dans le menu écrit `popup-click`.
//!
//! ## Place dans le projet
//!
//! Ce programme n'est pas distribué. Les scripts `scripts/features.sh` et
//! `scripts/smoke.sh` le lancent (fonction `client` de `scripts/lib.sh`)
//! contre un Waystep imbriqué, puis lisent son journal : chaque ligne
//! (`configure 300 200 maximized=false …`, `keyboard-enter main`,
//! `popup-done`, etc.) est une preuve de ce que le compositeur a envoyé. Les
//! sous-commandes `globals` et `sandbox` sont dans `sandbox.rs`.
//!
//! ## Comment se construit un client Wayland
//!
//! Wayland est un protocole entre un **compositeur** (le serveur : il
//! affiche, reçoit le clavier et la souris) et des **clients** (les
//! applications). Ils dialoguent par un socket Unix dont le nom est dans
//! `WAYLAND_DISPLAY`. Tout est **objet** : le client crée des objets
//! (surface, fenêtre, tampon…) en envoyant des **requêtes**, et le
//! compositeur lui répond par des **événements** adressés à ces objets.
//!
//! Le déroulé, que `main` suit dans l'ordre :
//!
//! 1. **Connexion** (`Connection::connect_to_env`) au socket.
//! 2. **Registre** (`registry_queue_init`) : le compositeur annonce ses
//!    **globales**, c'est-à-dire les interfaces qu'il propose (`wl_compositor`,
//!    `wl_shm`, `xdg_wm_base`, `zwlr_layer_shell_v1`…). Le client **lie**
//!    (`bind`) celles dont il a besoin ; une globale absente signifie que le
//!    compositeur ne gère pas ce protocole.
//! 3. **Surface** (`wl_surface`) : un rectangle de pixels sans rôle. On lui
//!    donne ensuite un **rôle** : fenêtre (`xdg_toplevel`, protocole
//!    xdg-shell), surface de bureau (layer-shell : barre, fond d'écran,
//!    lanceur) ou surface de verrouillage (ext-session-lock).
//! 4. **Configure / commit** : après le premier `commit` (validation de
//!    l'état en attente), le compositeur envoie un `configure` qui impose la
//!    taille et les états (maximisée, activée…). Le client y répond en
//!    dessinant un **tampon** à cette taille, l'attache à la surface et
//!    commite de nouveau. Rien ne s'affiche avant ce cycle.
//! 5. **Tampons partagés** (`wl_shm`) : le client écrit ses pixels dans une
//!    mémoire partagée avec le compositeur (`SlotPool`), sans copie.
//! 6. **Seat** (`wl_seat`) : le groupe de périphériques d'entrée d'un
//!    utilisateur. Il annonce ses **capacités** (clavier, pointeur) ; le
//!    client crée alors un `wl_keyboard` et un `wl_pointer` pour en recevoir
//!    les événements. Chaque événement d'entrée porte un **sérial**, numéro
//!    que le client doit renvoyer pour prouver qu'une requête (ouvrir un menu
//!    avec grab, par exemple) répond bien à une action récente de
//!    l'utilisateur.
//! 7. **Boucle d'événements** : on lit le socket, on distribue chaque
//!    événement à l'objet concerné, et on recommence.
//!
//! La crate `wayland-client` fournit les objets bruts (**proxies**, comme
//! `WlSurface`) et le trait `Dispatch` : pour chaque type d'objet, le client
//! doit dire quoi faire de ses événements. `smithay-client-toolkit` (SCTK)
//! fournit par-dessus des aides prêtes (fenêtre, popup, layer, verrouillage,
//! seat, sorties, mémoire partagée) : il implémente `Dispatch` à notre place
//! et appelle des méthodes de plus haut niveau, regroupées en traits
//! `…Handler` (`WindowHandler::configure`, `KeyboardHandler::press_key`…).
//! Le programme tient tout son état dans une seule structure `App` et
//! implémente ces traits pour elle (fin du fichier). SCTK répond aussi seul
//! au `configure` (`ack_configure`) avant d'appeler nos méthodes.
//!
//! La boucle d'événements est celle de **calloop** : une boucle qui surveille
//! des sources (ici le socket Wayland, via `WaylandSource`) et appelle leur
//! traitement quand elles sont prêtes, avec un délai maximal pour reprendre
//! la main.
//!
//! ## Notions Rust rencontrées
//!
//! `use` et chemins de modules, `#[derive]`, `Option`/`Result` et `?`,
//! `match` et motifs (`if let`, `let … else`), fermeture qui capture une
//! variable par emprunt mutable, `enum` à données, traits implémentés pour
//! `App` (`impl Trait for App`), emprunts `&`/`&mut`, itérateurs chaînés,
//! macros (`format!`, `writeln!`, `matches!` et les macros de délégation de
//! SCTK).

// `use` importe des noms d'autres modules ou crates pour les écrire sans
// leur chemin complet ; les accolades regroupent plusieurs noms d'un même
// chemin. `std::io::Write` est un trait : ses méthodes (dont `flush`, et
// celle qu'utilise `writeln!`) ne sont appelables que s'il est importé.
use std::{io::Write, time::Duration};

// Les briques de SCTK : un « état » par globale liée (`CompositorState`,
// `SeatState`, `OutputState`, `Shm`…) et le trait `…Handler` correspondant,
// que `App` implémente plus bas pour recevoir les événements.
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{calloop::EventLoop, calloop_wayland_source::WaylandSource},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    session_lock::{
        SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
        SessionLockSurfaceConfigure,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgPositioner, XdgShell, XdgSurface,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
// Les objets Wayland bruts (proxies générés depuis les fichiers XML du
// protocole) : `wl_surface::WlSurface`, `wl_seat::WlSeat`, etc.
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, QueueHandle,
};

/// Écrit une ligne d'événement et la vide immédiatement (le test lit en direct).
///
/// `&str` est une chaîne empruntée : la fonction lit le texte sans en
/// prendre possession. `lock()` réserve la sortie standard le temps de
/// l'écriture. `let _ =` ignore volontairement le `Result` renvoyé : un
/// échec d'écriture (journal fermé) ne doit pas arrêter le client. Le
/// `flush` est indispensable : les scripts attendent la ligne dans le
/// fichier pendant que le client tourne encore.
fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// Options de la ligne de commande, une fois analysées.
///
/// `#[derive(Debug)]` est un attribut qui demande au compilateur d'écrire
/// lui-même l'implémentation du trait `Debug` (affichage `{:?}`). Les champs
/// `Option<…>` valent `None` quand l'option n'a pas été donnée : on applique
/// alors un défaut au moment de créer la surface.
#[derive(Debug)]
struct Args {
    /// Sous-commande `layer` : surface layer-shell au lieu d'une fenêtre.
    layer_mode: bool,
    /// Sous-commande `lock` : verrouillage de session.
    lock_mode: bool,
    title: String,
    /// Couleur de remplissage, 0xRRGGBB.
    color: u32,
    /// Taille demandée (largeur, hauteur) ; le compositeur peut l'imposer autrement.
    size: (u32, u32),
    maximize: bool,
    fullscreen: bool,
    /// Ouvrir un menu (popup) sur clic gauche.
    popup: bool,
    layer: Option<Layer>,
    /// Bords auxquels la surface layer-shell s'accroche (ensemble de bits).
    anchor: Anchor,
    /// Zone exclusive : marge que les fenêtres ne doivent pas recouvrir.
    exclusive: i32,
    keyboard: Option<KeyboardInteractivity>,
}

/// Analyse `std::env::args()` : sous-commande, puis options `--nom valeur`.
///
/// Renvoie `Result<Args, String>` : `Ok(args)` en cas de succès, `Err(message)`
/// sinon ; `main` affiche le message et quitte avec le code 2. L'opérateur
/// `?` placé après une expression qui produit un `Result` renvoie
/// immédiatement l'erreur à l'appelant, ce qui évite d'imbriquer les tests.
fn parse_args() -> Result<Args, String> {
    // Étape 1 : valeurs par défaut. `skip(1)` saute le nom du programme ;
    // `it` est un itérateur qu'on consommera argument par argument.
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        title: "waystep-testclient".into(),
        color: 0x3a7d44,
        size: (300, 200),
        layer_mode: false,
        lock_mode: false,
        maximize: false,
        fullscreen: false,
        popup: false,
        layer: None,
        anchor: Anchor::empty(),
        exclusive: 0,
        keyboard: None,
    };
    // Étape 2 : la sous-commande. `match` compare la valeur à chaque motif
    // dans l'ordre ; `_` attrape tout le reste. `as_deref()` transforme
    // `Option<String>` en `Option<&str>` pour comparer à des littéraux.
    match it.next().as_deref() {
        Some("window") => {}
        Some("layer") => a.layer_mode = true,
        Some("lock") => a.lock_mode = true,
        _ => return Err("usage : waystep-testclient window|layer|lock [options]".into()),
    }
    // Étape 3 : les options. `while let` boucle tant que le motif
    // `Some(opt)` correspond, c'est-à-dire tant qu'il reste des arguments.
    while let Some(opt) = it.next() {
        // Fermeture (fonction anonyme `|| …`) qui lit l'argument suivant comme
        // valeur de l'option. Elle capture `it` par emprunt mutable (elle
        // avance l'itérateur), d'où le `let mut`. `ok_or` change un `None`
        // (valeur manquante) en erreur explicite.
        let mut value = || it.next().ok_or(format!("{opt} attend une valeur"));
        match opt.as_str() {
            "--title" => a.title = value()?,
            "--color" => a.color = u32::from_str_radix(&value()?, 16).map_err(|e| e.to_string())?,
            "--size" => {
                let v = value()?;
                let (w, h) = v.split_once('x').ok_or("--size LxH")?;
                a.size = (
                    w.parse().map_err(|_| "--size LxH")?,
                    h.parse().map_err(|_| "--size LxH")?,
                );
            }
            "--maximize" => a.maximize = true,
            "--fullscreen" => a.fullscreen = true,
            "--popup" => a.popup = true,
            "--layer" => {
                a.layer = Some(match value()?.as_str() {
                    "background" => Layer::Background,
                    "bottom" => Layer::Bottom,
                    "top" => Layer::Top,
                    "overlay" => Layer::Overlay,
                    other => return Err(format!("couche inconnue : {other}")),
                })
            }
            // Les bords se cumulent : `|=` ajoute chaque bit à l'ensemble.
            "--anchor" => {
                for side in value()?.split(',') {
                    a.anchor |= match side {
                        "top" => Anchor::TOP,
                        "bottom" => Anchor::BOTTOM,
                        "left" => Anchor::LEFT,
                        "right" => Anchor::RIGHT,
                        other => return Err(format!("bord inconnu : {other}")),
                    };
                }
            }
            "--exclusive" => a.exclusive = value()?.parse().map_err(|_| "--exclusive N")?,
            "--keyboard" => {
                a.keyboard = Some(match value()?.as_str() {
                    "none" => KeyboardInteractivity::None,
                    "exclusive" => KeyboardInteractivity::Exclusive,
                    "ondemand" => KeyboardInteractivity::OnDemand,
                    other => return Err(format!("mode clavier inconnu : {other}")),
                })
            }
            other => return Err(format!("option inconnue : {other}")),
        }
    }
    Ok(a)
}

/// La surface principale du client, selon la sous-commande.
///
/// Un `enum` Rust est un type somme : une valeur est exactement l'une des
/// variantes, et chaque variante transporte ses propres données. Le
/// compilateur oblige ensuite chaque `match` à traiter toutes les variantes.
enum Main {
    /// Fenêtre ordinaire (rôle `xdg_toplevel`).
    Window(Window),
    /// Surface layer-shell (barre, fond d'écran, lanceur).
    Layer(LayerSurface),
    /// Verrouillage de session. La surface de verrouillage n'existe qu'après
    /// l'événement `locked` : d'où l'`Option`, `None` jusque-là.
    Lock {
        lock: SessionLock,
        surface: wl_surface::WlSurface,
        lock_surface: Option<SessionLockSurface>,
    },
}

impl Main {
    /// La `wl_surface` sous-jacente, pour reconnaître à quelle surface
    /// s'adresse un événement clavier ou pointeur (principale ou popup).
    ///
    /// `&self` emprunte la valeur en lecture ; la référence renvoyée vit
    /// aussi longtemps que cet emprunt. `..` dans un motif ignore les autres
    /// champs.
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Main::Window(w) => w.wl_surface(),
            Main::Layer(l) => l.wl_surface(),
            Main::Lock { surface, .. } => surface,
        }
    }
}

/// Tout l'état du client. SCTK passe `&mut App` à chaque méthode `…Handler`,
/// ce qui donne un accès en écriture à l'état sans variable globale.
struct App {
    /// Suivi des globales annoncées par le compositeur (registre).
    registry: RegistryState,
    /// Seats et leurs capacités (clavier, pointeur).
    seat: SeatState,
    /// Sorties (écrans) annoncées ; le verrouillage prend la première.
    outputs: OutputState,
    /// Globale `wl_shm` (mémoire partagée).
    shm: Shm,
    /// Réserve de mémoire partagée où l'on découpe les tampons de pixels.
    pool: SlotPool,
    /// Globale `wl_compositor`, qui crée les surfaces.
    compositor: CompositorState,
    /// xdg-shell, pour les fenêtres et les popups ; absent en mode `lock`, et
    /// en mode `layer` si le compositeur ne le propose pas.
    xdg: Option<XdgShell>,
    main: Main,
    /// Taille courante de la surface principale.
    size: (u32, u32),
    color: u32,
    /// Un premier `configure` a été reçu.
    configured: bool,
    /// Option `--popup` : un clic gauche ouvre un menu.
    want_popup: bool,
    /// Le menu ouvert et sa taille, s'il y en a un.
    popup: Option<(Popup, (u32, u32))>,
    /// Le seat, nécessaire pour le grab de la popup.
    wl_seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    /// Demande d'arrêt : la boucle de `main` s'arrête au tour suivant.
    exit: bool,
}

impl App {
    /// Remplit `surface` d'une couleur unie à la taille `(w, h)` et la commite.
    ///
    /// C'est la réponse du client à chaque `configure` : réserver un tampon
    /// dans la mémoire partagée, y écrire les pixels, signaler la zone
    /// modifiée (`damage_buffer`), attacher le tampon et valider (`commit`).
    /// Le compositeur n'affiche la surface qu'après ce commit. `&mut self`
    /// est nécessaire parce que la réserve `pool` est modifiée.
    fn paint(&mut self, surface: &wl_surface::WlSurface, (w, h): (u32, u32), color: u32) {
        // Une taille nulle (le compositeur laisse le client choisir) donnerait
        // un tampon vide, refusé : on garde au moins 1×1.
        let (w, h) = (w.max(1), h.max(1));
        // `let … else` : si le motif `Ok(…)` ne correspond pas, on exécute
        // le bloc `else`, qui doit sortir de la fonction. Le format ARGB8888
        // occupe 4 octets par pixel, d'où la largeur de ligne `w * 4`.
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
        else {
            emit("error buffer");
            return;
        };
        // Pixel opaque (alpha 0xff) en petit-boutiste, l'ordre attendu par
        // `wl_shm` ; recopié dans chaque groupe de 4 octets du tampon.
        let px = (0xff00_0000 | color).to_le_bytes();
        for chunk in canvas.chunks_exact_mut(4) {
            chunk.copy_from_slice(&px);
        }
        surface.damage_buffer(0, 0, w as i32, h as i32);
        if buffer.attach_to(surface).is_ok() {
            surface.commit();
        }
    }

    /// Ouvre un menu (popup xdg) de 120×80 au point cliqué `at`, avec grab.
    ///
    /// Une popup est une surface rattachée à un parent et placée par un
    /// **positionneur** (rectangle d'ancrage, coin d'ancrage, direction). Le
    /// **grab** demande au compositeur de diriger clavier et pointeur vers le
    /// menu et de le fermer (`popup_done`) sur un clic ailleurs ; il exige le
    /// `serial` du clic qui a déclenché l'ouverture. C'est ce comportement
    /// que testent les sections « Menus » de `features.sh`.
    fn open_popup(&mut self, qh: &QueueHandle<Self>, at: (f64, f64), serial: u32) {
        // Sans xdg-shell ni seat, pas de menu possible : on abandonne.
        let (Some(xdg), Some(seat)) = (&self.xdg, &self.wl_seat) else {
            return;
        };
        // Positionneur : ancré sur un rectangle de 1×1 au point cliqué, le menu
        // s'étend vers le bas et la droite.
        let Ok(positioner) = XdgPositioner::new(xdg) else {
            return;
        };
        let size = (120, 80);
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(at.0 as i32, at.1 as i32, 1, 1);
        positioner.set_anchor(
            smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner::Anchor::TopLeft,
        );
        positioner.set_gravity(
            smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner::Gravity::BottomRight,
        );
        // Le grab doit précéder le premier commit de la popup (Popup::new de
        // SCTK commite aussitôt : on construit donc la surface à la main).
        let surface = self.compositor.create_surface(qh);
        // Parent : la fenêtre, ou la surface layer-shell (rattachée ensuite).
        let parent = match &self.main {
            Main::Window(window) => Some(window.xdg_surface()),
            Main::Layer(_) | Main::Lock { .. } => None,
        };
        let Ok(popup) = Popup::from_surface(parent, &positioner, qh, surface, xdg) else {
            emit("error popup");
            return;
        };
        // Une surface layer-shell n'est pas une surface xdg : le protocole
        // layer-shell a sa propre requête pour adopter la popup.
        if let Main::Layer(layer) = &self.main {
            layer.get_popup(popup.xdg_popup());
        }
        // Grab puis premier commit ; le compositeur répondra par un
        // `configure` (voir `PopupHandler::configure`) qui la fera dessiner.
        popup.xdg_popup().grab(seat, serial);
        popup.wl_surface().commit();
        self.popup = Some((popup, size));
        emit("popup-opened");
    }
}

/// Sous-commandes `globals` et `sandbox` (fichier `sandbox.rs`). `mod` déclare
/// un module enfant ; ses éléments marqués `pub` sont visibles ici.
mod sandbox;

/// Point d'entrée : connexion, choix du rôle de la surface, puis boucle
/// d'événements jusqu'à la fermeture, une erreur ou une erreur de protocole.
fn main() {
    // Étape 1 : sous-commandes de diagnostic, sans fenêtre (voir sandbox.rs).
    match std::env::args().nth(1).as_deref() {
        Some("globals") => return sandbox::print_globals(),
        Some("sandbox") => return sandbox::run_sandboxed(),
        _ => {}
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    // Étape 2 : connexion au compositeur (socket `WAYLAND_DISPLAY`) et lecture
    // du registre. `registry_queue_init` fait un aller-retour complet : à son
    // retour, `globals` contient toutes les globales annoncées. La file
    // d'événements `queue` recevra la suite ; `qh` (son « handle ») est passé
    // à chaque création d'objet pour dire dans quelle file ses événements
    // arriveront. `expect` arrête le programme avec ce message si le
    // `Result` est une erreur : acceptable pour un outil de test.
    let conn = Connection::connect_to_env().expect("connexion Wayland");
    let (globals, queue) = registry_queue_init(&conn).expect("registre");
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm");
    let surface = compositor.create_surface(&qh);

    // Étape 3 : donner un rôle à la surface. Un `if` est une expression en
    // Rust : chaque branche produit le couple (surface principale, xdg-shell
    // éventuel). Une globale absente (`error no-…`, code 3) permet au script
    // de distinguer « non géré » d'un plantage.
    let (main, xdg) = if args.lock_mode {
        // Verrouillage : la demande part tout de suite ; la surface de
        // verrouillage sera créée à la réception de `locked`.
        let state = SessionLockState::new(&globals, &qh);
        let Ok(lock) = state.lock(&qh) else {
            emit("error no-session-lock");
            std::process::exit(3);
        };
        (
            Main::Lock {
                lock,
                surface,
                lock_surface: None,
            },
            None,
        )
    } else if args.layer_mode {
        // Layer-shell : couche, bords d'ancrage, taille (0 = « étirer entre
        // les bords ancrés »), zone exclusive et accès au clavier, puis un
        // premier commit sans tampon pour obtenir le `configure`.
        let Ok(layer_shell) = LayerShell::bind(&globals, &qh) else {
            emit("error no-layer-shell");
            std::process::exit(3);
        };
        let layer = layer_shell.create_layer_surface(
            &qh,
            surface,
            args.layer.unwrap_or(Layer::Top),
            Some(args.title.clone()),
            None,
        );
        layer.set_anchor(args.anchor);
        layer.set_size(args.size.0, args.size.1);
        layer.set_exclusive_zone(args.exclusive);
        layer.set_keyboard_interactivity(args.keyboard.unwrap_or(KeyboardInteractivity::None));
        layer.commit();
        // xdg-shell reste utile pour les menus (`--popup`) d'une barre.
        let xdg = XdgShell::bind(&globals, &qh).ok();
        (Main::Layer(layer), xdg)
    } else {
        // Fenêtre : titre, app_id (identifiant d'application, qui sert à
        // Waystep pour les appicons et le dock), décorations côté serveur
        // demandées, états initiaux, puis premier commit sans tampon.
        let xdg = XdgShell::bind(&globals, &qh).expect("xdg_wm_base");
        let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
        window.set_title(args.title.clone());
        window.set_app_id("waystep-testclient");
        if args.maximize {
            window.set_maximized();
        }
        if args.fullscreen {
            window.set_fullscreen(None);
        }
        window.commit();
        (Main::Window(window), Some(xdg))
    };

    // Étape 4 : l'état complet. Les `…State::new` lient les globales seat et
    // output et commencent à suivre leurs annonces. `shm` est déplacé dans
    // `App` après avoir servi à créer la réserve : en Rust, une valeur n'a
    // qu'un propriétaire, et l'ordre des champs dans le littéral le permet.
    let mut app = App {
        registry: RegistryState::new(&globals),
        seat: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        pool: SlotPool::new(256 * 256 * 4, &shm).expect("pool"),
        shm,
        compositor,
        xdg,
        main,
        size: args.size,
        color: args.color,
        configured: false,
        want_popup: args.popup,
        popup: None,
        wl_seat: None,
        keyboard: None,
        pointer: None,
        exit: false,
    };
    // Étape 5 : boucle calloop. `WaylandSource` branche la connexion sur la
    // boucle : quand le socket est lisible, les événements sont lus et
    // distribués aux méthodes `…Handler` d'`App`. `conn` est déplacé dans la
    // source ; on garde une copie (`clone` d'une connexion partage la même
    // connexion) pour interroger les erreurs de protocole.
    let mut event_loop: EventLoop<App> = EventLoop::try_new().expect("boucle");
    let watch = conn.clone();
    WaylandSource::new(conn, queue)
        .insert(event_loop.handle())
        .expect("source Wayland");
    // Chaque tour attend au plus 100 ms. Une erreur de protocole (le
    // compositeur a tué la connexion, par exemple par « Tuer l'application »)
    // est écrite dans le journal, que `features.sh` attend sous la forme
    // `protocol-error`.
    while !app.exit {
        if let Err(err) = event_loop.dispatch(Duration::from_millis(100), &mut app) {
            emit(&format!("error {err}"));
            break;
        }
        if let Some(err) = watch.protocol_error() {
            emit(&format!(
                "protocol-error {} {}",
                err.object_interface, err.message
            ));
            break;
        }
    }
    emit("exit");
}

/// Événements de la fenêtre xdg (`xdg_toplevel`).
///
/// `impl WindowHandler for App` : `App` implémente le trait (l'interface)
/// que SCTK appelle pour une fenêtre. Un trait déclare des méthodes ; le
/// type qui l'implémente fournit leur corps. Les paramètres `_` sont reçus
/// mais inutilisés.
impl WindowHandler for App {
    /// Le compositeur demande la fermeture (bouton fermer, `wlrctl … close`).
    /// On obéit et on quitte.
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        emit("close");
        self.exit = true;
    }

    /// Le compositeur impose taille et états. On journalise une ligne
    /// `configure L H maximized=… fullscreen=… activated=… ssd=… tiled=…`,
    /// puis on redessine à la nouvelle taille.
    ///
    /// `new_size` vaut `(None, None)` quand le compositeur laisse le client
    /// choisir : on garde alors la taille courante. `tiled` résume les bords
    /// collés (ancrage aux bords d'écran) en 4 lettres L, R, T, B ou `-`.
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        c: WindowConfigure,
        _: u32,
    ) {
        if let (Some(w), Some(h)) = c.new_size {
            self.size = (w.get(), h.get());
        }
        // Itérateur chaîné : pour chaque couple (drapeau, lettre), `map`
        // produit la lettre ou `-`, et `collect` assemble le tout en `String`.
        // `|(f, l)| …` est une fermeture qui déstructure le couple ; `*`
        // déréférence les valeurs empruntées par `iter()`.
        use smithay_client_toolkit::reexports::csd_frame::WindowState as S;
        let tiled: String = [
            (S::TILED_LEFT, 'L'),
            (S::TILED_RIGHT, 'R'),
            (S::TILED_TOP, 'T'),
            (S::TILED_BOTTOM, 'B'),
        ]
        .iter()
        .map(|(f, l)| if c.state.contains(*f) { *l } else { '-' })
        .collect();
        // `ssd` (server-side decorations) : vrai si Waystep dessine la barre
        // de titre lui-même. `matches!` teste un motif et rend un booléen.
        emit(&format!(
            "configure {} {} maximized={} fullscreen={} activated={} ssd={} tiled={}",
            self.size.0,
            self.size.1,
            c.is_maximized(),
            c.is_fullscreen(),
            c.is_activated(),
            matches!(
                c.decoration_mode,
                smithay_client_toolkit::shell::xdg::window::DecorationMode::Server
            ),
            tiled
        ));
        self.configured = true;
        // `paint` emprunte `self` en écriture : on clone d'abord la surface
        // (un proxy Wayland se clone à faible coût, c'est une référence au
        // même objet) pour ne pas garder en même temps un emprunt de `window`.
        let surface = window.wl_surface().clone();
        self.paint(&surface, self.size, self.color);
    }
}

/// Événements du menu (popup xdg) ouvert par `open_popup`.
impl PopupHandler for App {
    /// Position et taille du menu, choisies par le compositeur d'après le
    /// positionneur ; le menu est peint en rouge (0xd04040), couleur que
    /// les scripts cherchent dans les captures.
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        c: PopupConfigure,
    ) {
        emit(&format!(
            "popup-configure {} {} {} {}",
            c.position.0, c.position.1, c.width, c.height
        ));
        let surface = popup.wl_surface().clone();
        self.paint(&surface, (c.width as u32, c.height as u32), 0xd04040);
    }

    /// Le compositeur a fermé le menu (clic ailleurs : fin du grab). On
    /// l'oublie, ce qui détruit l'objet et permet d'en rouvrir un.
    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup) {
        emit("popup-done");
        self.popup = None;
    }
}

/// Événements de la surface layer-shell.
impl LayerShellHandler for App {
    /// Le compositeur a retiré la surface (sortie disparue, par exemple).
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        emit("layer-closed");
        self.exit = true;
    }

    /// Taille imposée. Une dimension à 0 signifie « au choix du client » :
    /// on garde alors celle demandée par `--size`. Pour une surface ancrée
    /// à deux bords opposés, le compositeur donne la dimension étirée
    /// (`layer-configure 1280 30` pour une barre en haut).
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        let w = if c.new_size.0 == 0 {
            self.size.0
        } else {
            c.new_size.0
        };
        let h = if c.new_size.1 == 0 {
            self.size.1
        } else {
            c.new_size.1
        };
        self.size = (w, h);
        emit(&format!("layer-configure {w} {h}"));
        self.configured = true;
        let surface = layer.wl_surface().clone();
        self.paint(&surface, self.size, self.color);
    }
}

/// Événements du verrouillage de session (ext-session-lock).
///
/// Le déroulé du protocole : le client demande le verrou ; le compositeur
/// masque tout et répond `locked` ; le client crée alors une surface de
/// verrouillage par sortie (ici, seulement la première) ; le compositeur la
/// configure à la taille de l'écran. `unlock` (touche `u`) rend la main.
impl SessionLockHandler for App {
    /// Verrou accordé : création de la surface de verrouillage sur la
    /// première sortie connue.
    fn locked(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: SessionLock) {
        emit("locked");
        let Some(output) = self.outputs.outputs().next() else {
            emit("error no-output");
            return;
        };
        // `&mut self.main` : emprunt mutable de la variante pour remplir son
        // champ `lock_surface` ; `*lock_surface = …` écrit à travers la
        // référence.
        if let Main::Lock {
            lock,
            surface,
            lock_surface,
        } = &mut self.main
        {
            *lock_surface = Some(lock.create_lock_surface(surface.clone(), &output, qh));
        }
    }

    /// Le verrou est refusé ou a pris fin côté compositeur.
    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        emit("lock-finished");
        self.exit = true;
    }

    /// Taille de la surface de verrouillage (celle de la sortie), puis dessin.
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        c: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        emit(&format!("lock-configure {} {}", c.new_size.0, c.new_size.1));
        self.size = c.new_size;
        let wl = surface.wl_surface().clone();
        self.paint(&wl, self.size, self.color);
    }
}

/// Événements propres aux surfaces (échelle, rotation, rappel de trame,
/// entrée et sortie d'un écran). Le trait les impose, mais un client de
/// couleur unie n'en a pas besoin : corps vides.
impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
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

/// Sorties (écrans). SCTK tient la liste à jour dans `OutputState` ; on
/// n'ajoute rien, mais `output_state` doit lui donner accès à ce champ.
impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

/// Seat : on retient le `wl_seat` (pour le grab des menus) et on crée le
/// clavier et le pointeur dès que le seat annonce ces capacités.
impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.wl_seat = Some(seat);
    }
    /// Nouvelle capacité : un seul clavier et un seul pointeur sont créés,
    /// même si l'annonce se répète. `.ok()` change le `Result` en `Option`
    /// (erreur ignorée : le test le verra par l'absence d'événements).
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        self.wl_seat = Some(seat.clone());
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seat.get_keyboard(qh, &seat, None).ok();
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat.get_pointer(qh, &seat).ok();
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

/// Clavier. Le **focus clavier** est la surface qui reçoit les touches ; le
/// compositeur l'annonce par `enter` et `leave`. On note si c'est la surface
/// principale (`main`) ou une autre (le menu, `popup`) : c'est ce que les
/// tests vérifient (menu, lanceur exclusif, verrouillage, Alt-Tab…).
impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        let which = if surface == self.main.wl_surface() {
            "main"
        } else {
            "popup"
        };
        emit(&format!("keyboard-enter {which}"));
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        let which = if surface == self.main.wl_surface() {
            "main"
        } else {
            "popup"
        };
        emit(&format!("keyboard-leave {which}"));
    }
    /// Touche enfoncée : on écrit le texte produit (selon la disposition
    /// clavier, ce qui permet de tester AZERTY/QWERTY) ou, à défaut, le nom
    /// du keysym. En mode `lock`, `u` déverrouille et quitte.
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        // `unwrap_or_else` prend une fermeture appelée seulement si `utf8`
        // vaut `None` (touche sans texte, comme Échap).
        let key = event.utf8.unwrap_or_else(|| format!("{:?}", event.keysym));
        emit(&format!("key {key}"));
        if let Main::Lock { lock, .. } = &self.main {
            if key == "u" {
                lock.unlock();
                emit("unlocked");
                self.exit = true;
            }
        }
    }
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
    }
}

/// Pointeur. Wayland groupe les événements du pointeur en **trames**
/// (`frame`) ; SCTK les livre ensemble dans `events`.
impl PointerHandler for App {
    /// Seuls les appuis de bouton sont journalisés : `popup-click` dans le
    /// menu, `click X Y BOUTON` (coordonnées locales à la surface, bouton en
    /// hexadécimal) dans la surface principale. Un clic gauche (code Linux
    /// `BTN_LEFT` = 0x110) ouvre le menu si `--popup` est actif et qu'aucun
    /// menu n'est déjà ouvert ; le `serial` de l'appui sert au grab.
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            // `let … else` avec `continue` : on ne garde que les appuis.
            let PointerEventKind::Press { button, serial, .. } = e.kind else {
                continue;
            };
            // `is_some_and` : vrai si l'`Option` contient un menu dont la
            // surface est celle de l'événement.
            let on_popup = self
                .popup
                .as_ref()
                .is_some_and(|(p, _)| p.wl_surface() == &e.surface);
            if on_popup {
                emit("popup-click");
            } else if &e.surface == self.main.wl_surface() {
                emit(&format!(
                    "click {} {} {button:x}",
                    e.position.0 as i32, e.position.1 as i32
                ));
                if self.want_popup && button == 0x110 && self.popup.is_none() {
                    self.open_popup(qh, e.position, serial);
                }
            }
        }
    }
}

/// Mémoire partagée : SCTK a besoin d'accéder à la globale `wl_shm`.
impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

/// Registre : donne à SCTK l'accès au `RegistryState` et lui indique quels
/// états doivent apprendre l'arrivée ou le départ de globales après le
/// démarrage (sorties et seats branchés à chaud).
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

// Macros de délégation de SCTK : elles écrivent les `impl Dispatch<…> for
// App` exigés par `wayland-client`. `delegate_registry!` traite les
// événements du registre ; `delegate_dispatch2!` couvre d'un coup tous les
// autres objets créés par SCTK, en transmettant chaque événement aux données
// associées à l'objet, qui appellent ensuite les méthodes `…Handler`
// ci-dessus.
delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);
