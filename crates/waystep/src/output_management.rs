// SPDX-License-Identifier: GPL-3.0-or-later
//! Screen settings: `wlr-output-management-unstable-v1` (wlr-randr, kanshi,
//! wdisplays).
//!
//! Applied: resolution (the screen's modes; any mode when nested), rotation,
//! scale, position. Rejected: turning a screen off.
//!
//! # The protocol in brief
//!
//! A Wayland **protocol** is a set of objects and messages between client
//! and compositor. This one defines several:
//!
//! - `zwlr_output_manager_v1`: the **global** (the starting object the
//!   client discovers); the compositor announces the screens on it, then
//!   sends `done` with a **serial** identifying this version of the state;
//! - `zwlr_output_head_v1` ("head"): a screen as the client sees it (name,
//!   physical size, position, scale, rotation, current mode);
//! - `zwlr_output_mode_v1`: a mode (resolution + refresh rate) of a head;
//! - `zwlr_output_configuration_v1`: a change request that the client builds
//!   head by head, then submits with `test` (check only) or `apply`; the
//!   compositor answers `succeeded`, `failed` or `cancelled` (stale state);
//! - `zwlr_output_configuration_head_v1`: the settings requested for one head.
//!
//! # Place in the whole
//!
//! The global is created by [`create_global`] at startup. Other modules
//! call [`Waystep::output_management_refresh`] whenever the outputs change
//! (hotplug in `udev.rs`, reload in `ipc.rs`…). Mode changes go through
//! `Waystep::set_output_mode` (`outputs.rs`), which delegates to the
//! backend.
//!
//! # Notions met here
//!
//! - **`GlobalDispatch` / `Dispatch` traits**: wayland-server calls `bind`
//!   when a client binds the global, and `request` for every message
//!   received on an object. Each object carries "user data" (the third type
//!   parameter: `()`, `Output`, `ConfigData`…) that is handed back with each
//!   request.
//! - **`Arc<Mutex<…>>`**: the configuration being built is shared between
//!   the configuration object and its "configuration head" objects.
//!   wayland-server requires data that can be shared between threads, hence
//!   `Arc` (atomic reference counter) and `Mutex` (lock) rather than
//!   `Rc<RefCell<…>>`. `lock().unwrap()` takes the lock.
//! - **`std::mem::take`**: moves a value out of a field, leaving the default
//!   value behind, so it can be modified while `self` is borrowed.
//! - **`post_error`**: protocol error; the offending client is disconnected.

use std::sync::{Arc, Mutex};

use smithay::{
    output::{Mode, Output, Scale},
    reexports::{
        wayland_protocols_wlr::output_management::v1::server::{
            zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
            zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
            zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
            zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
            zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
        },
        wayland_server::{
            protocol::wl_output, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New,
            Resource, WEnum,
        },
    },
    utils::{Logical, Point, Transform},
};

use crate::Waystep;

/// Advertised protocol version (version 4 adds adaptive sync).
const VERSION: u32 = 4;

/// What a client sees of an output: the head and its modes.
struct Head {
    /// Output described by this head.
    output: Output,
    /// Client-side head object.
    head: ZwlrOutputHeadV1,
    /// Advertised modes, with the matching client-side mode object.
    modes: Vec<(Mode, ZwlrOutputModeV1)>,
    /// Last state sent, so that only the differences are sent afterwards.
    sent: HeadState,
}

/// Advertised state of an output.
///
/// `#[derive(PartialEq)]` allows comparing two states with `==` / `!=`.
#[derive(Debug, Clone, PartialEq)]
struct HeadState {
    mode: Option<Mode>,
    position: Point<i32, Logical>,
    transform: Transform,
    scale: f64,
}

/// A client bound to the global, and the heads announced to it.
struct Manager {
    manager: ZwlrOutputManagerV1,
    heads: Vec<Head>,
}

/// Protocol state, stored in `Waystep::output_management`.
pub struct OutputManagement {
    /// One manager per bound client.
    managers: Vec<Manager>,
    /// Serial of the current output state, sent with `done`. A
    /// configuration built on an older serial is cancelled.
    serial: u32,
}

/// Initial value written by hand (rather than derived) because the serial
/// must start at 1.
impl Default for OutputManagement {
    fn default() -> Self {
        // Never 0: wlr-randr expects a non-zero number.
        OutputManagement {
            managers: Vec::new(),
            serial: 1,
        }
    }
}

