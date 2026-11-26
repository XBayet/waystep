// SPDX-License-Identifier: GPL-3.0-or-later
//! TTY backend: Waystep drives the screen directly (DRM/KMS) and the input
//! devices (libinput), through a libseat session.
//!
//! A trimmed-down version of anvil's `udev` backend (Smithay, MIT): a single
//! GPU (the primary one), all of its outputs, display hotplug, virtual
//! console switching, and dmabuf for hardware-accelerated clients.
//!
//! # Place in the whole
//!
//! Waystep has two backends: this one, used when it is started from a text
//! console (TTY), and `winit.rs`, used when it runs inside a window of
//! another graphical session ("nested" mode). `main.rs` picks one or the
//! other at startup. The rest of the compositor (windows, dock, menus) does
//! not depend on the backend: it provides elements to draw (`render.rs`) and
//! receives input events (`input.rs`).
//!
//! # System notions met here
//!
//! - **TTY / virtual console (VT)**: Linux's text consoles
//!   (Ctrl+Alt+F1…F12). Only one is shown at a time; when the user switches
//!   to another one, Waystep loses access to the screen and the input
//!   devices and must stop drawing until it comes back.
//! - **libseat**: a library that negotiates with `seatd` or `logind` the
//!   access to devices (GPU, keyboard, mouse) without Waystep running as
//!   root. It opens the `/dev/dri/cardN` and `/dev/input/eventN` files for
//!   us and tells us when the session is paused or resumed.
//! - **seat**: the set of screen + keyboard + mouse assigned to one user
//!   (usually `seat0`).
//! - **DRM/KMS**: the kernel interface that drives the graphics card. KMS
//!   ("kernel mode setting") sets the resolution and displays images; a
//!   **CRTC** is the circuit that scans an image out to a **connector**
//!   (HDMI, DisplayPort, eDP…). A plugged-in screen = a connector bound to a
//!   CRTC.
//! - **planes**: hardware layers that a CRTC stacks on top of each other
//!   (primary plane, cursor, overlays); Smithay can put client buffers
//!   directly on them to avoid a copy.
//! - **vblank**: the moment the screen has finished showing an image. The
//!   kernel notifies us; it is the signal to prepare the next image.
//! - **GBM** ("generic buffer management"): allocates buffers in video
//!   memory that the GPU can both draw into (OpenGL rendering via EGL) and
//!   display (scanout).
//! - **EGL / GLES**: EGL binds OpenGL ES to the hardware; `GlesRenderer` is
//!   Smithay's renderer that draws windows with OpenGL ES.
//! - **dmabuf**: a video-memory buffer shared through a file descriptor. An
//!   accelerated client (game, browser) draws into a dmabuf and hands it to
//!   the compositor without any copy.
//! - **udev**: the service that reports devices being added and removed
//!   (here: a screen plugged in or unplugged).
//! - **calloop event loop**: Waystep is single-threaded; each source
//!   (libinput, DRM, session, udev, timers) is registered in the loop with a
//!   closure that is called when the source has something to report.
//!
//! # On-demand rendering
//!
//! Instead of endlessly redrawing 60 times per second, each screen is
//! redrawn when something has changed. After a frame has actually been
//! sent, the vblank triggers the next render; if Smithay finds that nothing
//! changed (`is_empty`), the screen goes "idle" and is only woken up by
//! [`wake`] (called by the other modules after an input event, a client
//! commit, a menu…) or by a slow poll ([`IDLE_POLL`]) acting as a safety
//! net. This saves GPU time and battery.
//!
//! # Rust notions met here
//!
//! - `type Alias = …;`: a short name for a long generic type.
//! - `Rc<RefCell<…>>`: a value shared between several owners (here
//!   `UdevData` and the timer closures), mutable through `borrow_mut()` even
//!   via a shared reference. `Rc` counts references (single-threaded);
//!   `RefCell` checks borrows at run time.
//! - `unsafe { … }`: a block where the programmer personally guarantees a
//!   rule the compiler cannot check (here: calls into EGL's C APIs).
//! - `let … else { return; }`: destructures a value or leaves right away.
//! - `Option::take()`: moves the value out of an `Option`, leaving `None`
//!   behind, to borrow it for the duration of an operation (see
//!   [`render_surface`]).

// This section imports the types used below. `use` makes a name reachable
// without its full path; braces group several names from the same module.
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

