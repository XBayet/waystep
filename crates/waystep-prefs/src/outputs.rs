// SPDX-License-Identifier: GPL-3.0-or-later
//! Outputs (screens) of the session, read and configured through
//! `wlr-output-management` (like wlr-randr): resolution, rotation, scale,
//! position.
//!
//! Under Wayland, an ordinary program (a "client") does not configure the
//! screens itself: it asks the compositor through a *protocol*, that is a
//! set of typed messages exchanged over the Wayland socket. The
//! `wlr-output-management` protocol describes each screen ("head") and its
//! modes, then lets the client submit a complete configuration that the
//! compositor accepts or rejects as a whole. This module is its client
//! side, used by the "Outputs" page of `gui.rs` and by `cli.rs`. (The
//! persistent configuration is written to the KDL file by
//! `ConfigEditor::set_output`, elsewhere.)
//!
//! How it works with the `wayland-client` library:
//! - each protocol object (manager, head, mode, configuration) is a
//!   *proxy* on the client side; the compositor's messages arrive as
//!   events on these proxies;
//! - events pile up in a queue (`EventQueue`) and are delivered by
//!   `blocking_dispatch` to the application state (`State`), through the
//!   `Dispatch` trait implemented once per object type;
//! - each proxy can carry "user data", here an `Arc<Mutex<…>>` where the
//!   information about the head or mode accumulates as events arrive;
//! - the manager's `done` event, together with a *serial* (a number that
//!   identifies the described state), marks the end of a consistent
//!   description. A configuration submitted with a stale serial is
//!   cancelled by the compositor.
//!
//! Rust notions met here: traits (`impl Dispatch<…> for State`),
//! generics, `Arc<Mutex<…>>` (sharing between several owners with a lock;
//! required by the library, which wants user data that can be shared
//! between threads), `let … else`, `if let`, macros
//! (`event_created_child!`), `#[derive]`, `pub use` (re-export).

use std::sync::{Arc, Mutex};

// `pub use` re-exports `Transform`: the other modules (gui, cli) can write
// `outputs::Transform` without depending directly on `wayland-client`.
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

/// A display mode offered by a screen (resolution and refresh rate).
///
/// `Copy` (in the `derive`) makes copies implicit, as for an integer: the
/// type is small and owns no resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    /// mHz.
    pub refresh: i32,
    /// Mode recommended by the screen (often its native resolution).
    pub preferred: bool,
}

impl Mode {
    /// Displayed label: `1920 × 1080 — 60.00 Hz` (refresh converted from
    /// mHz to Hz).
    pub fn label(&self) -> String {
        format!(
            "{} × {} — {:.2} Hz",
            self.width,
            self.height,
            self.refresh as f64 / 1000.0
        )
    }
}

/// A screen as the session describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    /// Connector name (`DP-1`, `HDMI-A-1`…), key of the settings.
    pub name: String,
    /// Manufacturer and model, for display.
    pub description: String,
    pub enabled: bool,
    pub modes: Vec<Mode>,
    /// Current mode; `None` if the screen is off or the mode unknown.
    pub current: Option<Mode>,
    /// Position in the global space, in logical pixels.
    pub position: (i32, i32),
    pub transform: Transform,
    pub scale: f64,
}

/// Wanted settings for a screen.
///
/// Each `None` field means "do not change". `mode` is a triple (width,
/// height, refresh in mHz); a zero refresh means "any".
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub name: String,
    pub mode: Option<(i32, i32, i32)>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

/// Data attached to each head proxy, filled in as events arrive.
///
/// Next to each `Mode` we keep the matching proxy, because choosing a mode
/// means sending that proxy back to the compositor, and the "current mode"
/// event only designates the mode by its proxy.
#[derive(Default)]
struct HeadData {
    head: Option<Head>,
    modes: Vec<(ZwlrOutputModeV1, Arc<Mutex<Mode>>)>,
    current: Option<ZwlrOutputModeV1>,
}

/// Application state as seen by the Wayland event queue: every announced
/// head, the last serial received and the result of a submitted
/// configuration (`None` as long as the compositor has not answered).
#[derive(Default)]
struct State {
    heads: Vec<(ZwlrOutputHeadV1, Arc<Mutex<HeadData>>)>,
    serial: Option<u32>,
    result: Option<Result<(), String>>,
}

/// Wayland connection opened for the duration of one read or one change.
///
/// It is not kept: each call to [`list`] or [`apply`] reconnects, which
/// guarantees an up-to-date description.
struct Client {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    manager: ZwlrOutputManagerV1,
}

