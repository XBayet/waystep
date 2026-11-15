// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend TTY : Waystep pilote directement l'écran (DRM/KMS) et les
//! périphériques d'entrée (libinput), via une session libseat.
//!
//! Version réduite du backend `udev` d'anvil (Smithay, MIT) : un seul GPU (le
//! GPU principal), toutes ses sorties, branchement à chaud des écrans,
//! changement de console virtuelle, dmabuf pour les clients accélérés.
//!
//! # Place dans l'ensemble
//!
//! Waystep a deux backends : celui-ci, utilisé quand on le lance depuis une
//! console texte (TTY), et `winit.rs`, utilisé quand il tourne dans une
//! fenêtre d'une autre session graphique (mode « imbriqué »). `main.rs`
//! choisit l'un ou l'autre au démarrage. Le reste du compositeur (fenêtres,
//! dock, menus) ne dépend pas du backend : il fournit des éléments à
//! dessiner (`render.rs`) et reçoit des événements d'entrée (`input.rs`).
//!
//! # Notions système rencontrées
//!
//! - **TTY / console virtuelle (VT)** : les consoles texte de Linux
//!   (Ctrl+Alt+F1…F12). Une seule est affichée à la fois ; quand
//!   l'utilisateur en change, Waystep perd l'accès à l'écran et aux entrées
//!   et doit s'arrêter de dessiner jusqu'à son retour.
//! - **libseat** : bibliothèque qui négocie avec `seatd` ou `logind` l'accès
//!   aux périphériques (GPU, clavier, souris) sans que Waystep tourne en
//!   root. Elle ouvre les fichiers `/dev/dri/cardN` et `/dev/input/eventN`
//!   pour nous et prévient quand la session est suspendue ou reprise.
//! - **siège (seat)** : ensemble écran + clavier + souris attribué à un
//!   utilisateur (en général `seat0`).
//! - **DRM/KMS** : interface du noyau pour piloter la carte graphique. KMS
//!   (« kernel mode setting ») règle la résolution et affiche des images ;
//!   un **CRTC** est le circuit qui balaie une image vers un **connecteur**
//!   (HDMI, DisplayPort, eDP…). Un écran branché = un connecteur relié à un
//!   CRTC.
//! - **plans (planes)** : couches matérielles qu'un CRTC superpose (plan
//!   principal, curseur, overlays) ; Smithay peut y placer directement des
//!   tampons de clients pour éviter une copie.
//! - **vblank** : instant où l'écran a fini d'afficher une image. Le noyau
//!   nous le signale ; c'est le signal pour préparer l'image suivante.
//! - **GBM** (« generic buffer management ») : alloue des tampons en mémoire
//!   vidéo que le GPU peut à la fois dessiner (rendu OpenGL via EGL) et
//!   afficher (scanout).
//! - **EGL / GLES** : EGL relie OpenGL ES au matériel ; `GlesRenderer` est le
//!   moteur de rendu de Smithay qui dessine les fenêtres avec OpenGL ES.
//! - **dmabuf** : tampon de mémoire vidéo partagé par descripteur de
//!   fichier. Un client accéléré (jeu, navigateur) dessine dans un dmabuf et
//!   le passe au compositeur sans copie.
//! - **udev** : service qui signale l'ajout et le retrait de périphériques
//!   (ici : un écran branché ou débranché).
//! - **boucle d'événements calloop** : Waystep est mono-thread ; chaque
//!   source (libinput, DRM, session, udev, minuteries) est inscrite dans la
//!   boucle avec une fermeture appelée quand la source a quelque chose.
//!
//! # Rendu à la demande
//!
//! Plutôt que de redessiner 60 fois par seconde sans fin, chaque écran est
//! redessiné quand quelque chose a changé. Après une trame réellement
//! envoyée, le vblank relance le rendu suivant ; si Smithay constate que
//! rien n'a changé (`is_empty`), l'écran passe « au repos » (`idle`) et
//! n'est réveillé que par [`wake`] (appelé par les autres modules après une
//! entrée, un commit de client, un menu…) ou par un sondage lent
//! ([`IDLE_POLL`]) servant de filet de sécurité. Cela économise le GPU et la
//! batterie.
//!
//! # Notions Rust rencontrées
//!
//! - `type Alias = …;` : nom court pour un type générique long.
//! - `Rc<RefCell<…>>` : valeur partagée entre plusieurs propriétaires
//!   (ici `UdevData` et les fermetures des minuteries), modifiable via
//!   `borrow_mut()` même à travers une référence partagée. `Rc` compte les
//!   références (mono-thread) ; `RefCell` vérifie les emprunts à l'exécution.
//! - `unsafe { … }` : bloc où le programmeur garantit lui-même une règle que
//!   le compilateur ne peut pas vérifier (ici : appels à des API C d'EGL).
//! - `let … else { return; }` : déstructure une valeur ou sort aussitôt.
//! - `Option::take()` : sort la valeur d'un `Option` en y laissant `None`,
//!   pour l'emprunter le temps d'une opération (voir [`render_surface`]).

