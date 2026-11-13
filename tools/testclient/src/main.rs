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

use std::{io::Write, time::Duration};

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
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, QueueHandle,
};

/// Écrit une ligne d'événement et la vide immédiatement (le test lit en direct).
fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

#[derive(Debug)]
struct Args {
    layer_mode: bool,
    lock_mode: bool,
    title: String,
    color: u32,
    size: (u32, u32),
    maximize: bool,
    fullscreen: bool,
    popup: bool,
    layer: Option<Layer>,
    anchor: Anchor,
    exclusive: i32,
    keyboard: Option<KeyboardInteractivity>,
}

fn parse_args() -> Result<Args, String> {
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
    match it.next().as_deref() {
        Some("window") => {}
        Some("layer") => a.layer_mode = true,
        Some("lock") => a.lock_mode = true,
        _ => return Err("usage : waystep-testclient window|layer|lock [options]".into()),
    }
    while let Some(opt) = it.next() {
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

enum Main {
    Window(Window),
    Layer(LayerSurface),
    Lock {
        lock: SessionLock,
        surface: wl_surface::WlSurface,
        lock_surface: Option<SessionLockSurface>,
    },
}

impl Main {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Main::Window(w) => w.wl_surface(),
            Main::Layer(l) => l.wl_surface(),
            Main::Lock { surface, .. } => surface,
        }
    }
}

struct App {
    registry: RegistryState,
    seat: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    compositor: CompositorState,
    xdg: Option<XdgShell>,
    main: Main,
    size: (u32, u32),
    color: u32,
    configured: bool,
    want_popup: bool,
    popup: Option<(Popup, (u32, u32))>,
    wl_seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    exit: bool,
}

impl App {
    fn paint(&mut self, surface: &wl_surface::WlSurface, (w, h): (u32, u32), color: u32) {
        let (w, h) = (w.max(1), h.max(1));
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
        else {
            emit("error buffer");
            return;
        };
        let px = (0xff00_0000 | color).to_le_bytes();
        for chunk in canvas.chunks_exact_mut(4) {
            chunk.copy_from_slice(&px);
        }
        surface.damage_buffer(0, 0, w as i32, h as i32);
        if buffer.attach_to(surface).is_ok() {
            surface.commit();
        }
    }

    fn open_popup(&mut self, qh: &QueueHandle<Self>, at: (f64, f64), serial: u32) {
        let (Some(xdg), Some(seat)) = (&self.xdg, &self.wl_seat) else {
            return;
        };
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
        if let Main::Layer(layer) = &self.main {
            layer.get_popup(popup.xdg_popup());
        }
        popup.xdg_popup().grab(seat, serial);
        popup.wl_surface().commit();
        self.popup = Some((popup, size));
        emit("popup-opened");
    }
}

mod sandbox;

fn main() {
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
    let conn = Connection::connect_to_env().expect("connexion Wayland");
    let (globals, queue) = registry_queue_init(&conn).expect("registre");
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm");
    let surface = compositor.create_surface(&qh);

    let (main, xdg) = if args.lock_mode {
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
        let xdg = XdgShell::bind(&globals, &qh).ok();
        (Main::Layer(layer), xdg)
    } else {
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
    let mut event_loop: EventLoop<App> = EventLoop::try_new().expect("boucle");
    let watch = conn.clone();
    WaylandSource::new(conn, queue)
        .insert(event_loop.handle())
        .expect("source Wayland");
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

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        emit("close");
        self.exit = true;
    }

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
        let surface = window.wl_surface().clone();
        self.paint(&surface, self.size, self.color);
    }
}

impl PopupHandler for App {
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

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup) {
        emit("popup-done");
        self.popup = None;
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        emit("layer-closed");
        self.exit = true;
    }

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

impl SessionLockHandler for App {
    fn locked(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: SessionLock) {
        emit("locked");
        let Some(output) = self.outputs.outputs().next() else {
            emit("error no-output");
            return;
        };
        if let Main::Lock {
            lock,
            surface,
            lock_surface,
        } = &mut self.main
        {
            *lock_surface = Some(lock.create_lock_surface(surface.clone(), &output, qh));
        }
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        emit("lock-finished");
        self.exit = true;
    }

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

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.wl_seat = Some(seat);
    }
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
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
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

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            let PointerEventKind::Press { button, serial, .. } = e.kind else {
                continue;
            };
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

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);
