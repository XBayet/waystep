// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend imbriqué : Waystep s'affiche dans une fenêtre d'une session existante.
//!
//! # Place dans l'ensemble
//!
//! C'est l'autre backend de Waystep, à côté de `udev.rs` (console TTY).
//! `main.rs` le choisit quand Waystep est lancé depuis une session graphique
//! déjà en cours (Wayland ou X11) : pratique pour développer et tester sans
//! quitter son bureau. La bibliothèque **winit** ouvre une fenêtre ordinaire
//! chez l'hôte ; Waystep la traite comme un unique écran nommé « winit » et
//! reçoit ses entrées clavier/souris par elle.
//!
//! Le reste du compositeur ne voit pas la différence : il fournit les mêmes
//! éléments de rendu (`render.rs`) et reçoit les mêmes événements d'entrée.
//!
//! # Notions rencontrées
//!
//! - **sortie (output)** : un écran au sens Wayland (taille, échelle,
//!   position) ; ici, la fenêtre hôte.
//! - **suivi des dégâts (damage tracking)** : on ne redessine que les
//!   zones qui ont changé depuis la dernière trame ; `OutputDamageTracker`
//!   de Smithay calcule ces zones.
//! - **âge du tampon (buffer age)** : la fenêtre hôte alterne entre
//!   plusieurs tampons ; l'âge dit combien de trames en arrière le tampon
//!   courant a été dessiné, donc quelles zones il faut rafraîchir. Âge 0 =
//!   inconnu, tout redessiner.
//! - **boucle calloop et minuterie** : le rendu n'est pas piloté par un
//!   vblank, comme sur TTY, mais par une minuterie qui se relance toutes
//!   les 16,7 ms.
//! - Rust : `Box<dyn std::error::Error>` (n'importe quel type d'erreur,
//!   rangé sur le tas), fermetures `move` capturant des valeurs, `impl`
//!   d'un type local.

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

/// Démarre le backend imbriqué : ouvre la fenêtre hôte, déclare la sortie
/// correspondante, puis inscrit dans la boucle deux sources, les
/// événements de la fenêtre et la minuterie de rendu.
///
/// Appelée une fois par `main.rs`. Le `?` après l'ouverture de la fenêtre
/// et l'inscription des sources remonte toute erreur à l'appelant.
pub fn init_winit(
    event_loop: &mut EventLoop<CalloopData>,
    data: &mut CalloopData,
) -> Result<(), Box<dyn std::error::Error>> {
    let display_handle = data.display_handle.clone();
    let state = &mut *data;

    // Étape 1 : fenêtre hôte de 1280×800 (unités logiques de l'hôte), avec
    // un moteur de rendu OpenGL ES attaché.
    let (backend, winit) = winit::init_from_attributes::<GlesRenderer>(
        WinitWindow::default_attributes()
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_title("Waystep")
            .with_visible(true),
    )?;

    // Étape 2 : la sortie « winit ». Le mode suit la taille réelle de la
    // fenêtre ; la fréquence (en mHz) est fixée à 60 Hz, cadence de la
    // minuterie de rendu.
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
    // Le global `wl_output` doit exister tant que la sortie existe ; son
    // identifiant n'est pas réutilisé, d'où le `_` en tête du nom (variable
    // volontairement inutilisée).
    let _global = output.create_global::<Waystep>(&display_handle);
    let scale = state.config.output_scale(OUTPUT_NAME).unwrap_or(1.0);
    // `Flipped180` compense le fait qu'OpenGL dessine la fenêtre hôte
    // la tête en bas par rapport à l'ordre des lignes attendu.
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(Scale::Fractional(scale)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    // Étape 3 : réglages utilisateur du bloc `output "winit"` : rotation et,
    // si un mode est donné, taille demandée à la fenêtre hôte (appliquée à
    // la première trame, voir `Frames::frame`).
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

    // Les programmes lancés depuis Waystep se connecteront à lui, pas à
    // la session hôte.
    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    // Événements de la fenêtre hôte : entrées, redimensionnement, fermeture.
    // La fermeture capture (`move`) son propre clone de la sortie, car elle
    // vit aussi longtemps que la boucle.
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
    // `TimeoutAction::ToDuration(FRAME)` relance la minuterie après chaque
    // trame ; `flush_clients` envoie aussitôt aux clients les messages
    // produits pendant le rendu (événements « frame », etc.).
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

/// État du rendu imbriqué, possédé par la fermeture de la minuterie.
struct Frames {
    /// Fenêtre hôte et son contexte OpenGL ES.
    backend: WinitGraphicsBackend<GlesRenderer>,
    /// Suivi des dégâts pour le rendu réel.
    tracker: OutputDamageTracker,
    /// Détecte « rien n'a changé » quand le pilote ne donne pas l'âge des tampons.
    probe: OutputDamageTracker,
}

impl Frames {
    /// Une trame : met à jour l'état, dessine si nécessaire, présente le
    /// résultat, puis traite captures d'écran et notifications aux clients.
    ///
    /// Appelée toutes les [`FRAME`] par la minuterie. Les erreurs de rendu
    /// sont journalisées sans interrompre le compositeur.
    fn frame(&mut self, state: &mut Waystep, output: &Output) {
        // Étape 1 : redimensionnement demandé (configuration ou IPC) de la
        // fenêtre hôte. L'hôte peut l'accepter tout de suite (`Some`) ou
        // plus tard, par un événement `Resized`.
        if let Some(size) = state.winit_resize.take() {
            let size =
                smithay::reexports::winit::dpi::PhysicalSize::new(size.w as u32, size.h as u32);
            if let Some(now) = self.backend.window().request_inner_size(size) {
                tracing::debug!(?now, "fenêtre hôte redimensionnée");
            }
        }
        // Étape 2 : mise à jour de l'état du compositeur avant de dessiner.
        state.prune_miniaturized();
        state.refit_windows();
        state.update_idle_inhibit();

        // Étape 3 : faut-il tout redessiner ? Le compteur `full_redraw`
        // décroît d'une unité par trame (`saturating_sub` s'arrête à 0 au
        // lieu de déborder).
        let full = state.full_redraw > 0;
        state.full_redraw = state.full_redraw.saturating_sub(1);
        // Âge 0 = contenu du tampon inconnu : il faut tout redessiner.
        let age = if full {
            0
        } else {
            self.backend.buffer_age().unwrap_or(0)
        };

        // Étape 4 : rendu. `bind()` rend le moteur et le tampon de la
        // fenêtre ; le résultat est la liste des zones modifiées (`Some`) à
        // présenter, ou `None` s'il n'y a rien à présenter.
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
        // Étape 5 : présentation à l'hôte, en lui indiquant les zones modifiées.
        if let Some(damage) = submitted {
            if let Err(err) = self.backend.submit(Some(&damage)) {
                tracing::warn!(?err, "présentation de la trame impossible");
            }
        }

        // Étape 6 : captures d'écran en attente, événements « frame » aux
        // clients, puis ménage dans l'espace et les menus contextuels fermés.
        crate::screencopy::process(state, self.backend.renderer(), output);
        render::post_render(state, output);
        state.space.refresh();
        state.popups.cleanup();
    }
}