// Dans cette section, on importe les types utilisés. `use` rend un nom
// accessible sans son chemin complet ; les accolades regroupent plusieurs
// noms d'un même module.
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::{
            dmabuf::Dmabuf,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Fourcc,
        },
        drm::{
            compositor::FrameFlags,
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, NodeType,
        },
        egl::{EGLContext, EGLDisplay},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{gles::GlesRenderer, ImportDma, ImportMemWl},
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev::{self, UdevBackend, UdevEvent},
    },
    delegate_dmabuf,
    output::{Mode as WlMode, Output, PhysicalProperties, Scale},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop, LoopHandle, RegistrationToken,
        },
        drm::{
            control::{connector, crtc, ModeTypeFlags},
            Device as BasicDevice,
        },
        input::{self, DeviceCapability, Libinput},
        rustix::fs::OFlags,
        wayland_server::backend::GlobalId,
    },
    utils::{DeviceFd, Transform},
    wayland::dmabuf::{
        DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier,
    },
};
use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};

use crate::{render, CalloopData, Waystep};

// Alias de types : les types DRM de Smithay sont génériques (paramétrés par
// l'allocateur, l'exportateur, des données utilisateur `()` et le type de
// descripteur). On les fixe une fois ici pour alléger les signatures.
/// Allocateur de tampons GBM sur le descripteur du GPU.
type Allocator = GbmAllocator<DrmDeviceFd>;
/// Transforme un tampon GBM en « framebuffer » DRM affichable.
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
/// Gestionnaire de toutes les sorties du GPU (pause, reprise, création).
type Manager = DrmOutputManager<Allocator, Exporter, (), DrmDeviceFd>;
/// Une sortie DRM : un CRTC et sa chaîne de tampons, prête à recevoir des trames.
type Surface = DrmOutput<Allocator, Exporter, (), DrmDeviceFd>;

/// Formats de tampon d'écran, par ordre de préférence (8 bits : le plus compatible).
const COLOR_FORMATS: [Fourcc; 2] = [Fourcc::Argb8888, Fourcc::Abgr8888];

/// Un écran actif : l'objet `Output` vu par le reste de Waystep et par les
/// clients, et la sortie DRM qui l'affiche réellement.
struct OutputSurface {
    /// Sortie au sens Smithay/Wayland (nom, mode, échelle, position).
    output: Output,
    /// Côté matériel : CRTC, tampons et envoi des trames.
    drm_output: Surface,
    /// Global `wl_output` annoncé aux clients ; à retirer au débranchement.
    global: GlobalId,
    /// Modes proposés par l'écran.
    modes: Vec<smithay::reexports::drm::control::Mode>,
}

/// État du backend TTY, rangé dans `Waystep::udev` (un `Option` : `None` en
/// mode imbriqué). Possède la session, le GPU, le moteur de rendu et la
/// liste des écrans.
pub struct UdevData {
    /// Session libseat : ouvre les périphériques et change de console.
    session: LibSeatSession,
    /// Contexte libinput, suspendu et repris avec la session.
    libinput: Libinput,
    /// Nœud DRM du GPU (identifie le périphérique dans les événements udev).
    node: DrmNode,
    /// Moteur de rendu OpenGL ES ; public car `screencopy` et d'autres
    /// modules l'empruntent.
    pub renderer: GlesRenderer,
    /// Gestionnaire des sorties DRM du GPU.
    manager: Manager,
    /// Mémorise les connecteurs vus, pour déduire branchements et débranchements.
    scanner: DrmScanner,
    /// Écrans actifs, indexés par leur CRTC.
    surfaces: HashMap<crtc::Handle, OutputSurface>,
    /// Poignée sur la boucle d'événements, pour y inscrire des minuteries.
    /// `'static` : la boucle vit jusqu'à la fin du programme.
    loop_handle: LoopHandle<'static, CalloopData>,
    /// Faux tant qu'une autre console virtuelle est affichée : on ne rend rien.
    active: bool,
    /// Rendu programmé de chaque écran (un seul à la fois : sinon chaque
    /// changement de mode ou de console en ajouterait un) et son échéance.
    scheduled: Rc<RefCell<HashMap<crtc::Handle, (RegistrationToken, Instant)>>>,
    /// Écrans au repos : rien n'avait changé à leur dernier rendu. Ils ne
    /// sont redessinés qu'à un événement (voir [`wake`]) ou au sondage lent.
    idle: HashSet<crtc::Handle>,
}

/// Sondage d'un écran au repos, filet de sécurité si un changement visible
/// n'est pas passé par [`wake`].
const IDLE_POLL: Duration = Duration::from_secs(1);

/// Erreurs possibles au démarrage du backend TTY.
///
/// `#[derive(Debug, thiserror::Error)]` fait générer par des macros
/// l'affichage de débogage et l'implémentation du trait `Error` ; chaque
/// `#[error("…")]` donne le message affiché, `{0}` étant la valeur portée
/// par la variante.
#[derive(Debug, thiserror::Error)]
pub enum UdevError {
    #[error("session libseat impossible (lancez Waystep depuis une console, seatd ou logind requis) : {0}")]
    Session(String),
    #[error("aucun GPU trouvé")]
    NoGpu,
    #[error("ouverture du GPU {0} impossible : {1}")]
    Open(PathBuf, String),
    #[error("initialisation DRM/GBM/EGL : {0}")]
    Init(String),
}