/// Settings requested for an output.
///
/// Each field is an `Option`: `None` = "no change requested".
#[derive(Debug, Default, Clone)]
struct HeadConfig {
    /// One of the screen's advertised modes.
    mode: Option<Mode>,
    /// Free-form mode (width, height, refresh rate in mHz), only accepted in
    /// nested mode.
    custom_mode: Option<(i32, i32, i32)>,
    position: Option<Point<i32, Logical>>,
    transform: Option<Transform>,
    scale: Option<f64>,
}

/// Configuration being built by a client.
pub struct PendingConfig {
    /// Serial the client based itself on.
    serial: u32,
    /// `None`: output to turn off.
    heads: Vec<(Output, Option<HeadConfig>)>,
    /// A configuration can only be used once (test or apply).
    used: bool,
}

/// Data of the configuration object: the shared configuration.
type ConfigData = Arc<Mutex<PendingConfig>>;
/// Data of a "configuration head" object: the shared configuration and the
/// index of the head in `heads` (`usize::MAX` = none).
type ConfigHeadData = (ConfigData, usize);

/// Creates the protocol's global; called once at startup.
pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Waystep, ZwlrOutputManagerV1, _>(VERSION, ());
}

use crate::outputs::user_transform;

impl Waystep {
    /// Current state of an output, in the form advertised to clients. The
    /// rotation is the one chosen by the user (`outputs.rs`), not the
    /// output's internal rotation.
    fn head_state(&self, output: &Output) -> HeadState {
        HeadState {
            mode: output.current_mode(),
            position: self
                .space
                .output_geometry(output)
                .map(|g| g.loc)
                .unwrap_or_default(),
            transform: user_transform(output),
            scale: output.current_scale().fractional_scale(),
        }
    }

    /// Creates an output's head for a client and sends it the whole state.
    ///
    /// Returns `None` if the client is gone or the object could not be
    /// created. The message order follows the protocol: head announcement,
    /// description, modes, then current state (without `done`, which the
    /// caller sends).
    fn announce_head(&self, manager: &ZwlrOutputManagerV1, output: &Output) -> Option<Head> {
        // Step 1: create the client-side head object; its user data is the
        // output, found again in the client's requests.
        let client = manager.client()?;
        let dh = &self.display_handle;
        let head = client
            .create_resource::<ZwlrOutputHeadV1, _, Waystep>(dh, manager.version(), output.clone())
            .ok()?;
        manager.head(&head);
        head.name(output.name());
        head.description(output.description());
        let props = output.physical_properties();
        if props.size.w > 0 && props.size.h > 0 {
            head.physical_size(props.size.w, props.size.h);
        }
        // Step 2: one mode object per screen mode, the preferred one marked.
        let mut modes = Vec::new();
        let preferred = output.preferred_mode();
        for mode in output.modes() {
            let Ok(res) = client.create_resource::<ZwlrOutputModeV1, _, Waystep>(
                dh,
                manager.version(),
                (output.clone(), mode),
            ) else {
                continue;
            };
            head.mode(&res);
            res.size(mode.size.w, mode.size.h);
            res.refresh(mode.refresh);
            if preferred == Some(mode) {
                res.preferred();
            }
            modes.push((mode, res));
        }
        // Messages added by a newer protocol version are only sent to the
        // clients that know it.
        if head.version() >= 2 {
            head.make(props.make.clone());
            head.model(props.model.clone());
        }
        // Step 3: full state.
        let sent = self.head_state(output);
        send_head_state(&head, &modes, &sent, None);
        Some(Head {
            output: output.clone(),
            head,
            modes,
            sent,
        })
    }

