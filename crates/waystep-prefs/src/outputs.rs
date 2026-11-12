// SPDX-License-Identifier: GPL-3.0-or-later
//! Écrans de la session, lus et réglés par `wlr-output-management`
//! (comme wlr-randr) : résolution, rotation, échelle, position.

use std::sync::{Arc, Mutex};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    /// mHz.
    pub refresh: i32,
    pub preferred: bool,
}

impl Mode {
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
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub modes: Vec<Mode>,
    pub current: Option<Mode>,
    pub position: (i32, i32),
    pub transform: Transform,
    pub scale: f64,
}

/// Réglages voulus pour un écran.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub name: String,
    pub mode: Option<(i32, i32, i32)>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
}

#[derive(Default)]
struct HeadData {
    head: Option<Head>,
    modes: Vec<(ZwlrOutputModeV1, Arc<Mutex<Mode>>)>,
    current: Option<ZwlrOutputModeV1>,
}

#[derive(Default)]
struct State {
    heads: Vec<(ZwlrOutputHeadV1, Arc<Mutex<HeadData>>)>,
    serial: Option<u32>,
    result: Option<Result<(), String>>,
}

struct Client {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    manager: ZwlrOutputManagerV1,
}

impl Client {
    fn connect() -> Result<Client, String> {
        let conn =
            Connection::connect_to_env().map_err(|e| format!("pas de session Wayland : {e}"))?;
        let (globals, mut queue) =
            registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let manager: ZwlrOutputManagerV1 = globals
            .bind(&qh, 1..=4, ())
            .map_err(|_| "le compositeur ne permet pas de régler les écrans".to_owned())?;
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

    fn heads(&self) -> Vec<Head> {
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
pub fn apply(settings: &[Setting]) -> Result<(), String> {
    let mut client = Client::connect()?;
    let qh = client.queue.handle();
    let serial = client.state.serial.unwrap_or(0);
    let config = client.manager.create_configuration(serial, &qh, ());
    for (head, data) in &client.state.heads {
        let d = data.lock().unwrap();
        let Some(info) = &d.head else { continue };
        let ch = config.enable_head(head, &qh, ());
        let Some(s) = settings.iter().find(|s| s.name == info.name) else {
            continue;
        };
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
    config.apply();
    while client.state.result.is_none() {
        client
            .queue
            .blocking_dispatch(&mut client.state)
            .map_err(|e| e.to_string())?;
    }
    let _ = client.conn.flush();
    client.state.result.take().unwrap_or(Ok(()))
}

/// Nom de rotation tel qu'écrit dans la configuration.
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

    event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, Arc::new(Mutex::new(empty_mode())))
    ]);
}

fn empty_mode() -> Mode {
    Mode {
        width: 0,
        height: 0,
        refresh: 0,
        preferred: false,
    }
}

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