/// Convertit n'importe quelle erreur affichable en [`UdevError::Init`].
///
/// `impl std::fmt::Display` en paramètre : la fonction accepte tout type qui
/// implémente le trait `Display` (générique implicite). Elle sert avec
/// `.map_err(init_err)` pour unifier les erreurs de bibliothèques variées.
fn init_err(e: impl std::fmt::Display) -> UdevError {
    UdevError::Init(e.to_string())
}

/// Chemin du GPU à utiliser : `WAYSTEP_DRM_DEVICE`, sinon le GPU principal du siège.
///
/// À défaut de GPU « principal » (celui qui a servi au démarrage), on prend
/// le premier GPU trouvé. Le résultat est un `Result` : `Ok(chemin)` ou
/// `Err(UdevError::NoGpu)`.
fn primary_gpu_path(seat: &str) -> Result<PathBuf, UdevError> {
    if let Ok(path) = std::env::var("WAYSTEP_DRM_DEVICE") {
        return Ok(PathBuf::from(path));
    }
    // Chaîne d'`Option` : `.ok()` transforme un `Result` en `Option`,
    // `.flatten()` aplatit `Option<Option<_>>`, `.or_else(|| …)` essaie une
    // solution de repli seulement si la première a échoué. Dans la
    // fermeture, `?` sort avec `None` si la liste des GPU est illisible.
    udev::primary_gpu(seat)
        .ok()
        .flatten()
        .or_else(|| udev::all_gpus(seat).ok()?.into_iter().next())
        .ok_or(UdevError::NoGpu)
}

