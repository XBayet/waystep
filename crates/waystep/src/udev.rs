// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend TTY : Waystep pilote directement l'écran (DRM/KMS) et les
//! périphériques d'entrée (libinput), via une session libseat.
//!
//! Version réduite du backend `udev` d'anvil (Smithay, MIT) : un seul GPU (le
//! GPU principal), toutes ses sorties, branchement à chaud des écrans,
//! changement de console virtuelle, dmabuf pour les clients accélérés.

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

type Allocator = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
type Manager = DrmOutputManager<Allocator, Exporter, (), DrmDeviceFd>;
type Surface = DrmOutput<Allocator, Exporter, (), DrmDeviceFd>;

/// Formats de tampon d'écran, par ordre de préférence (8 bits : le plus compatible).
const COLOR_FORMATS: [Fourcc; 2] = [Fourcc::Argb8888, Fourcc::Abgr8888];

struct OutputSurface {
    output: Output,
    drm_output: Surface,
    global: GlobalId,
    /// Modes proposés par l'écran.
    modes: Vec<smithay::reexports::drm::control::Mode>,
}

pub struct UdevData {
    session: LibSeatSession,
    libinput: Libinput,
    node: DrmNode,
    pub renderer: GlesRenderer,
    manager: Manager,
    scanner: DrmScanner,
    surfaces: HashMap<crtc::Handle, OutputSurface>,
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

fn init_err(e: impl std::fmt::Display) -> UdevError {
    UdevError::Init(e.to_string())
}

/// Chemin du GPU à utiliser : `WAYSTEP_DRM_DEVICE`, sinon le GPU principal du siège.
fn primary_gpu_path(seat: &str) -> Result<PathBuf, UdevError> {
    if let Ok(path) = std::env::var("WAYSTEP_DRM_DEVICE") {
        return Ok(PathBuf::from(path));
    }
    udev::primary_gpu(seat)
        .ok()
        .flatten()
        .or_else(|| udev::all_gpus(seat).ok()?.into_iter().next())
        .ok_or(UdevError::NoGpu)
}

pub fn init_udev(
    event_loop: &mut EventLoop<'static, CalloopData>,
    data: &mut CalloopData,
) -> Result<(), UdevError> {
    let (mut session, notifier) =
        LibSeatSession::new().map_err(|e| UdevError::Session(e.to_string()))?;
    let seat = session.seat();
    let path = primary_gpu_path(&seat)?;
    tracing::info!(gpu = %path.display(), %seat, "backend TTY");

    // --- GPU : DRM + GBM + EGL ---------------------------------------------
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
    let egl = unsafe { EGLDisplay::new(gbm.clone()) }.map_err(init_err)?;
    let context = EGLContext::new(&egl).map_err(init_err)?;
    let renderer = unsafe { GlesRenderer::new(context) }.map_err(init_err)?;
    let render_node = node
        .node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(node);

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
    let state = &mut *data;
    state.shm_state.update_formats(renderer.shm_formats());
    let feedback = DmabufFeedbackBuilder::new(render_node.dev_id(), renderer.dmabuf_formats())
        .build()
        .map_err(init_err)?;
    state
        .dmabuf_state
        .create_global_with_default_feedback::<Waystep>(&state.display_handle.clone(), &feedback);

    // --- Entrées : libinput ------------------------------------------------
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
    handle
        .insert_source(drm_notifier, |event, _, data| match event {
            DrmEvent::VBlank(crtc) => frame_finish(data, crtc),
            DrmEvent::Error(err) => tracing::error!(?err, "erreur DRM"),
        })
        .map_err(init_err)?;

    // --- Session : changement de console virtuelle ---------------------------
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
                    let crtcs: Vec<_> = udev.surfaces.keys().copied().collect();
                    for crtc in crtcs {
                        schedule_render(udev, crtc, Duration::ZERO);
                    }
                }
            }
        })
        .map_err(init_err)?;

    // --- Branchement à chaud des écrans ------------------------------------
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
fn configure_device(device: &mut input::Device) {
    if device.has_capability(DeviceCapability::Pointer) && device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(true);
    }
}

/// Appelé après chaque itération de la boucle : changement de VT demandé au clavier.
pub fn after_dispatch(state: &mut Waystep) {
    if let (Some(vt), Some(udev)) = (state.pending_vt.take(), state.udev.as_mut()) {
        tracing::info!(vt, "changement de console virtuelle");
        if let Err(err) = udev.session.change_vt(vt) {
            tracing::warn!(?err, "changement de VT impossible");
        }
    }
}

/// Scale par défaut d'un écran sans réglage : d'après sa densité (si connue).
fn auto_scale(mode_w: u16, width_mm: u32) -> f64 {
    if width_mm == 0 {
        return 1.0;
    }
    let dpi = mode_w as f64 / (width_mm as f64 / 25.4);
    match dpi {
        d if d >= 192.0 => 2.0,
        d if d >= 144.0 => 1.5,
        _ => 1.0,
    }
}

fn device_changed(data: &mut CalloopData) {
    let Some(udev) = data.udev.as_mut() else {
        return;
    };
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

fn connector_connected(data: &mut CalloopData, connector: connector::Info, crtc: crtc::Handle) {
    let state = &mut *data;
    let name = format!(
        "{}-{}",
        connector.interface().as_str(),
        connector.interface_id()
    );
    let conf = state.config.output(&name).cloned();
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
    let wl_mode = WlMode::from(drm_mode);
    let (w_mm, h_mm) = connector.size().unwrap_or((0, 0));
    let scale = state
        .config
        .output_scale(&name)
        .unwrap_or_else(|| auto_scale(drm_mode.size().0, w_mm));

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
            tracing::warn!(%name, ?err, "initialisation de l'écran impossible");
            state.space.unmap_output(&output);
            data.display_handle.remove_global::<Waystep>(global);
            return;
        }
    };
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

fn connector_disconnected(data: &mut CalloopData, _connector: connector::Info, crtc: crtc::Handle) {
    let Some(udev) = data.udev.as_mut() else {
        return;
    };
    if let Some(surface) = udev.surfaces.remove(&crtc) {
        tracing::info!(name = %surface.output.name(), "écran déconnecté");
        // Les barres et fonds d'écran de cet écran sont fermés : leurs clients
        // en recréent sur les écrans restants s'ils le souhaitent.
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

fn schedule_render(udev: &UdevData, crtc: crtc::Handle, delay: Duration) {
    let due = Instant::now() + delay;
    if let Some((token, at)) = udev.scheduled.borrow().get(&crtc).copied() {
        if at <= due {
            return;
        }
        // Un rendu plus proche est demandé : il remplace le sondage lent.
        udev.loop_handle.remove(token);
    }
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
pub fn wake(state: &mut Waystep) {
    let Some(udev) = state.udev.as_mut() else {
        return;
    };
    if !udev.active || udev.idle.is_empty() {
        return;
    }
    let idle: Vec<_> = udev.idle.drain().collect();
    for crtc in idle {
        schedule_render(udev, crtc, Duration::ZERO);
    }
}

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

fn render_surface(data: &mut CalloopData, crtc: crtc::Handle) {
    // Le moteur de rendu vit dans `state.udev` ; on l'emprunte le temps de la trame.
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
    let output = surface.output.clone();
    let state = &mut *data;
    state.prune_miniaturized();
    state.refit_windows();
    state.update_idle_inhibit();

    let mut elements = render::cursor_elements(state, &mut udev.renderer, &output);
    elements.extend(render::output_elements(state, &mut udev.renderer, &output));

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
delegate_dmabuf!(Waystep);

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