    /// To be called when the outputs change (hotplug, scale, position…):
    /// clients receive the differences, then `done`.
    ///
    /// For each client: heads of vanished outputs are closed (`finished`),
    /// new outputs are announced, the others updated. If anything changed,
    /// the serial moves forward and every client receives `done`: their
    /// in-progress configurations become stale.
    pub fn output_management_refresh(&mut self) {
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        // The client list is moved out of `self` for the duration of the
        // loop: `announce_head` borrows `self` for reading while the heads
        // are being modified, which Rust would reject on the same field.
        let mut managers = std::mem::take(&mut self.output_management.managers);
        let mut changed = false;
        for m in &mut managers {
            // Vanished outputs.
            m.heads.retain(|h| {
                let keep = outputs.contains(&h.output);
                if !keep {
                    for (_, mode) in &h.modes {
                        mode.finished();
                    }
                    h.head.finished();
                    changed = true;
                }
                keep
            });
            // New or modified outputs.
            for output in &outputs {
                match m.heads.iter_mut().find(|h| h.output == *output) {
                    None => {
                        if let Some(head) = self.announce_head(&m.manager, output) {
                            m.heads.push(head);
                            changed = true;
                        }
                    }
                    Some(h) => {
                        let now = self.head_state(output);
                        if now != h.sent {
                            send_head_state(&h.head, &h.modes, &now, Some(&h.sent));
                            h.sent = now;
                            changed = true;
                        }
                    }
                }
            }
        }
        self.output_management.managers = managers;
        if changed {
            // `wrapping_add` goes back to 0 after the maximum instead of
            // panicking; `max(1)` then avoids the value 0.
            self.output_management.serial = self.output_management.serial.wrapping_add(1).max(1);
            let serial = self.output_management.serial;
            for m in &self.output_management.managers {
                m.manager.done(serial);
            }
        }
    }

    /// Checks (and, if `apply`, applies) a configuration.
    ///
    /// Called by the client's `test` and `apply` requests. All checks happen
    /// before any change; applying follows, output by output.
    fn run_config(&mut self, config: &ZwlrOutputConfigurationV1, data: &ConfigData, apply: bool) {
        // Step 1: protocol checks (single use, up-to-date serial, every
        // output mentioned).
        let mut pending = data.lock().unwrap();
        if pending.used {
            config.post_error(
                zwlr_output_configuration_v1::Error::AlreadyUsed,
                "configuration déjà appliquée ou testée",
            );
            return;
        }
        pending.used = true;
        // Stale configuration (screen plugged in meanwhile): cancelled before
        // any other check; the client starts over with the new outputs.
        if pending.serial != self.output_management.serial {
            config.cancelled();
            return;
        }
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        if outputs
            .iter()
            .any(|o| !pending.heads.iter().any(|(h, _)| h == o))
        {
            config.post_error(
                zwlr_output_configuration_v1::Error::UnconfiguredHead,
                "toutes les sorties doivent être activées ou désactivées",
            );
            return;
        }
        // Step 2: check each output and prepare the list of changes.
        // Checks: modes known to the screen (or custom ones in nested mode),
        // reasonable scales. Turning a screen off is not supported.
        let mut changes = Vec::new();
        for (output, conf) in &pending.heads {
            let Some(conf) = conf else {
                tracing::info!(
                    output = output.name(),
                    "extinction d'un écran : non prise en charge"
                );
                config.failed();
                return;
            };
            // Selected mode and "custom" flag. The `match` on a pair handles
            // the four combinations; `_` accepts any value.
            let mode = match (conf.mode, conf.custom_mode) {
                (Some(m), _) => Some((m, false)),
                (None, Some((w, h, refresh))) => {
                    if !crate::outputs::is_nested(output) {
                        tracing::info!(
                            output = output.name(),
                            "mode personnalisé : non pris en charge sur un vrai écran"
                        );
                        config.failed();
                        return;
                    }
                    let refresh = if refresh > 0 { refresh } else { 60_000 };
                    Some((
                        Mode {
                            size: (w, h).into(),
                            refresh,
                        },
                        true,
                    ))
                }
                (None, None) => None,
            };
            if conf.scale.is_some_and(|s| !(0.5..=4.0).contains(&s)) {
                config.failed();
                return;
            }
            changes.push((
                output.clone(),
                mode,
                conf.transform,
                conf.scale,
                conf.position,
            ));
        }
        // The lock is released before applying: the functions called next do
        // not need it and may take some time.
        drop(pending);
        // Step 3: apply (`apply` request only). A mode rejected by the
        // backend aborts everything; clients then receive the actual state
        // of the outputs.
        if apply {
            for (output, mode, transform, scale, position) in changes {
                if let Some((mode, custom)) = mode {
                    if !self.set_output_mode(&output, mode, custom) {
                        tracing::warn!(output = output.name(), ?mode, "changement de mode refusé");
                        config.failed();
                        self.output_management_refresh();
                        return;
                    }
                }
                if let Some(t) = transform {
                    crate::outputs::set_user_transform(&output, t);
                }
                if let Some(scale) = scale {
                    output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
                }
                if let Some(pos) = position {
                    output.change_current_state(None, None, None, Some(pos));
                    self.space.map_output(&output, pos);
                }
                tracing::info!(
                    output = output.name(),
                    ?mode,
                    ?transform,
                    ?scale,
                    ?position,
                    "sortie réglée"
                );
            }
            // Open menus referred to the old geometry.
            self.close_menus();
            self.full_redraw = self.full_redraw.max(2);
            self.output_management_refresh();
        }
        config.succeeded();
    }
}