/// Démarre le backend TTY : ouvre la session, le GPU et les entrées, inscrit
/// toutes les sources d'événements dans la boucle, puis détecte les écrans
/// déjà branchés.
///
/// Appelée une fois par `main.rs` quand Waystep n'est pas lancé dans une
/// autre session graphique. Toute erreur est remontée avec `?` (qui renvoie
/// immédiatement l'`Err` à l'appelant) et le démarrage échoue proprement.
pub fn init_udev(
    event_loop: &mut EventLoop<'static, CalloopData>,
    data: &mut CalloopData,
) -> Result<(), UdevError> {
    // Session libseat : sans elle, pas d'accès au GPU ni aux entrées sans
    // être root. `notifier` est une source d'événements (pause/reprise) à
    // inscrire plus bas dans la boucle.
    let (mut session, notifier) =
        LibSeatSession::new().map_err(|e| UdevError::Session(e.to_string()))?;
    let seat = session.seat();
    let path = primary_gpu_path(&seat)?;
    tracing::info!(gpu = %path.display(), %seat, "backend TTY");

    // --- GPU : DRM + GBM + EGL ---------------------------------------------
    // On ouvre le fichier du GPU via la session (non bloquant, non hérité par
    // les processus enfants). Le même descripteur est ensuite partagé
    // (`clone()` d'un descripteur à compteur de références) entre DRM
    // (affichage), GBM (allocation de tampons) et EGL (rendu OpenGL).
    let fd = session
        .open(
            &path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )
        .map_err(|e| UdevError::Open(path.clone(), e.to_string()))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let node = DrmNode::from_file(fd.clone()).map_err(init_err)?;
    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true).map_err(init_err)?;
    let gbm = GbmDevice::new(fd.clone()).map_err(init_err)?;
    // `unsafe` : création d'un affichage et d'un moteur EGL par des appels C
    // dont Smithay ne peut pas garantir toutes les conditions.
    let egl = unsafe { EGLDisplay::new(gbm.clone()) }.map_err(init_err)?;
    let context = EGLContext::new(&egl).map_err(init_err)?;
    let renderer = unsafe { GlesRenderer::new(context) }.map_err(init_err)?;
    // Nœud « render » (/dev/dri/renderD…) : celui qu'on annonce aux clients
    // pour qu'ils rendent sur le même GPU ; à défaut, le nœud principal.
    let render_node = node
        .node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(node);

    // Le gestionnaire de sorties DRM assemble tout : il alloue des tampons
    // affichables (RENDERING | SCANOUT), les exporte en framebuffers DRM et
    // choisit un format de couleur commun au GPU et à l'écran.
    let allocator = GbmAllocator::new(
        gbm.clone(),
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    let exporter = GbmFramebufferExporter::new(gbm.clone(), Some(render_node));
    let render_formats = renderer.egl_context().dmabuf_render_formats().clone();
    let manager = DrmOutputManager::new(
        drm,
        allocator,
        exporter,
        Some(gbm),
        COLOR_FORMATS,
        render_formats,
    );

    // --- Protocoles dépendant du GPU --------------------------------------
    // Les formats acceptés par les clients dépendent du GPU : formats de
    // mémoire partagée (wl_shm, pour les clients non accélérés) et formats
    // dmabuf. On annonce ensuite le global `zwp_linux_dmabuf` avec un
    // « feedback » qui indique aux clients sur quel GPU rendre.
    let state = &mut *data;
    state.shm_state.update_formats(renderer.shm_formats());
    let feedback = DmabufFeedbackBuilder::new(render_node.dev_id(), renderer.dmabuf_formats())
        .build()
        .map_err(init_err)?;
    state
        .dmabuf_state
        .create_global_with_default_feedback::<Waystep>(&state.display_handle.clone(), &feedback);

    // --- Entrées : libinput ------------------------------------------------
    // libinput lit claviers, souris et pavés tactiles ; il passe par la
    // session pour ouvrir les fichiers /dev/input. La fermeture inscrite
    // dans la boucle reçoit chaque événement : réglage des nouveaux
    // périphériques, traitement (input.rs), puis réveil des écrans au repos.
    let mut libinput =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput
        .udev_assign_seat(&seat)
        .map_err(|()| init_err("libinput : siège introuvable"))?;
    let handle = event_loop.handle();
    handle
        .insert_source(
            LibinputInputBackend::new(libinput.clone()),
            |mut event, _, data| {
                if let InputEvent::DeviceAdded { device } = &mut event {
                    configure_device(device);
                }
                data.process_input_event(event);
                wake(data);
            },
        )
        .map_err(init_err)?;

    // --- Événements DRM (vblank) -------------------------------------------
    // À chaque vblank, la trame précédente est affichée : on la déclare
    // terminée et on prépare la suivante (voir `frame_finish`).
    handle
        .insert_source(drm_notifier, |event, _, data| match event {
            DrmEvent::VBlank(crtc) => frame_finish(data, crtc),
            DrmEvent::Error(err) => tracing::error!(?err, "erreur DRM"),
        })
        .map_err(init_err)?;

    // --- Session : changement de console virtuelle ---------------------------
    // Quand l'utilisateur passe sur une autre console, libseat suspend la
    // session : on cesse de lire les entrées et de toucher au GPU. Au retour,
    // on reprend libinput et DRM, puis on redessine tous les écrans (leur
    // contenu a été écrasé par l'autre console).
    handle
        .insert_source(notifier, |event, _, data| {
            let Some(udev) = data.udev.as_mut() else {
                return;
            };
            match event {
                SessionEvent::PauseSession => {
                    tracing::info!("session suspendue");
                    udev.active = false;
                    udev.libinput.suspend();
                    udev.manager.pause();
                }
                SessionEvent::ActivateSession => {
                    tracing::info!("session reprise");
                    udev.active = true;
                    if let Err(err) = udev.libinput.resume() {
                        tracing::error!(?err, "reprise de libinput");
                    }
                    if let Err(err) = udev.manager.activate(false) {
                        tracing::error!(?err, "réactivation DRM");
                    }
                    // On copie d'abord les clés dans un `Vec` : on ne peut pas
                    // parcourir `udev.surfaces` (emprunt partagé) tout en
                    // passant `udev` à `schedule_render`.
                    let crtcs: Vec<_> = udev.surfaces.keys().copied().collect();
                    for crtc in crtcs {
                        schedule_render(udev, crtc, Duration::ZERO);
                    }
                }
            }
        })
        .map_err(init_err)?;

    // --- Branchement à chaud des écrans ------------------------------------
    // udev signale un changement sur un périphérique ; s'il s'agit de notre
    // GPU, on relit la liste des connecteurs. `move` : la fermeture prend
    // possession des variables capturées, car elle vivra aussi longtemps que
    // la boucle.
    let udev_backend = UdevBackend::new(&seat).map_err(init_err)?;
    handle
        .insert_source(udev_backend, move |event, _, data| {
            if let UdevEvent::Changed { device_id } = event {
                if data
                    .udev
                    .as_ref()
                    .is_some_and(|u| u.node.dev_id() == device_id)
                {
                    device_changed(data);
                }
            }
        })
        .map_err(init_err)?;

    // Tout est prêt : on range l'état dans `Waystep`, on détecte les écrans
    // déjà branchés et on publie le nom du socket Wayland pour les
    // programmes lancés ensuite.
    data.udev = Some(UdevData {
        session,
        libinput,
        node,
        renderer,
        manager,
        scanner: DrmScanner::new(),
        surfaces: HashMap::new(),
        scheduled: Default::default(),
        idle: HashSet::new(),
        loop_handle: handle,
        active: true,
    });
    device_changed(data);
    std::env::set_var("WAYLAND_DISPLAY", &data.socket_name);
    Ok(())
}

/// Réglages par défaut des périphériques : tap-to-click sur les pavés tactiles.
///
/// `let _ = …` ignore volontairement le résultat : un périphérique qui
/// refuse le réglage n'empêche pas de l'utiliser.
fn configure_device(device: &mut input::Device) {
    if device.has_capability(DeviceCapability::Pointer) && device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(true);
    }
}

