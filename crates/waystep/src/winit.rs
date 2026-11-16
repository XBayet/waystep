// SPDX-License-Identifier: GPL-3.0-or-later
//! Nested backend: Waystep shows itself inside a window of an existing session.
//!
//! # Place in the whole
//!
//! This is Waystep's other backend, next to `udev.rs` (TTY console).
//! `main.rs` picks it when Waystep is started from a graphical session that
//! is already running (Wayland or X11): handy for developing and testing
//! without leaving one's desktop. The **winit** library opens an ordinary
//! window on the host; Waystep treats it as a single screen named "winit"
//! and receives its keyboard/mouse input through it.
//!
//! The rest of the compositor does not see the difference: it provides the
//! same render elements (`render.rs`) and receives the same input events.
//!
//! # Notions met here
//!
//! - **output**: a screen in the Wayland sense (size, scale, position);
//!   here, the host window.
//! - **damage tracking**: only the areas that changed since the last frame
//!   are redrawn; Smithay's `OutputDamageTracker` computes those areas.
//! - **buffer age**: the host window alternates between several buffers;
//!   the age says how many frames ago the current buffer was drawn, hence
//!   which areas must be refreshed. Age 0 = unknown, redraw everything.
//! - **calloop loop and timer**: rendering is not driven by a vblank, as on
//!   the TTY, but by a timer that restarts itself every 16.7 ms.
//! - Rust: `Box<dyn std::error::Error>` (any error type, stored on the
//!   heap), `move` closures capturing values, `impl` block of a local type.

use std::time::Duration;

use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        winit::{dpi::LogicalSize, window::Window as WinitWindow},
    },
    utils::Transform,
};

use crate::{render, CalloopData, Waystep};

/// Name of the output in nested mode, usable in `output "winit" { … }`.
pub const OUTPUT_NAME: &str = "winit";

/// Render rate: at most 60 frames per second.
const FRAME: Duration = Duration::from_micros(16_667);

/// Number of frames fully redrawn after the window is resized or exposed
/// (one per buffer of the swap chain, with some margin).
const FULL_REDRAWS: u8 = 4;

/// Starts the nested backend: opens the host window, declares the matching
/// output, then registers two sources in the loop, the window events and
/// the render timer.
///
/// Called once by `main.rs`. The `?` after opening the window and after
/// registering the sources propagates any error to the caller.
pub fn init_winit(
    event_loop: &mut EventLoop<CalloopData>,
    data: &mut CalloopData,
) -> Result<(), Box<dyn std::error::Error>> {
    let display_handle = data.display_handle.clone();
    let state = &mut *data;

    // Step 1: 1280×800 host window (host logical units), with an OpenGL ES
    // renderer attached.
    let (backend, winit) = winit::init_from_attributes::<GlesRenderer>(
        WinitWindow::default_attributes()
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_title("Waystep")
            .with_visible(true),
    )?;

    // Step 2: the "winit" output. The mode follows the actual window size;
    // the refresh rate (in mHz) is fixed at 60 Hz, the render timer's rate.
    let mode = Mode {
        size: backend.window_size(),
        refresh: 60_000,
    };

    let output = Output::new(
        OUTPUT_NAME.to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Waystep".into(),
            model: "Imbriqué".into(),
        },
    );
    // The `wl_output` global must exist as long as the output exists; its
    // identifier is not used again, hence the leading `_` in the name
    // (variable deliberately unused).
    let _global = output.create_global::<Waystep>(&display_handle);
    let scale = state.config.output_scale(OUTPUT_NAME).unwrap_or(1.0);
    // `Flipped180` compensates for OpenGL drawing the host window upside
    // down relative to the expected row order.
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(Scale::Fractional(scale)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    // Step 3: user settings from the `output "winit"` block: rotation and,
    // if a mode is given, the size requested from the host window (applied
    // at the first frame, see `Frames::frame`).
    let conf = state.config.output(OUTPUT_NAME).cloned();
    crate::outputs::set_user_transform(
        &output,
        conf.as_ref()
            .and_then(|c| c.transform)
            .map(crate::outputs::from_config)
            .unwrap_or(Transform::Normal),
    );
    if let Some(m) = conf.as_ref().and_then(|c| c.mode) {
        state.winit_resize = Some((m.width, m.height).into());
    }
    tracing::info!(scale, "sortie imbriquée");

    state.space.map_output(&output, (0, 0));
    state.full_redraw = FULL_REDRAWS;

    // Programs launched from Waystep will connect to it, not to the host
    // session.
    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    // Host window events: input, resizing, closing.
    // The closure captures (`move`) its own clone of the output, because it
    // lives as long as the loop.
    let events_output = output.clone();
    event_loop
        .handle()
        .insert_source(winit, move |event, _, data| {
            let state = &mut *data;
            match event {
                WinitEvent::Resized { size, .. } => {
                    events_output.change_current_state(
                        Some(Mode {
                            size,
                            refresh: 60_000,
                        }),
                        None,
                        None,
                        None,
                    );
                    state.full_redraw = FULL_REDRAWS;
                }
                WinitEvent::Input(event) => state.process_input_event(event),
                // The host window asks to be repainted (expose).
                WinitEvent::Redraw => state.full_redraw = FULL_REDRAWS,
                WinitEvent::CloseRequested => state.loop_signal.stop(),
                _ => (),
            };
        })?;

    // Timer-driven rendering: a frame is only drawn and presented if
    // something changed, so that nothing is spent while idle.
    // `TimeoutAction::ToDuration(FRAME)` restarts the timer after each frame;
    // `flush_clients` immediately sends clients the messages produced during
    // rendering ("frame" events, etc.).
    let mut renderer = Frames {
        backend,
        tracker: OutputDamageTracker::from_output(&output),
        probe: OutputDamageTracker::from_output(&output),
    };
    event_loop
        .handle()
        .insert_source(Timer::immediate(), move |_, _, data| {
            renderer.frame(&mut *data, &output);
            let _ = data.display_handle.flush_clients();
            TimeoutAction::ToDuration(FRAME)
        })?;

    Ok(())
}