// Type aliases: Smithay's DRM types are generic (parameterized by the
// allocator, the exporter, `()` user data and the descriptor type). We fix
// them once here to keep the signatures short.
/// GBM buffer allocator on the GPU's file descriptor.
type Allocator = GbmAllocator<DrmDeviceFd>;
/// Turns a GBM buffer into a displayable DRM "framebuffer".
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
/// Manager of all the GPU's outputs (pause, resume, creation).
type Manager = DrmOutputManager<Allocator, Exporter, (), DrmDeviceFd>;
/// One DRM output: a CRTC and its buffer chain, ready to receive frames.
type Surface = DrmOutput<Allocator, Exporter, (), DrmDeviceFd>;

/// Screen buffer formats, in order of preference (8-bit: the most compatible).
const COLOR_FORMATS: [Fourcc; 2] = [Fourcc::Argb8888, Fourcc::Abgr8888];

/// An active screen: the `Output` object seen by the rest of Waystep and by
/// clients, and the DRM output that actually displays it.
struct OutputSurface {
    /// Output in the Smithay/Wayland sense (name, mode, scale, position).
    output: Output,
    /// Hardware side: CRTC, buffers and frame submission.
    drm_output: Surface,
    /// `wl_output` global advertised to clients; removed on unplug.
    global: GlobalId,
    /// Modes offered by the screen.
    modes: Vec<smithay::reexports::drm::control::Mode>,
}

/// State of the TTY backend, stored in `Waystep::udev` (an `Option`: `None`
/// in nested mode). Owns the session, the GPU, the renderer and the list of
/// screens.
pub struct UdevData {
    /// libseat session: opens devices and switches consoles.
    session: LibSeatSession,
    /// libinput context, suspended and resumed along with the session.
    libinput: Libinput,
    /// The GPU's DRM node (identifies the device in udev events).
    node: DrmNode,
    /// OpenGL ES renderer; public because `screencopy` and other modules
    /// borrow it.
    pub renderer: GlesRenderer,
    /// Manager of the GPU's DRM outputs.
    manager: Manager,
    /// Remembers the connectors seen so far, to infer plugs and unplugs.
    scanner: DrmScanner,
    /// Active screens, indexed by their CRTC.
    surfaces: HashMap<crtc::Handle, OutputSurface>,
    /// Handle on the event loop, used to register timers.
    /// `'static`: the loop lives until the end of the program.
    loop_handle: LoopHandle<'static, CalloopData>,
    /// False while another virtual console is shown: nothing is rendered.
    active: bool,
    /// Keyboards plugged in: their Num/Caps/Scroll lamps follow the
    /// seat's lock state (see [`update_leds`]).
    keyboards: Vec<input::Device>,
    /// Scheduled render of each screen (only one at a time: otherwise every
    /// mode or console change would add another one) and its due time.
    scheduled: Rc<RefCell<HashMap<crtc::Handle, (RegistrationToken, Instant)>>>,
    /// Idle screens: nothing had changed at their last render. They are only
    /// redrawn on an event (see [`wake`]) or by the slow poll.
    idle: HashSet<crtc::Handle>,
}

/// Poll interval of an idle screen, a safety net in case a visible change
/// did not go through [`wake`].
const IDLE_POLL: Duration = Duration::from_secs(1);

/// Errors that can occur while starting the TTY backend.
///
/// `#[derive(Debug, thiserror::Error)]` has macros generate the debug
/// formatting and the implementation of the `Error` trait; each
/// `#[error("…")]` gives the displayed message, `{0}` being the value
/// carried by the variant.
#[derive(Debug, thiserror::Error)]
pub enum UdevError {
    #[error("cannot open a libseat session (start Waystep from a console; seatd or logind required): {0}")]
    Session(String),
    #[error("no GPU found")]
    NoGpu,
    #[error("cannot open GPU {0}: {1}")]
    Open(PathBuf, String),
    #[error("DRM/GBM/EGL initialization: {0}")]
    Init(String),
}

/// Converts any displayable error into [`UdevError::Init`].
///
/// `impl std::fmt::Display` as a parameter: the function accepts any type
/// that implements the `Display` trait (an implicit generic). It is used with
/// `.map_err(init_err)` to unify the errors of various libraries.
fn init_err(e: impl std::fmt::Display) -> UdevError {
    UdevError::Init(e.to_string())
}