/// Sends a head's state (in full if `before` is `None`, otherwise only the
/// differences), without `done`.
///
/// `is_none_or(|b| …)` is true if `before` is absent, or if the condition
/// holds for its value: either send everything, or only what changed.
/// The current mode is only sent if it is one of the advertised modes.
fn send_head_state(
    head: &ZwlrOutputHeadV1,
    modes: &[(Mode, ZwlrOutputModeV1)],
    now: &HeadState,
    before: Option<&HeadState>,
) {
    if before.is_none() {
        head.enabled(1);
    }
    if before.is_none_or(|b| b.mode != now.mode) {
        if let Some((_, res)) = modes.iter().find(|(m, _)| Some(*m) == now.mode) {
            head.current_mode(res);
        }
    }
    if before.is_none_or(|b| b.position != now.position) {
        head.position(now.position.x, now.position.y);
    }
    if before.is_none_or(|b| b.transform != now.transform) {
        head.transform(wl_output::Transform::from(now.transform));
    }
    if before.is_none_or(|b| b.scale != now.scale) {
        head.scale(now.scale);
    }
    if before.is_none() && head.version() >= 4 {
        head.adaptive_sync(zwlr_output_head_v1::AdaptiveSyncState::Disabled);
    }
}

/// A client binds the global: all outputs are announced to it, then `done`,
/// and it is remembered for later updates.
impl GlobalDispatch<ZwlrOutputManagerV1, (), Waystep> for Waystep {
    /// Invisible to sandboxed applications (see [`crate::state::trusted`]).
    fn can_view(client: smithay::reexports::wayland_server::Client, _: &()) -> bool {
        crate::state::trusted(&client)
    }

    fn bind(
        state: &mut Waystep,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrOutputManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        let manager = data_init.init(resource, ());
        let outputs: Vec<Output> = state.space.outputs().cloned().collect();
        let heads = outputs
            .iter()
            .filter_map(|o| state.announce_head(&manager, o))
            .collect();
        manager.done(state.output_management.serial);
        state
            .output_management
            .managers
            .push(Manager { manager, heads });
    }
}

/// Requests on the manager: create a configuration (carrying the serial the
/// client saw), or stop receiving updates.
impl Dispatch<ZwlrOutputManagerV1, (), Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                data_init.init(
                    id,
                    Arc::new(Mutex::new(PendingConfig {
                        serial,
                        heads: Vec::new(),
                        used: false,
                    })),
                );
            }
            zwlr_output_manager_v1::Request::Stop => {
                state
                    .output_management
                    .managers
                    .retain(|m| m.manager != *manager);
                manager.finished();
            }
            _ => {}
        }
    }

    /// Object destroyed (client gone): forget it.
    fn destroyed(
        state: &mut Waystep,
        _: smithay::reexports::wayland_server::backend::ClientId,
        manager: &ZwlrOutputManagerV1,
        _: &(),
    ) {
        state
            .output_management
            .managers
            .retain(|m| m.manager != *manager);
    }
}

impl Dispatch<ZwlrOutputHeadV1, Output, Waystep> for Waystep {
    fn request(
        _: &mut Waystep,
        _: &Client,
        _: &ZwlrOutputHeadV1,
        _: zwlr_output_head_v1::Request,
        _: &Output,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
        // Only request: release (destructor).
    }
}

/// Mode objects have no useful request (only `release`).
impl Dispatch<ZwlrOutputModeV1, (Output, Mode), Waystep> for Waystep {
    fn request(
        _: &mut Waystep,
        _: &Client,
        _: &ZwlrOutputModeV1,
        _: zwlr_output_mode_v1::Request,
        _: &(Output, Mode),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
    }
}