/// Appelé après chaque itération de la boucle : changement de VT demandé au clavier.
///
/// Le raccourci Ctrl+Alt+Fn est reconnu pendant le traitement des entrées,
/// qui ne fait que noter la demande dans `pending_vt` ; le changement
/// effectif a lieu ici, hors de ce traitement.
pub fn after_dispatch(state: &mut Waystep) {
    // Motif sur un couple : la branche ne s'exécute que si les deux valeurs
    // sont `Some`. `take()` consomme la demande pour ne la traiter qu'une fois.
    if let (Some(vt), Some(udev)) = (state.pending_vt.take(), state.udev.as_mut()) {
        tracing::info!(vt, "changement de console virtuelle");
        if let Err(err) = udev.session.change_vt(vt) {
            tracing::warn!(?err, "changement de VT impossible");
        }
    }
}

/// Scale par défaut d'un écran sans réglage : d'après sa densité (si connue).
///
/// Densité en points par pouce = largeur en pixels / largeur en pouces.
/// Seuils : 192 dpi et plus → ×2, 144 dpi et plus → ×1,5, sinon ×1. Une
/// largeur physique nulle (écran qui ne la déclare pas) donne ×1.
fn auto_scale(mode_w: u16, width_mm: u32) -> f64 {
    if width_mm == 0 {
        return 1.0;
    }
    let dpi = mode_w as f64 / (width_mm as f64 / 25.4);
    // `match` avec gardes (`if …`) : la première branche dont la condition
    // est vraie l'emporte.
    match dpi {
        d if d >= 192.0 => 2.0,
        d if d >= 144.0 => 1.5,
        _ => 1.0,
    }
}

/// Relit les connecteurs du GPU et traite chaque branchement ou
/// débranchement constaté depuis la lecture précédente.
///
/// Appelée au démarrage (écrans déjà présents) et à chaque événement udev
/// concernant le GPU. Les événements sans CRTC disponible sont ignorés : le
/// GPU n'a plus de circuit libre pour cet écran.
fn device_changed(data: &mut CalloopData) {
    let Some(udev) = data.udev.as_mut() else {
        return;
    };
    // Les événements sont copiés dans un `Vec` pour libérer l'emprunt de
    // `udev` : les fonctions appelées ensuite ont besoin de tout `data`.
    let events = match udev.scanner.scan_connectors(udev.manager.device()) {
        Ok(result) => result.into_iter().collect::<Vec<_>>(),
        Err(err) => {
            tracing::warn!(?err, "lecture des connecteurs impossible");
            return;
        }
    };
    for event in events {
        match event {
            DrmScanEvent::Connected {
                connector,
                crtc: Some(crtc),
            } => connector_connected(data, connector, crtc),
            DrmScanEvent::Disconnected {
                connector,
                crtc: Some(crtc),
            } => connector_disconnected(data, connector, crtc),
            _ => {}
        }
    }
}