/// Path of the GPU to use: `WAYSTEP_DRM_DEVICE`, otherwise the seat's primary GPU.
///
/// If there is no "primary" GPU (the one used at boot), the first GPU found
/// is taken. The result is a `Result`: `Ok(path)` or `Err(UdevError::NoGpu)`.
fn primary_gpu_path(seat: &str) -> Result<PathBuf, UdevError> {
    if let Ok(path) = std::env::var("WAYSTEP_DRM_DEVICE") {
        return Ok(PathBuf::from(path));
    }
    // `Option` chain: `.ok()` turns a `Result` into an `Option`, `.flatten()`
    // flattens `Option<Option<_>>`, `.or_else(|| …)` tries a fallback only if
    // the first attempt failed. Inside the closure, `?` returns `None` if the
    // GPU list cannot be read.
    udev::primary_gpu(seat)
        .ok()
        .flatten()
        .or_else(|| udev::all_gpus(seat).ok()?.into_iter().next())
        .ok_or(UdevError::NoGpu)
}

/// Starts the TTY backend: opens the session, the GPU and the input devices,
/// registers every event source in the loop, then detects the screens that
/// are already plugged in.
///
/// Called once by `main.rs` when Waystep is not started inside another
/// graphical session. Every error is propagated with `?` (which immediately
/// returns the `Err` to the caller) and startup fails cleanly.
pub fn init_udev(
    event_loop: &mut EventLoop<'static, CalloopData>,
    data: &mut CalloopData,
) -> Result<(), UdevError> {
    // libseat session: without it, no access to the GPU or the input devices
    // unless running as root. `notifier` is an event source (pause/resume)
    // registered in the loop further down.
    let (mut session, notifier) =
        LibSeatSession::new().map_err(|e| UdevError::Session(e.to_string()))?;
    let seat = session.seat();
    let path = primary_gpu_path(&seat)?;
    tracing::info!(gpu = %path.display(), %seat, "backend TTY");

    // --- GPU: DRM + GBM + EGL ----------------------------------------------
    // The GPU file is opened through the session (non-blocking, not inherited
    // by child processes). The same descriptor is then shared (`clone()` of a
    // reference-counted descriptor) between DRM (display), GBM (buffer
    // allocation) and EGL (OpenGL rendering).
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
    // `unsafe`: an EGL display and renderer are created through C calls
    // whose preconditions Smithay cannot fully guarantee.
    let egl = unsafe { EGLDisplay::new(gbm.clone()) }.map_err(init_err)?;
    let context = EGLContext::new(&egl).map_err(init_err)?;
    let renderer = unsafe { GlesRenderer::new(context) }.map_err(init_err)?;
    // "render" node (/dev/dri/renderD…): the one advertised to clients so
    // that they render on the same GPU; falls back to the primary node.
    let render_node = node
        .node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(node);

    // The DRM output manager ties everything together: it allocates
    // displayable buffers (RENDERING | SCANOUT), exports them as DRM
    // framebuffers and picks a color format supported by both the GPU and
    // the screen.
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

    // --- GPU-dependent protocols ------------------------------------------
    // The formats accepted from clients depend on the GPU: shared-memory
    // formats (wl_shm, for non-accelerated clients) and dmabuf formats. We
    // then advertise the `zwp_linux_dmabuf` global with a "feedback" that
    // tells clients which GPU to render on.
    let state = &mut *data;
    state.shm_state.update_formats(renderer.shm_formats());
    let feedback = DmabufFeedbackBuilder::new(render_node.dev_id(), renderer.dmabuf_formats())
        .build()
        .map_err(init_err)?;
    state
        .dmabuf_state
        .create_global_with_default_feedback::<Waystep>(&state.display_handle.clone(), &feedback);

    // --- Input: libinput ---------------------------------------------------
    // libinput reads keyboards, mice and touchpads; it goes through the
    // session to open the /dev/input files. The closure registered in the
    // loop receives every event: setup of new devices, processing
    // (input.rs), then waking up idle screens.
    let mut libinput =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput
        .udev_assign_seat(&seat)
        .map_err(|()| init_err("libinput: seat not found"))?;
    let handle = event_loop.handle();
    handle
        .insert_source(
            LibinputInputBackend::new(libinput.clone()),
            |mut event, _, data| {
                match &mut event {
                    InputEvent::DeviceAdded { device } => {
                        configure_device(device);
                        if device.has_capability(DeviceCapability::Keyboard) {
                            if let Some(udev) = data.udev.as_mut() {
                                udev.keyboards.push(device.clone());
                            }
                            // A keyboard plugged in shows the current locks.
                            let leds = data.seat.get_keyboard().map(|k| k.led_state());
                            if let Some(leds) = leds {
                                update_leds(data, leds);
                            }
                        }
                    }
                    InputEvent::DeviceRemoved { device } => {
                        if let Some(udev) = data.udev.as_mut() {
                            udev.keyboards.retain(|k| k != device);
                        }
                    }
                    _ => {}
                }
                data.process_input_event(event);
                wake(data);
            },
        )
        .map_err(init_err)?;

    // --- DRM events (vblank) -----------------------------------------------
    // On each vblank, the previous frame is on screen: we mark it as done and
    // prepare the next one (see `frame_finish`).
    handle
        .insert_source(drm_notifier, |event, _, data| match event {
            DrmEvent::VBlank(crtc) => frame_finish(data, crtc),
            DrmEvent::Error(err) => tracing::error!(?err, "DRM error"),
        })
        .map_err(init_err)?;

    // --- Session: virtual console switching ---------------------------------
    // When the user switches to another console, libseat pauses the session:
    // we stop reading input and touching the GPU. On return, libinput and DRM
    // are resumed, then every screen is redrawn (its content was overwritten
    // by the other console).
    handle
        .insert_source(notifier, |event, _, data| {
            let Some(udev) = data.udev.as_mut() else {
                return;
            };
            match event {
                SessionEvent::PauseSession => {
                    tracing::info!("session paused");
                    udev.active = false;
                    udev.libinput.suspend();
                    udev.manager.pause();
                }
                SessionEvent::ActivateSession => {
                    tracing::info!("session resumed");
                    udev.active = true;
                    if let Err(err) = udev.libinput.resume() {
                        tracing::error!(?err, "resuming libinput");
                    }
                    if let Err(err) = udev.manager.activate(false) {
                        tracing::error!(?err, "DRM reactivation");
                    }
                    // The keys are first copied into a `Vec`: we cannot
                    // iterate over `udev.surfaces` (shared borrow) while
                    // passing `udev` to `schedule_render`.
                    let crtcs: Vec<_> = udev.surfaces.keys().copied().collect();
                    for crtc in crtcs {
                        schedule_render(udev, crtc, Duration::ZERO);
                    }
                }
            }
        })
        .map_err(init_err)?;

    // --- Display hotplug ----------------------------------------------------
    // udev reports a change on a device; if it is our GPU, the connector list
    // is read again. `move`: the closure takes ownership of the captured
    // variables, because it will live as long as the loop.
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

    // Everything is ready: the state is stored in `Waystep`, the screens
    // already plugged in are detected, and the Wayland socket name is
    // published for programs launched afterwards.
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
        keyboards: Vec::new(),
    });
    device_changed(data);
    // Waystep is the session here: its socket (and its name) go to the
    // programs it starts, to D-Bus and to systemd.
    crate::environment::export_session(&data.socket_name);
    Ok(())
}

