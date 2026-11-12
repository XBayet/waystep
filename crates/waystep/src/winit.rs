// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend imbriqué : Waystep s'affiche dans une fenêtre d'une session existante.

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

/// Nom de la sortie en mode imbriqué, utilisable dans `output "winit" { … }`.
pub const OUTPUT_NAME: &str = "winit";

/// Cadence de rendu : 60 images par seconde au plus.
const FRAME: Duration = Duration::from_micros(16_667);

/// Nombre de trames redessinées en entier après un redimensionnement ou une
/// exposition de la fenêtre (une par tampon de la chaîne d'échange, avec marge).
const FULL_REDRAWS: u8 = 4;

pub fn init_winit(
    event_loop: &mut EventLoop<CalloopData>,
    data: &mut CalloopData,
) -> Result<(), Box<dyn std::error::Error>> {
    let display_handle = data.display_handle.clone();
    let state = &mut *data;

    let (backend, winit) = winit::init_from_attributes::<GlesRenderer>(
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
    let _global = output.create_global::<Waystep>(&display_handle);
    let scale = state.config.output_scale(OUTPUT_NAME).unwrap_or(1.0);
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(Scale::Fractional(scale)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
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

    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    // Événements de la fenêtre hôte : entrées, redimensionnement, fermeture.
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
                // La fenêtre hôte demande à être repeinte (exposition).
                WinitEvent::Redraw => state.full_redraw = FULL_REDRAWS,
                WinitEvent::CloseRequested => state.loop_signal.stop(),
                _ => (),
            };
        })?;

    // Rendu cadencé par une minuterie : une trame n'est dessinée et présentée
    // que si quelque chose a changé, pour ne rien consommer au repos.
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

struct Frames {
    backend: WinitGraphicsBackend<GlesRenderer>,
    tracker: OutputDamageTracker,
    /// Détecte « rien n'a changé » quand le pilote ne donne pas l'âge des tampons.
    probe: OutputDamageTracker,
}

impl Frames {
    fn frame(&mut self, state: &mut Waystep, output: &Output) {
        if let Some(size) = state.winit_resize.take() {
            let size =
                smithay::reexports::winit::dpi::PhysicalSize::new(size.w as u32, size.h as u32);
            if let Some(now) = self.backend.window().request_inner_size(size) {
                tracing::debug!(?now, "fenêtre hôte redimensionnée");
            }
        }
        state.prune_miniaturized();
        state.refit_windows();
        state.update_idle_inhibit();

        let full = state.full_redraw > 0;
        state.full_redraw = state.full_redraw.saturating_sub(1);
        // Âge 0 = contenu du tampon inconnu : il faut tout redessiner.
        let age = if full {
            0
        } else {
            self.backend.buffer_age().unwrap_or(0)
        };

        // Une trame ratée (fenêtre hôte masquée, contexte perdu) ne doit pas
        // arrêter le compositeur : on réessaie à la suivante.
        let submitted = match self.backend.bind() {
            Ok((renderer, mut framebuffer)) => {
                let elements = render::output_elements(state, renderer, output);
                // Sans âge de tampon, un rendu serait toujours complet : on
                // vérifie d'abord, à part, que la scène a bien changé.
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
        if let Some(damage) = submitted {
            if let Err(err) = self.backend.submit(Some(&damage)) {
                tracing::warn!(?err, "présentation de la trame impossible");
            }
        }

        crate::screencopy::process(state, self.backend.renderer(), output);
        render::post_render(state, output);
        state.space.refresh();
        state.popups.cleanup();
    }
}