/// Nested render state, owned by the timer closure.
struct Frames {
    /// Host window and its OpenGL ES context.
    backend: WinitGraphicsBackend<GlesRenderer>,
    /// Damage tracking for the actual rendering.
    tracker: OutputDamageTracker,
    /// Detects "nothing changed" when the driver does not report buffer age.
    probe: OutputDamageTracker,
}

impl Frames {
    /// One frame: updates the state, draws if needed, presents the result,
    /// then handles screen captures and client notifications.
    ///
    /// Called every [`FRAME`] by the timer. Render errors are logged without
    /// stopping the compositor.
    fn frame(&mut self, state: &mut Waystep, output: &Output) {
        // Step 1: resize of the host window requested (configuration or
        // IPC). The host may accept it right away (`Some`) or later, through
        // a `Resized` event.
        if let Some(size) = state.winit_resize.take() {
            let size =
                smithay::reexports::winit::dpi::PhysicalSize::new(size.w as u32, size.h as u32);
            if let Some(now) = self.backend.window().request_inner_size(size) {
                tracing::debug!(?now, "fenêtre hôte redimensionnée");
            }
        }
        // Step 2: update the compositor state before drawing.
        state.prune_miniaturized();
        state.refit_windows();
        state.update_idle_inhibit();

        // Step 3: must everything be redrawn? The `full_redraw` counter
        // decreases by one per frame (`saturating_sub` stops at 0 instead of
        // underflowing).
        let full = state.full_redraw > 0;
        state.full_redraw = state.full_redraw.saturating_sub(1);
        // Age 0 = buffer content unknown: everything must be redrawn.
        let age = if full {
            0
        } else {
            self.backend.buffer_age().unwrap_or(0)
        };

        // Step 4: rendering. `bind()` returns the renderer and the window's
        // buffer; the result is the list of damaged areas (`Some`) to
        // present, or `None` if there is nothing to present.
        // A failed frame (host window hidden, context lost) must not stop
        // the compositor: we retry at the next one.
        let submitted = match self.backend.bind() {
            Ok((renderer, mut framebuffer)) => {
                let elements = render::output_elements(state, renderer, output);
                // Without buffer age, rendering would always be full: first
                // check separately that the scene actually changed.
                let unchanged = !full
                    && age == 0
                    && matches!(self.probe.damage_output(1, &elements), Ok((None, _)));
                if unchanged {
                    None
                } else {
                    match self.tracker.render_output(
                        renderer,
                        &mut framebuffer,
                        age,
                        &elements,
                        render::CLEAR_COLOR,
                    ) {
                        Ok(result) => result.damage.cloned(),
                        Err(err) => {
                            tracing::warn!(?err, "rendu impossible");
                            None
                        }
                    }
                }
            }
            Err(err) => {
                tracing::warn!(?err, "surface de rendu indisponible");
                None
            }
        };
        // Step 5: present to the host, telling it which areas changed.
        if let Some(damage) = submitted {
            if let Err(err) = self.backend.submit(Some(&damage)) {
                tracing::warn!(?err, "présentation de la trame impossible");
            }
        }

        // Step 6: pending screen captures, "frame" events to clients, then
        // cleanup of the space and of closed popup menus.
        crate::screencopy::process(state, self.backend.renderer(), output);
        render::post_render(state, output);
        state.space.refresh();
        state.popups.cleanup();
    }
}