/// Lights the Num/Caps/Scroll lamps of every keyboard as the seat's lock
/// state says (libinput writes the LED events to the devices). Without
/// this, the physical lamps would never change under Waystep. Does
/// nothing in the nested (winit) backend.
pub fn update_leds(state: &mut Waystep, leds: smithay::input::keyboard::LedState) {
    let Some(udev) = state.udev.as_mut() else {
        return;
    };
    let mut flags = input::Led::empty();
    if leds.num == Some(true) {
        flags |= input::Led::NUMLOCK;
    }
    if leds.caps == Some(true) {
        flags |= input::Led::CAPSLOCK;
    }
    if leds.scroll == Some(true) {
        flags |= input::Led::SCROLLLOCK;
    }
    for keyboard in &mut udev.keyboards {
        keyboard.led_update(flags);
    }
}

/// Default device settings: tap-to-click on touchpads.
///
/// `let _ = …` deliberately ignores the result: a device that rejects the
/// setting can still be used.
fn configure_device(device: &mut input::Device) {
    if device.has_capability(DeviceCapability::Pointer) && device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(true);
    }
}

/// Called after each loop iteration: VT switch requested from the keyboard.
///
/// The Ctrl+Alt+Fn shortcut is recognized while processing input, which only
/// records the request in `pending_vt`; the actual switch happens here,
/// outside that processing.
pub fn after_dispatch(state: &mut Waystep) {
    // Pattern on a pair: the branch only runs if both values are `Some`.
    // `take()` consumes the request so that it is handled only once.
    if let (Some(vt), Some(udev)) = (state.pending_vt.take(), state.udev.as_mut()) {
        tracing::info!(vt, "virtual console switch");
        if let Err(err) = udev.session.change_vt(vt) {
            tracing::warn!(?err, "cannot switch VT");
        }
    }
}