impl Client {
    /// Connects to the compositor and waits for the complete description of
    /// the screens (first `done` event).
    fn connect() -> Result<Client, String> {
        // Step 1: connect to the socket named by `WAYLAND_DISPLAY`.
        let conn =
            Connection::connect_to_env().map_err(|e| format!("pas de session Wayland : {e}"))?;
        // Step 2: read the registry. The compositor announces its "globals"
        // there, the entry points of each protocol it supports. `::<State>`
        // spells out the generic parameter (the state type).
        let (globals, mut queue) =
            registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        // Step 3: bind the output manager, accepting versions 1 to 4 of the
        // protocol. Missing: the compositor does not allow this setting
        // (this is not specific to Waystep).
        let manager: ZwlrOutputManagerV1 = globals
            .bind(&qh, 1..=4, ())
            .map_err(|_| "le compositeur ne permet pas de régler les écrans".to_owned())?;
        // Step 4: process events until `done`, which provides the serial.
        // In the meantime the heads and their modes arrive, dispatched to
        // the `Dispatch` implementations further down.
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

    /// Snapshot of the known screens, as plain values detached from the
    /// proxies.
    fn heads(&self) -> Vec<Head> {
        // For each head: lock its data (`lock()`), copy the description,
        // store the modes in it, then find the current mode by comparing
        // proxies. `unwrap()` on `lock()` only panics if another holder of
        // the lock panicked itself.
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

/// Screens of the session.
pub fn list() -> Result<Vec<Head>, String> {
    Ok(Client::connect()?.heads())
}

/// Applies settings (screens not mentioned keep theirs). Returns a readable
/// error if the session refuses (mode unknown to the screen…).
///
/// The protocol requires a complete configuration: every screen must be
/// either enabled or disabled in it. All known screens are therefore added
/// as enabled; only those mentioned in `settings` get new values, the
/// others keep theirs.
pub fn apply(settings: &[Setting]) -> Result<(), String> {
    // Step 1: fresh connection and creation of a configuration object tied
    // to the current serial (the compositor cancels if the state has
    // changed since).
    let mut client = Client::connect()?;
    let qh = client.queue.handle();
    let serial = client.state.serial.unwrap_or(0);
    let config = client.manager.create_configuration(serial, &qh, ());
    // Step 2: one entry per screen. `let … else` destructures or, failing
    // that, runs the `else` block, which must leave the iteration
    // (`continue`): head without a description, or head with no requested
    // setting.
    for (head, data) in &client.state.heads {
        let d = data.lock().unwrap();
        let Some(info) = &d.head else { continue };
        let ch = config.enable_head(head, &qh, ());
        let Some(s) = settings.iter().find(|s| s.name == info.name) else {
            continue;
        };
        // Mode: look among the announced modes for one with the right size
        // and a refresh within 0.5 Hz (or any if the requested refresh is
        // zero). Otherwise, a custom mode, which the screen may refuse.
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
        // Other settings, only when requested.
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
    // Step 3: submit and wait for the answer (success, failure or
    // cancellation), stored in `state.result` by `Dispatch` further down.
    config.apply();
    while client.state.result.is_none() {
        client
            .queue
            .blocking_dispatch(&mut client.state)
            .map_err(|e| e.to_string())?;
    }
    let _ = client.conn.flush();
    // `take()` moves the value out of the `Option`, leaving `None` in it.
    client.state.result.take().unwrap_or(Ok(()))
}

/// Rotation name as written in the configuration.
///
/// The `_` arm covers `Normal` and any value the library might add later:
/// since the `enum` is marked non-exhaustive, the compiler requires a
/// default arm.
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

/// Inverse of [`transform_name`]; also accepts `0` for `normal`. `None`
/// for an unknown name (the `return None` leaves the function from inside
/// the `match`).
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

// `Dispatch` implementations: one per protocol object type. Each
// `impl Dispatch<Object, Data> for State` tells the event queue what to do
// with an event received on an `Object` carrying some user `Data`. The
// compiler refuses to create an object whose events would have no handler.

/// Registry: nothing to do, `registry_queue_init` already collected the
/// list of globals at startup.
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

/// Output manager: announcement of each head, then `done` with the serial.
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
            // New head: remember its proxy and a clone of its shared data
            // (`Arc::clone` does not copy the content, it adds an owner).
            // The head's events will fill that same data.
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

    // The compositor creates the head objects itself (`head` event). This
    // macro states, for that event, the type of the created object and the
    // user data to attach to it: a `HeadData` whose description starts out
    // empty and is completed by the following events.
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

/// Head: its modes, its current mode and its properties, each in a
/// separate event.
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
        // First pass: events about modes are stored directly in `HeadData`,
        // then we return.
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
        // The others complete the head's description. The
        // `WEnum::Value(t)` pattern only keeps a rotation known to the
        // library; an unknown value is ignored.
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

    // As for heads: mode objects are created by the compositor (`mode`
    // event), with an empty `Mode` as starting data.
    event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, Arc::new(Mutex::new(empty_mode())))
    ]);
}

/// Blank mode, filled in later by the mode's events.
fn empty_mode() -> Mode {
    Mode {
        width: 0,
        height: 0,
        refresh: 0,
        preferred: false,
    }
}

/// Mode: size, refresh rate and "preferred" flag.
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

/// Submitted configuration: the compositor's answer. An unexpected event
/// leaves `result` at `None` (the `return` leaves before the assignment),
/// and [`apply`] keeps waiting.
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

/// Head entry inside a configuration: the protocol sends it no event, but
/// the trait must exist so that it can be created.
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
