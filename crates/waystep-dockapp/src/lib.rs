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

pub mod widgets;

pub use tiny_skia;
use tiny_skia::Pixmap;
pub use waystep_render::{theme::Rgba, Align, TextRenderer};

/// Comportement d'une dock-app.
pub trait DockApp {
    /// Identifiant stable (ex. `waystep-clock`).
    fn app_id(&self) -> String;

    /// Dessine la tuile. `canvas` mesure `taille logique × scale` pixels
    /// (128×128 à 2× pour une tuile de 64 pt) ; il est vidé (transparent)
    /// avant chaque appel.
    fn draw(&mut self, canvas: &mut Pixmap, scale: f64);

    /// Intervalle de l'appel périodique à [`DockApp::tick`] ; `None` = la
    /// tuile n'est redessinée que sur événement (clic, changement de scale).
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
    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        false
    }
}

/// Erreurs fatales du SDK.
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

struct State<A: DockApp> {
    registry: RegistryState,
    seat: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    surface: wl_surface::WlSurface,
    dockapp: WaystepDockappV1,
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    /// Taille logique imposée par le compositeur.
    size: Option<(u32, u32)>,
    scale: f64,
    app: A,
    dirty: bool,
    exit: bool,
}

impl<A: DockApp> State<A> {
    fn redraw(&mut self) {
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
        let Some(mut pixmap) = Pixmap::new(pw, ph) else {
            return;
        };
        self.app.draw(&mut pixmap, scale);

        let stride = pw as i32 * 4;
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(pw as i32, ph as i32, stride, wl_shm::Format::Argb8888)
        else {
            tracing::warn!("tampon partagé indisponible");
            return;
        };
        // tiny-skia : RGBA prémultiplié ; wl_shm ARGB8888 : octets B, G, R, A.
        for (dst, src) in canvas
            .chunks_exact_mut(4)
            .zip(pixmap.data().chunks_exact(4))
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        match &self.viewport {
            Some(viewport) => {
                self.surface.set_buffer_scale(1);
                viewport.set_destination(w as i32, h as i32);
            }
            None => self.surface.set_buffer_scale(scale as i32),
        }
        if buffer.attach_to(&self.surface).is_err() {
            return;
        }
        self.surface.damage_buffer(0, 0, pw as i32, ph as i32);
        self.surface.commit();
        self.dirty = false;
    }
}

/// Lance la dock-app jusqu'à ce que le compositeur la retire.
pub fn run<A: DockApp + 'static>(app: A) -> Result<(), Error> {
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init::<State<A>>(&conn)?;
    let qh = event_queue.handle();

    let compositor =
        CompositorState::bind(&globals, &qh).map_err(|_| Error::MissingGlobal("wl_compositor"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|_| Error::MissingGlobal("wl_shm"))?;
    let manager: WaystepDockappManagerV1 = globals
        .bind(&qh, 1..=1, ManagerData)
        .map_err(|_| Error::MissingGlobal("waystep_dockapp_manager_v1"))?;

    let surface = compositor.create_surface(&qh);
    let (fractional, viewport) = bind_scaling(&globals, &qh, &surface);
    let dockapp = manager.get_dockapp(&surface, app.app_id(), &qh, DockappData);
    surface.commit();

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

    let mut event_loop: EventLoop<State<A>> =
        EventLoop::try_new().map_err(|e| Error::EventLoop(e.to_string()))?;
    WaylandSource::new(conn, event_queue)
        .insert(event_loop.handle())
        .map_err(|e| Error::EventLoop(e.to_string()))?;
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

    while !state.exit {
        event_loop
            .dispatch(Duration::from_millis(500), &mut state)
            .map_err(|e| Error::EventLoop(e.to_string()))?;
        if state.dirty {
            state.redraw();
        }
    }
    state.dockapp.destroy();
    Ok(())
}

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

struct ManagerData;
struct DockappData;
struct FractionalData;
struct Unit;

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

macro_rules! ignore_events {
    ($($iface:ty),*) => {$(
        impl<A: DockApp> Dispatch2<$iface, State<A>> for Unit {
            fn event(&self, _: &mut State<A>, _: &$iface, _: <$iface as Proxy>::Event, _: &Connection, _: &QueueHandle<State<A>>) {}
        }
    )*};
}
ignore_events!(WpFractionalScaleManagerV1, WpViewporter, WpViewport);

// --- Gestionnaires SCTK ------------------------------------------------------

impl<A: DockApp + 'static> CompositorHandler for State<A> {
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

impl<A: DockApp + 'static> OutputHandler for State<A> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl<A: DockApp + 'static> SeatHandler for State<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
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
            if let PointerEventKind::Press { button, .. } = e.kind {
                if self.app.on_click(e.position.0, e.position.1, button) {
                    self.dirty = true;
                }
            }
        }
    }
}

impl<A: DockApp + 'static> ShmHandler for State<A> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl<A: DockApp + 'static> ProvidesRegistryState for State<A> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(@<A: DockApp + 'static> State<A>);
smithay_client_toolkit::delegate_dispatch2!(@<A: DockApp + 'static> State<A>);