/// Default scale of a screen without settings: based on its density (if known).
///
/// Density in dots per inch = width in pixels / width in inches.
/// Thresholds: 192 dpi and above → ×2, 144 dpi and above → ×1.5, otherwise
/// ×1. A zero physical width (screen that does not report it) gives ×1.
fn auto_scale(mode_w: u16, width_mm: u32) -> f64 {
    if width_mm == 0 {
        return 1.0;
    }
    let dpi = mode_w as f64 / (width_mm as f64 / 25.4);
    // `match` with guards (`if …`): the first arm whose condition is true
    // wins.
    match dpi {
        d if d >= 192.0 => 2.0,
        d if d >= 144.0 => 1.5,
        _ => 1.0,
    }
}

/// Reads the GPU's connectors again and handles every plug or unplug seen
/// since the previous read.
///
/// Called at startup (screens already present) and on every udev event
/// concerning the GPU. Events without an available CRTC are ignored: the GPU
/// has no free circuit left for that screen.
fn device_changed(data: &mut CalloopData) {
    let Some(udev) = data.udev.as_mut() else {
        return;
    };
    // The events are copied into a `Vec` to release the borrow of `udev`:
    // the functions called next need the whole of `data`.
    let events = match udev.scanner.scan_connectors(udev.manager.device()) {
        Ok(result) => result.into_iter().collect::<Vec<_>>(),
        Err(err) => {
            tracing::warn!(?err, "cannot read the connectors");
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

/// Brings up a screen that has just been plugged in (or is present at startup).
///
/// Picks the mode, scale, position and rotation (the user's KDL
/// configuration, otherwise automatic values), creates the `Output` and its
/// Wayland global, places the screen in the workspace space, then
/// initializes the DRM output and schedules a first render. If DRM fails,
/// everything created so far is undone.
fn connector_connected(data: &mut CalloopData, connector: connector::Info, crtc: crtc::Handle) {
    let state = &mut *data;
    // Step 1: screen name in the usual format ("HDMI-A-1", "eDP-1"), the one
    // used in the configuration.
    let name = format!(
        "{}-{}",
        connector.interface().as_str(),
        connector.interface_id()
    );
    let conf = state.config.output(&name).cloned();
    // Step 2: mode selection. The "preferred" mode declared by the screen is
    // the default; failing that, the first one in the list.
    let preferred = connector
        .modes()
        .iter()
        .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
        .or_else(|| connector.modes().first())
        .copied();
    // Configured mode (resolution, and refresh rate if given, otherwise the
    // highest one).
    let configured = conf.as_ref().and_then(|c| c.mode).and_then(|want| {
        let found = pick_mode(connector.modes(), want.width, want.height, want.refresh_mhz);
        if found.is_none() {
            tracing::warn!(%name, ?want, "configured mode unknown to the output");
        }
        found
    });
    let Some(drm_mode) = configured.or(preferred) else {
        tracing::warn!(%name, "no display mode");
        return;
    };
    // Step 3: scale (configured, otherwise derived from the density).
    let wl_mode = WlMode::from(drm_mode);
    let (w_mm, h_mm) = connector.size().unwrap_or((0, 0));
    let scale = state
        .config
        .output_scale(&name)
        .unwrap_or_else(|| auto_scale(drm_mode.size().0, w_mm));

    // Step 4: creation of the `Output` and of its `wl_output` global, through
    // which clients discover the screen.
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (w_mm as i32, h_mm as i32).into(),
            subpixel: connector.subpixel().into(),
            make: "Unknown".into(),
            model: "Unknown".into(),
        },
    );
    let global = output.create_global::<Waystep>(&state.display_handle.clone());

    // Configured position, otherwise left to right in detection order.
    // `auto_x`: right edge of the rightmost screen already placed.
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
    // Step 5: advertise all the screen's modes (useful to configuration
    // tools via wlr-output-management), then the current state: mode, scale,
    // position and rotation.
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
    tracing::info!(%name, mode = ?drm_mode.size(), refresh = drm_mode.vrefresh(), scale, "output connected");

    // Step 6: hardware side. Fetch the CRTC's planes, then initialize the
    // DRM output (buffer allocation, mode setting).
    let Some(udev) = state.udev.as_mut() else {
        return;
    };
    let mut planes = udev.manager.device().planes(&crtc).ok();
    // Overlay planes cause trouble with the proprietary NVIDIA driver.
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

    // `::<_, render::WaystepElement<GlesRenderer>>` ("turbofish") spells out
    // a generic parameter the compiler cannot infer: the type of the
    // elements that will be drawn on this output.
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
            // Failure: remove the screen from the space along with its
            // global, so as not to leave a ghost screen to clients.
            tracing::warn!(%name, ?err, "cannot initialize the output");
            state.space.unmap_output(&output);
            data.display_handle.remove_global::<Waystep>(global);
            return;
        }
    };
    // Step 7: the screen is registered and drawn as soon as possible.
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