/// Met en service un écran qui vient d'être branché (ou présent au démarrage).
///
/// Choisit le mode, l'échelle, la position et la rotation (configuration
/// KDL de l'utilisateur, sinon valeurs automatiques), crée l'`Output` et son
/// global Wayland, place l'écran dans l'espace des bureaux, puis initialise
/// la sortie DRM et programme un premier rendu. En cas d'échec DRM, tout ce
/// qui a été créé est défait.
fn connector_connected(data: &mut CalloopData, connector: connector::Info, crtc: crtc::Handle) {
    let state = &mut *data;
    // Étape 1 : nom de l'écran au format habituel (« HDMI-A-1 », « eDP-1 »),
    // celui qu'on retrouve dans la configuration.
    let name = format!(
        "{}-{}",
        connector.interface().as_str(),
        connector.interface_id()
    );
    let conf = state.config.output(&name).cloned();
    // Étape 2 : choix du mode. Le mode « préféré » déclaré par l'écran sert
    // par défaut ; à défaut, le premier de la liste.
    let preferred = connector
        .modes()
        .iter()
        .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
        .or_else(|| connector.modes().first())
        .copied();
    // Mode configuré (résolution, et fréquence si donnée, sinon la meilleure).
    let configured = conf.as_ref().and_then(|c| c.mode).and_then(|want| {
        let found = pick_mode(connector.modes(), want.width, want.height, want.refresh_mhz);
        if found.is_none() {
            tracing::warn!(%name, ?want, "mode configuré inconnu de l'écran");
        }
        found
    });
    let Some(drm_mode) = configured.or(preferred) else {
        tracing::warn!(%name, "aucun mode d'affichage");
        return;
    };
    // Étape 3 : échelle (configurée, sinon déduite de la densité).
    let wl_mode = WlMode::from(drm_mode);
    let (w_mm, h_mm) = connector.size().unwrap_or((0, 0));
    let scale = state
        .config
        .output_scale(&name)
        .unwrap_or_else(|| auto_scale(drm_mode.size().0, w_mm));

    // Étape 4 : création de l'`Output` et de son global `wl_output`, par
    // lequel les clients découvrent l'écran.
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (w_mm as i32, h_mm as i32).into(),
            subpixel: connector.subpixel().into(),
            make: "Inconnu".into(),
            model: "Inconnu".into(),
        },
    );
    let global = output.create_global::<Waystep>(&state.display_handle.clone());

    // Position configurée, sinon de gauche à droite dans l'ordre de détection.
    // `auto_x` : bord droit de l'écran le plus à droite déjà placé.
    let auto_x = state
        .space
        .outputs()
        .filter_map(|o| state.space.output_geometry(o))
        .map(|g| g.loc.x + g.size.w)
        .max()
        .unwrap_or(0);
    let position = conf
        .as_ref()
        .and_then(|c| c.position)
        .unwrap_or((auto_x, 0));
    // Étape 5 : on annonce tous les modes de l'écran (utile aux outils de
    // configuration via wlr-output-management), puis l'état courant :
    // mode, échelle, position et rotation.
    for m in connector.modes() {
        output.add_mode(WlMode::from(*m));
    }
    if let Some(p) = preferred {
        output.set_preferred(WlMode::from(p));
    }
    output.change_current_state(
        Some(wl_mode),
        None,
        Some(Scale::Fractional(scale)),
        Some(position.into()),
    );
    crate::outputs::set_user_transform(
        &output,
        conf.as_ref()
            .and_then(|c| c.transform)
            .map(crate::outputs::from_config)
            .unwrap_or(Transform::Normal),
    );
    state.space.map_output(&output, position);
    tracing::info!(%name, mode = ?drm_mode.size(), refresh = drm_mode.vrefresh(), scale, "écran connecté");

    // Étape 6 : côté matériel. On récupère les plans du CRTC, puis on
    // initialise la sortie DRM (allocation des tampons, réglage du mode).
    let Some(udev) = state.udev.as_mut() else {
        return;
    };
    let mut planes = udev.manager.device().planes(&crtc).ok();
    // Les plans overlay posent problème avec le pilote propriétaire NVIDIA.
    let nvidia = udev
        .manager
        .device()
        .get_driver()
        .map(|d| d.name().to_string_lossy().to_lowercase().contains("nvidia"))
        .unwrap_or(false);
    if nvidia {
        if let Some(p) = planes.as_mut() {
            p.overlay.clear();
        }
    }

    // `::<_, render::WaystepElement<GlesRenderer>>` (« turbofish ») précise
    // un paramètre générique que le compilateur ne peut pas deviner : le
    // type des éléments que l'on dessinera sur cette sortie.
    let drm_output = match udev
        .manager
        .initialize_output::<_, render::WaystepElement<GlesRenderer>>(
            crtc,
            drm_mode,
            &[connector.handle()],
            &output,
            planes,
            &mut udev.renderer,
            &DrmOutputRenderElements::default(),
        ) {
        Ok(o) => o,
        Err(err) => {
            // Échec : on retire l'écran de l'espace et son global, pour ne
            // pas laisser aux clients un écran fantôme.
            tracing::warn!(%name, ?err, "initialisation de l'écran impossible");
            state.space.unmap_output(&output);
            data.display_handle.remove_global::<Waystep>(global);
            return;
        }
    };
    // Étape 7 : l'écran est enregistré et dessiné dès que possible.
    udev.surfaces.insert(
        crtc,
        OutputSurface {
            output,
            drm_output,
            global,
            modes: connector.modes().to_vec(),
        },
    );
    schedule_render(udev, crtc, Duration::ZERO);
}

/// Mode de l'écran de cette taille ; à la fréquence demandée (mHz, à 0,5 Hz
/// près) ou, à défaut (0), la plus élevée.
///
/// Itérateur chaîné : on filtre par taille, puis par fréquence, et on garde
/// le mode de fréquence maximale. `None` si aucun ne convient.
fn pick_mode(
    modes: &[smithay::reexports::drm::control::Mode],
    width: i32,
    height: i32,
    refresh_mhz: i32,
) -> Option<smithay::reexports::drm::control::Mode> {
    modes
        .iter()
        .filter(|m| m.size() == (width as u16, height as u16))
        .filter(|m| refresh_mhz == 0 || (WlMode::from(**m).refresh - refresh_mhz).abs() <= 500)
        .max_by_key(|m| WlMode::from(**m).refresh)
        .copied()
}

/// Change la résolution d'un écran (wlr-output-management).
///
/// Appelée par `output_management.rs` quand un outil comme `wlr-randr`
/// demande un autre mode. Renvoie `false` si l'écran ou le mode est
/// inconnu, si le GPU refuse le changement, ou en mode imbriqué.
pub fn use_mode(state: &mut Waystep, output: &Output, mode: WlMode) -> bool {
    let Some(udev) = state.udev.as_mut() else {
        return false;
    };
    let Some((crtc, surface)) = udev.surfaces.iter_mut().find(|(_, s)| s.output == *output) else {
        return false;
    };
    let crtc = *crtc;
    let Some(drm_mode) = pick_mode(&surface.modes, mode.size.w, mode.size.h, mode.refresh) else {
        return false;
    };
    if let Err(err) = surface
        .drm_output
        .use_mode::<_, render::WaystepElement<GlesRenderer>>(
            drm_mode,
            &mut udev.renderer,
            &DrmOutputRenderElements::default(),
        )
    {
        tracing::warn!(?err, "changement de mode impossible");
        return false;
    }
    output.change_current_state(Some(WlMode::from(drm_mode)), None, None, None);
    schedule_render(udev, crtc, Duration::ZERO);
    true
}

