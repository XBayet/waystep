// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend imbriqué : Waystep s'affiche dans une fenêtre d'une session existante.

use std::time::Duration;

use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent},
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::EventLoop,
        winit::{dpi::LogicalSize, window::Window as WinitWindow},
    },
    utils::{Rectangle, Transform},
};

use crate::{render, CalloopData, Waystep};

/// Nom de la sortie en mode imbriqué, utilisable dans `output "winit" { … }`.
pub const OUTPUT_NAME: &str = "winit";

pub fn init_winit(
    event_loop: &mut EventLoop<CalloopData>,
    data: &mut CalloopData,
) -> Result<(), Box<dyn std::error::Error>> {
    let display_handle = &mut data.display_handle;
    let state = &mut data.state;

    let (mut backend, winit) = winit::init_from_attributes::<GlesRenderer>(
        WinitWindow::default_attributes()
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_title("Waystep")
            .with_visible(true),
    )?;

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
    let _global = output.create_global::<Waystep>(display_handle);
    let scale = state.config.output_scale(OUTPUT_NAME).unwrap_or(1.0);
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(Scale::Fractional(scale)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    tracing::info!(scale, "sortie imbriquée");

    state.space.map_output(&output, (0, 0));

    let mut damage_tracker = OutputDamageTracker::from_output(&output);

    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    event_loop
        .handle()
        .insert_source(winit, move |event, _, data| {
            let display = &mut data.display_handle;
            let state = &mut data.state;

            match event {
                WinitEvent::Resized { size, .. } => {
                    output.change_current_state(
                        Some(Mode {
                            size,
                            refresh: 60_000,
                        }),
                        None,
                        None,
                        None,
                    );
                }
                WinitEvent::Input(event) => state.process_input_event(event),
                WinitEvent::Redraw => {
                    let size = backend.window_size();
                    let damage = Rectangle::from_size(size);
                    state.prune_miniaturized();

                    {
                        let (renderer, mut framebuffer) = backend.bind().unwrap();
                        let elements = render::output_elements(state, renderer, &output);
                        if let Err(err) = damage_tracker.render_output(
                            renderer,
                            &mut framebuffer,
                            0,
                            &elements,
                            [0.33, 0.35, 0.43, 1.0],
                        ) {
                            tracing::warn!(?err, "rendu impossible");
                        }
                    }
                    backend.submit(Some(&[damage])).unwrap();

                    let scale = output.current_scale();
                    let transform = output.current_transform();
                    for dockapp in &state.dockapps {
                        crate::render::send_preferred_scale(&dockapp.surface, scale, transform);
                        smithay::desktop::utils::send_frames_surface_tree(
                            &dockapp.surface,
                            &output,
                            state.start_time.elapsed(),
                            Some(Duration::ZERO),
                            |_, _| Some(output.clone()),
                        );
                    }
                    state.space.elements().for_each(|window| {
                        crate::render::send_window_preferred_scale(window, scale, transform);
                        window.send_frame(
                            &output,
                            state.start_time.elapsed(),
                            Some(Duration::ZERO),
                            |_, _| Some(output.clone()),
                        )
                    });

                    state.space.refresh();
                    state.popups.cleanup();
                    let _ = display.flush_clients();

                    // Ask for redraw to schedule new frame.
                    backend.window().request_redraw();
                }
                WinitEvent::CloseRequested => {
                    state.loop_signal.stop();
                }
                _ => (),
            };
        })?;

    Ok(())
}