/// The screen's mode with this size; at the requested refresh rate (mHz,
/// within 0.5 Hz) or, if none is requested (0), the highest one.
///
/// Iterator chain: filter by size, then by refresh rate, and keep the mode
/// with the highest refresh rate. `None` if none fits.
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

/// Changes a screen's resolution (wlr-output-management).
///
/// Called by `output_management.rs` when a tool such as `wlr-randr` asks for
/// another mode. Returns `false` if the screen or the mode is unknown, if
/// the GPU rejects the change, or in nested mode.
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
        tracing::warn!(?err, "cannot change mode");
        return false;
    }
    output.change_current_state(Some(WlMode::from(drm_mode)), None, None, None);
    schedule_render(udev, crtc, Duration::ZERO);
    true
}

/// Removes an unplugged screen: closes its "layer-shell" surfaces (bars,
/// wallpapers), removes it from the space and deletes its Wayland global.
fn connector_disconnected(data: &mut CalloopData, _connector: connector::Info, crtc: crtc::Handle) {
    let Some(udev) = data.udev.as_mut() else {
        return;
    };
    if let Some(surface) = udev.surfaces.remove(&crtc) {
        tracing::info!(name = %surface.output.name(), "output disconnected");
        // The bars and wallpapers of this screen are closed: their clients
        // recreate them on the remaining screens if they wish.
        // The `{ … }` block limits the lifetime of `map` (a lock on the
        // screen's layer map), released before what follows.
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

/// Schedules a render of a screen in `delay`, never keeping two pending
/// renders for the same screen.
///
/// If a render is already planned earlier (or at the same time), nothing is
/// done. If it is planned later (typically the slow poll of an idle screen),
/// it is cancelled and replaced by the new one. The timer is a one-shot
/// calloop source (`TimeoutAction::Drop`).
fn schedule_render(udev: &UdevData, crtc: crtc::Handle, delay: Duration) {
    let due = Instant::now() + delay;
    if let Some((token, at)) = udev.scheduled.borrow().get(&crtc).copied() {
        if at <= due {
            return;
        }
        // A sooner render is requested: it replaces the slow poll.
        udev.loop_handle.remove(token);
    }
    // The timer closure keeps its own `Rc` to the table of scheduled renders
    // (a clone of the counter, not of the data) to remove itself from it when
    // it fires.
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
        Err(err) => tracing::warn!(?err, "render scheduling"),
    }
}

/// Something may have changed on screen (client, input, menu…): idle
/// screens are redrawn right away. No effect in nested mode.
///
/// Called from many modules (input, XWayland, IPC, menus, hover…). Costs
/// almost nothing if no screen is idle; a screen with a frame in flight will
/// be restarted by its vblank anyway.
pub fn wake(state: &mut Waystep) {
    let Some(udev) = state.udev.as_mut() else {
        return;
    };
    if !udev.active || udev.idle.is_empty() {
        return;
    }
    // `drain()` empties the set while yielding its elements: the screens
    // leave the idle state and are redrawn immediately.
    let idle: Vec<_> = udev.idle.drain().collect();
    for crtc in idle {
        schedule_render(udev, crtc, Duration::ZERO);
    }
}

/// Vblank received for this CRTC: the submitted frame is on screen. We tell
/// Smithay (which releases the previous buffer) and chain on to the next
/// frame, unless the session is paused.
fn frame_finish(data: &mut CalloopData, crtc: crtc::Handle) {
    let Some(udev) = data.udev.as_mut() else {
        return;
    };
    let Some(surface) = udev.surfaces.get_mut(&crtc) else {
        return;
    };
    if let Err(err) = surface.drm_output.frame_submitted() {
        tracing::warn!(?err, "end of frame");
    }
    if udev.active {
        schedule_render(udev, crtc, Duration::ZERO);
    }
}

/// Draws one frame on a screen and decides what comes next (vblank, idle or
/// retry).
///
/// Only called by the timers of [`schedule_render`]. Prepares the state
/// (miniaturized windows, window refitting, idle inhibition), gathers the
/// elements to draw (cursor first, so that it is on top), asks Smithay to
/// render, handles pending screen captures, then sends the "frame" events
/// to clients.
fn render_surface(data: &mut CalloopData, crtc: crtc::Handle) {
    // The renderer lives in `state.udev`; it is borrowed for the duration of
    // the frame. Rust forbids borrowing `data.udev` mutably while passing the
    // whole of `data` to the render functions: so `UdevData` is moved out of
    // `data` with `take()` and put back on every exit path of the function.
    let Some(mut udev) = data.udev.take() else {
        return;
    };
    // Session paused (another console is shown): no rendering and no
    // rescheduling; resuming the session will restart every screen.
    if !udev.active {
        data.udev = Some(udev);
        return;
    }
    let Some(surface) = udev.surfaces.get_mut(&crtc) else {
        data.udev = Some(udev);
        return;
    };
    // Step 1: update the compositor state before drawing.
    let output = surface.output.clone();
    let state = &mut *data;
    state.prune_miniaturized();
    state.refit_windows();
    state.update_idle_inhibit();

    // Step 2: elements to draw, from foreground to background.
    let mut elements = render::cursor_elements(state, &mut udev.renderer, &output);
    elements.extend(render::output_elements(state, &mut udev.renderer, &output));

    // Step 3: rendering. Frame duration in ms (the refresh rate is in mHz),
    // used to retry after a failure. Smithay compares the scene with the
    // previous one: `is_empty` means nothing changed, so there is nothing to
    // send to the screen.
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
                tracing::warn!(?err, "queuing the frame");
                failed = true;
                false
            }
        },
        Ok(_) => false,
        Err(err) => {
            tracing::warn!(?err, "rendering the frame");
            failed = true;
            false
        }
    };
    // Step 4: the elements borrow the state; they are released (`drop`)
    // before handling screen captures and notifying clients.
    drop(elements);
    crate::screencopy::process(state, &mut udev.renderer, &output);

    render::post_render(state, &output);
    // Frame queued: the vblank will trigger the next render. Otherwise the
    // screen is idle until the next event (or the slow poll); after a
    // failure, retry at the next frame.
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