/// Retire un écran débranché : ferme ses surfaces « layer-shell » (barres,
/// fonds d'écran), le retire de l'espace et supprime son global Wayland.
fn connector_disconnected(data: &mut CalloopData, _connector: connector::Info, crtc: crtc::Handle) {
    let Some(udev) = data.udev.as_mut() else {
        return;
    };
    if let Some(surface) = udev.surfaces.remove(&crtc) {
        tracing::info!(name = %surface.output.name(), "écran déconnecté");
        // Les barres et fonds d'écran de cet écran sont fermés : leurs clients
        // en recréent sur les écrans restants s'ils le souhaitent.
        // Le bloc `{ … }` limite la durée de vie de `map` (un verrou sur la
        // carte des couches de l'écran), libéré avant la suite.
        {
            let mut map = smithay::desktop::layer_map_for_output(&surface.output);
            let layers: Vec<_> = map.layers().cloned().collect();
            for layer in layers {
                layer.layer_surface().send_close();
                map.unmap_layer(&layer);
            }
        }
        data.space.unmap_output(&surface.output);
        data.display_handle.remove_global::<Waystep>(surface.global);
    }
}

/// Programme le rendu d'un écran dans `delay`, sans jamais en avoir deux en
/// attente pour le même écran.
///
/// Si un rendu est déjà prévu plus tôt (ou au même moment), on ne fait
/// rien. S'il est prévu plus tard (typiquement le sondage lent d'un écran au
/// repos), il est annulé et remplacé par le nouveau. La minuterie est une
/// source calloop à usage unique (`TimeoutAction::Drop`).
fn schedule_render(udev: &UdevData, crtc: crtc::Handle, delay: Duration) {
    let due = Instant::now() + delay;
    if let Some((token, at)) = udev.scheduled.borrow().get(&crtc).copied() {
        if at <= due {
            return;
        }
        // Un rendu plus proche est demandé : il remplace le sondage lent.
        udev.loop_handle.remove(token);
    }
    // La fermeture de la minuterie garde son propre `Rc` vers la table des
    // rendus programmés (clone du compteur, pas des données) pour s'en
    // retirer au moment où elle se déclenche.
    let scheduled = udev.scheduled.clone();
    let inserted =
        udev.loop_handle
            .insert_source(Timer::from_duration(delay), move |_, _, data| {
                scheduled.borrow_mut().remove(&crtc);
                render_surface(data, crtc);
                TimeoutAction::Drop
            });
    match inserted {
        Ok(token) => {
            udev.scheduled.borrow_mut().insert(crtc, (token, due));
        }
        Err(err) => tracing::warn!(?err, "programmation du rendu"),
    }
}

/// Quelque chose a pu changer à l'écran (client, entrée, menu…) : les
/// écrans au repos sont redessinés aussitôt. Sans effet en mode imbriqué.
///
/// Appelée depuis de nombreux modules (entrées, XWayland, IPC, menus,
/// survol…). Coûte presque rien si aucun écran n'est au repos ; un écran
/// qui a une trame en cours sera de toute façon relancé par son vblank.
pub fn wake(state: &mut Waystep) {
    let Some(udev) = state.udev.as_mut() else {
        return;
    };
    if !udev.active || udev.idle.is_empty() {
        return;
    }
    // `drain()` vide l'ensemble en rendant ses éléments : les écrans
    // quittent l'état de repos et sont redessinés tout de suite.
    let idle: Vec<_> = udev.idle.drain().collect();
    for crtc in idle {
        schedule_render(udev, crtc, Duration::ZERO);
    }
}

/// Vblank reçu pour ce CRTC : la trame envoyée est à l'écran. On le signale
/// à Smithay (qui libère le tampon précédent) et on enchaîne sur la trame
/// suivante, sauf si la session est suspendue.
fn frame_finish(data: &mut CalloopData, crtc: crtc::Handle) {
    let Some(udev) = data.udev.as_mut() else {
        return;
    };
    let Some(surface) = udev.surfaces.get_mut(&crtc) else {
        return;
    };
    if let Err(err) = surface.drm_output.frame_submitted() {
        tracing::warn!(?err, "fin de trame");
    }
    if udev.active {
        schedule_render(udev, crtc, Duration::ZERO);
    }
}