/// Building a configuration: the client enables (`enable_head`) or disables
/// (`disable_head`) each head, then asks for `test` or `apply`.
impl Dispatch<ZwlrOutputConfigurationV1, ConfigData, Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        config: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &ConfigData,
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        use zwlr_output_configuration_v1::Request;
        match request {
            // Enabling a head: create the "configuration head" object that
            // will receive its settings, with the index of its entry in
            // `heads`. The protocol requires creating the `id` object even
            // when refusing, hence the `usize::MAX` index ("none").
            Request::EnableHead { id, head } => {
                let output = head.data::<Output>().cloned();
                let mut pending = data.lock().unwrap();
                let Some(output) = output else {
                    // Unknown head: the object is created but sets nothing.
                    drop(pending);
                    data_init.init(id, (data.clone(), usize::MAX));
                    return;
                };
                if pending.heads.iter().any(|(o, _)| *o == output) {
                    drop(pending);
                    data_init.init(id, (data.clone(), usize::MAX));
                    config.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                        "sortie déjà configurée",
                    );
                    return;
                }
                pending.heads.push((output, Some(HeadConfig::default())));
                let index = pending.heads.len() - 1;
                drop(pending);
                data_init.init(id, (data.clone(), index));
            }
            // Disabling: recorded (`None`), then rejected by `run_config`.
            Request::DisableHead { head } => {
                let Some(output) = head.data::<Output>().cloned() else {
                    return;
                };
                let mut pending = data.lock().unwrap();
                if pending.heads.iter().any(|(o, _)| *o == output) {
                    config.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                        "sortie déjà configurée",
                    );
                    return;
                }
                pending.heads.push((output, None));
            }
            Request::Apply => state.run_config(config, data, true),
            Request::Test => state.run_config(config, data, false),
            _ => {}
        }
    }
}

/// Settings of an enabled head. Each setting can only be given once
/// (`AlreadySet` error otherwise); obviously invalid values are rejected
/// with a protocol error. Finer checks (mode accepted by the screen, scale
/// range) happen in `run_config`.
impl Dispatch<ZwlrOutputConfigurationHeadV1, ConfigHeadData, Waystep> for Waystep {
    fn request(
        _: &mut Waystep,
        _: &Client,
        res: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        (data, index): &ConfigHeadData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
        use zwlr_output_configuration_head_v1::{Error, Request};
        let mut pending = data.lock().unwrap();
        // Invalid index (rejected head) or disabled head: nothing to set.
        let Some((_, Some(conf))) = pending.heads.get_mut(*index) else {
            return;
        };
        // Small local closure for the "setting already given" error, shared
        // by every branch.
        let already = |res: &ZwlrOutputConfigurationHeadV1| {
            res.post_error(Error::AlreadySet, "réglage déjà donné");
        };
        match request {
            Request::SetMode { mode } => {
                if conf.mode.is_some() || conf.custom_mode.is_some() {
                    return already(res);
                }
                match mode.data::<(Output, Mode)>() {
                    Some((_, m)) => conf.mode = Some(*m),
                    None => res.post_error(Error::InvalidMode, "mode inconnu"),
                }
            }
            Request::SetCustomMode {
                width,
                height,
                refresh,
            } => {
                if conf.mode.is_some() || conf.custom_mode.is_some() {
                    return already(res);
                }
                if width <= 0 || height <= 0 || refresh < 0 {
                    return res.post_error(Error::InvalidCustomMode, "mode invalide");
                }
                conf.custom_mode = Some((width, height, refresh));
            }
            Request::SetPosition { x, y } => {
                if conf.position.is_some() {
                    return already(res);
                }
                conf.position = Some((x, y).into());
            }
            Request::SetTransform { transform } => {
                if conf.transform.is_some() {
                    return already(res);
                }
                // `WEnum`: enum value coming from the client, either known
                // (`Value`) or not (`Unknown`, newer or buggy client).
                match transform {
                    WEnum::Value(t) => conf.transform = Some(t.into()),
                    WEnum::Unknown(_) => {
                        res.post_error(Error::InvalidTransform, "rotation inconnue")
                    }
                }
            }
            Request::SetScale { scale } => {
                if conf.scale.is_some() {
                    return already(res);
                }
                if scale <= 0.0 {
                    return res.post_error(Error::InvalidScale, "échelle invalide");
                }
                conf.scale = Some(scale);
            }
            _ => {}
        }
    }
}