/// Import of client dmabuf buffers (`linux-dmabuf` protocol).
///
/// `impl Trait for Type`: Waystep provides the methods Smithay expects in
/// order to handle this protocol. A buffer is accepted if the renderer can
/// import it; otherwise the client is told about the failure and can fall
/// back to another format. In nested mode (`udev` absent), everything is
/// rejected.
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
// Smithay macro that routes the dmabuf protocol messages to the
// implementation above.
delegate_dmabuf!(Waystep);

/// Unit tests: `#[cfg(test)]` compiles this module only for `cargo test`;
/// each `#[test]` function is an independent test.
/// Here we check the automatic scale thresholds on real screens.
#[cfg(test)]
mod tests {
    use super::auto_scale;

    #[test]
    fn auto_scale_from_density() {
        // 27" 4K (597 mm) ≈ 163 dpi → 1.5; 15.6" 4K (344 mm) ≈ 283 dpi → 2.
        assert_eq!(auto_scale(3840, 597), 1.5);
        assert_eq!(auto_scale(3840, 344), 2.0);
        // 24" 1080p (531 mm) ≈ 92 dpi → 1; unknown size → 1.
        assert_eq!(auto_scale(1920, 531), 1.0);
        assert_eq!(auto_scale(3840, 0), 1.0);
    }
}