/// Dessine une trame sur un écran et décide de la suite (vblank, repos ou
/// nouvel essai).
///
/// Appelée uniquement par les minuteries de [`schedule_render`]. Prépare
/// l'état (fenêtres miniaturisées, ajustement des fenêtres, inhibition de
/// mise en veille), assemble les éléments à dessiner (curseur d'abord, pour
/// qu'il soit au-dessus), demande le rendu à Smithay, traite les captures
/// d'écran en attente, puis envoie les événements « frame » aux clients.
fn render_surface(data: &mut CalloopData, crtc: crtc::Handle) {
    // Le moteur de rendu vit dans `state.udev` ; on l'emprunte le temps de la trame.
    // Rust interdit d'emprunter `data.udev` en écriture tout en passant
    // `data` entier aux fonctions de rendu : on sort donc `UdevData` de
    // `data` avec `take()` et on l'y remet à chaque sortie de la fonction.
    let Some(mut udev) = data.udev.take() else {
        return;
    };
    // Session suspendue (autre console affichée) : pas de rendu ni de
    // reprogrammation ; la reprise de session relancera chaque écran.
    if !udev.active {
        data.udev = Some(udev);
        return;
    }
    let Some(surface) = udev.surfaces.get_mut(&crtc) else {
        data.udev = Some(udev);
        return;
    };
    // Étape 1 : mise à jour de l'état du compositeur avant de dessiner.
    let output = surface.output.clone();
    let state = &mut *data;
    state.prune_miniaturized();
    state.refit_windows();
    state.update_idle_inhibit();

    // Étape 2 : éléments à dessiner, du premier plan vers l'arrière-plan.
    let mut elements = render::cursor_elements(state, &mut udev.renderer, &output);
    elements.extend(render::output_elements(state, &mut udev.renderer, &output));

    // Étape 3 : rendu. Durée d'une trame en ms (la fréquence est en mHz),
    // utilisée pour réessayer après un échec. Smithay compare la scène à la
    // précédente : `is_empty` signifie que rien n'a changé, donc rien à
    // envoyer à l'écran.
    let refresh_ms = output
        .current_mode()
        .map(|m| 1_000_000 / m.refresh.max(1) as u64)
        .unwrap_or(16);
    let mut failed = false;
    let queued = match surface.drm_output.render_frame(
        &mut udev.renderer,
        &elements,
        render::CLEAR_COLOR,
        FrameFlags::DEFAULT,
    ) {
        Ok(result) if !result.is_empty => match surface.drm_output.queue_frame(()) {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(?err, "envoi de la trame");
                failed = true;
                false
            }
        },
        Ok(_) => false,
        Err(err) => {
            tracing::warn!(?err, "rendu de la trame");
            failed = true;
            false
        }
    };
    // Étape 4 : les éléments empruntent l'état ; on les libère (`drop`)
    // avant de traiter les captures d'écran et de notifier les clients.
    drop(elements);
    crate::screencopy::process(state, &mut udev.renderer, &output);

    render::post_render(state, &output);
    // Trame envoyée : le vblank relancera le rendu. Sinon l'écran est au
    // repos jusqu'au prochain événement (ou au sondage lent) ; après un échec,
    // on réessaie à la trame suivante.
    if queued {
        udev.idle.remove(&crtc);
    } else if failed {
        schedule_render(&udev, crtc, Duration::from_millis(refresh_ms));
    } else {
        udev.idle.insert(crtc);
        schedule_render(&udev, crtc, IDLE_POLL);
    }
    data.udev = Some(udev);
}

/// Importation des tampons dmabuf des clients (protocole `linux-dmabuf`).
///
/// `impl Trait for Type` : Waystep fournit les méthodes que Smithay attend
/// pour gérer ce protocole. Un tampon est accepté si le moteur de rendu
/// sait l'importer ; sinon le client est prévenu de l'échec et pourra
/// basculer sur un autre format. En mode imbriqué (`udev` absent), tout est
/// refusé.
impl DmabufHandler for Waystep {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        let ok = self
            .udev
            .as_mut()
            .is_some_and(|u| u.renderer.import_dmabuf(&dmabuf, None).is_ok());
        if ok {
            let _ = notifier.successful::<Waystep>();
        } else {
            notifier.failed();
        }
    }
}
// Macro de Smithay qui branche les messages du protocole dmabuf sur
// l'implémentation ci-dessus.
delegate_dmabuf!(Waystep);

/// Tests unitaires : `#[cfg(test)]` ne compile ce module que pour
/// `cargo test` ; chaque fonction `#[test]` est un test indépendant.
/// On vérifie ici les seuils de l'échelle automatique sur des écrans réels.
#[cfg(test)]
mod tests {
    use super::auto_scale;

    #[test]
    fn auto_scale_from_density() {
        // 27" 4K (597 mm) ≈ 163 dpi → 1,5 ; 15,6" 4K (344 mm) ≈ 283 dpi → 2.
        assert_eq!(auto_scale(3840, 597), 1.5);
        assert_eq!(auto_scale(3840, 344), 2.0);
        // 24" 1080p (531 mm) ≈ 92 dpi → 1 ; taille inconnue → 1.
        assert_eq!(auto_scale(1920, 531), 1.0);
        assert_eq!(auto_scale(3840, 0), 1.0);
    }
}
