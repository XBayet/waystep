// SPDX-License-Identifier: GPL-3.0-or-later
//! Captures d'écran : `wlr-screencopy-unstable-v1` (grim, wf-recorder…),
//! tampons en mémoire partagée (XRGB8888).
//!
//! Une copie demandée est faite à la trame suivante de la sortie : la scène
//! est rendue à part dans une texture, puis relue dans le tampon du client.
//!
//! # Déroulé du protocole
//!
//! 1. Le client demande la capture d'une sortie entière ou d'une région
//!    (`capture_output`, `capture_output_region`) ; on lui répond par un
//!    objet « frame » et le format de tampon attendu (`buffer`, puis
//!    `buffer_done` en version 3).
//! 2. Il alloue un tampon **wl_shm** (mémoire partagée entre le client et
//!    le compositeur) au bon format et demande `copy` ; la copie est mise
//!    en attente dans `Waystep::screencopies`.
//! 3. Après le rendu suivant de la sortie, le backend (`udev.rs` ou
//!    `winit.rs`) appelle [`process`] : la scène est redessinée hors écran,
//!    relue, convertie et écrite dans le tampon, puis le client reçoit
//!    `ready` (ou `failed`).
//!
//! # Garde-fous
//!
//! Le global n'est visible que des clients de confiance (non isolés), et
//! rien n'est capturé tant que la session est verrouillée. Le tampon fourni
//! par le client est vérifié (format, taille, débordement) avant toute
//! écriture.
//!
//! # Notions rencontrées
//!
//! - **`AtomicBool`** : booléen modifiable à travers une référence partagée,
//!   sans verrou. Les données d'un objet Wayland ne sont accessibles qu'en
//!   lecture (`&FrameData`) ; l'atomique permet d'y noter « déjà utilisé ».
//! - **rendu hors écran (offscreen)** : on dessine dans une texture GPU au
//!   lieu de l'écran, puis on relit ses pixels en mémoire.
//! - **pointeur brut et `unsafe`** : la mémoire partagée du client arrive
//!   sous forme de pointeur (`*mut u8`) ; en faire une tranche Rust
//!   (`&mut [u8]`) suppose de garantir soi-même sa taille, d'où le bloc
//!   `unsafe` justifié par un commentaire `SAFETY`.
//! - **coordonnées** : `Logical` (indépendantes de l'échelle) et `Physical`
//!   (pixels réels) sont des types distincts dans Smithay, pour ne pas les
//!   confondre ; `to_physical(scale)` convertit.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
            Bind, ExportMem, Offscreen, TextureMapping,
        },
    },
    output::Output,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Buffer as BufferCoord, Physical, Rectangle, Size, Transform},
    wayland::shm::with_buffer_contents_mut,
};

use crate::{render, Waystep};

/// Version du protocole annoncée (la 3 ajoute `buffer_done`).
const VERSION: u32 = 3;

/// Crée le global du protocole ; appelée une fois au démarrage.
pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Waystep, ZwlrScreencopyManagerV1, _>(VERSION, ());
}

/// Ce que vise une capture.
///
/// Données attachées à chaque objet « frame » ; fixées à sa création.
pub struct FrameData {
    output: Output,
    /// Zone de la sortie, en pixels physiques (relatifs à la sortie).
    region: Rectangle<i32, Physical>,
    /// Le client veut le curseur dans l'image.
    overlay_cursor: bool,
    /// `copy` déjà reçu (une seule copie par objet).
    used: AtomicBool,
}

/// Copie en attente de la prochaine trame.
///
/// Rangée dans `Waystep::screencopies` par la requête `copy`, consommée par
/// [`process`].
pub struct PendingCopy {
    frame: ZwlrScreencopyFrameV1,
    /// Tampon wl_shm du client, à remplir.
    buffer: WlBuffer,
    output: Output,
    region: Rectangle<i32, Physical>,
    overlay_cursor: bool,
    /// Requête `copy_with_damage` : le client attend aussi les zones modifiées.
    with_damage: bool,
}

/// Taille physique d'une sortie (mode courant, transformation appliquée).
///
/// Un écran tourné de 90° échange largeur et hauteur. `None` si la sortie
/// n'a pas de mode (cas d'une sortie en cours de retrait).
fn output_size(output: &Output) -> Option<Size<i32, Physical>> {
    let mode = output.current_mode()?;
    Some(output.current_transform().transform_size(mode.size))
}

/// Attachement au global, réservé aux clients de confiance.
impl GlobalDispatch<ZwlrScreencopyManagerV1, (), Waystep> for Waystep {
    /// Invisible aux applications isolées (voir [`crate::state::trusted`]).
    fn can_view(client: smithay::reexports::wayland_server::Client, _: &()) -> bool {
        crate::state::trusted(&client)
    }

    fn bind(
        _: &mut Waystep,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        data_init.init(resource, ());
    }
}

/// Demandes de capture : création de l'objet « frame » et annonce du
/// tampon attendu.
impl Dispatch<ZwlrScreencopyManagerV1, (), Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        _: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        // Étape 1 : les deux formes de demande sont ramenées à un même
        // quadruplet ; la région (en coordonnées logiques) est `None` pour
        // une sortie entière.
        let (frame, overlay_cursor, output, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, overlay_cursor, output, None),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => (
                frame,
                overlay_cursor,
                output,
                Some(Rectangle::<i32, smithay::utils::Logical>::new(
                    (x, y).into(),
                    (width, height).into(),
                )),
            ),
            zwlr_screencopy_manager_v1::Request::Destroy => return,
            _ => return,
        };
        // Étape 2 : sortie visée. Le protocole impose de créer l'objet
        // frame même en cas d'échec ; il reçoit alors des données factices
        // (`FrameData::failed`) et l'événement `failed`.
        let output = Output::from_resource(&output);
        let size = output.as_ref().and_then(output_size);
        let (Some(output), Some(size)) = (output, size) else {
            // Sortie inconnue (débranchée) : la capture échoue.
            let frame = data_init.init(frame, FrameData::failed());
            frame.failed();
            return;
        };
        // Étape 3 : région en pixels physiques, rognée à la sortie. Une
        // région vide après rognage fait échouer la capture.
        let full = Rectangle::from_size(size);
        let region = match region {
            None => Some(full),
            Some(r) => {
                let scale = output.current_scale().fractional_scale();
                r.to_f64()
                    .to_physical(scale)
                    .to_i32_round()
                    .intersection(full)
                    .filter(|r| r.size.w > 0 && r.size.h > 0)
            }
        };
        let Some(region) = region else {
            let frame = data_init.init(frame, FrameData::failed());
            frame.failed();
            return;
        };
        // Étape 4 : création de l'objet frame. Pendant le verrouillage, il
        // naît « déjà utilisé » et échoue aussitôt.
        // Pendant le verrouillage, rien ne doit pouvoir être capturé.
        let locked = state.is_locked();
        let frame = data_init.init(
            frame,
            FrameData {
                output,
                region,
                overlay_cursor: overlay_cursor != 0,
                used: AtomicBool::new(locked),
            },
        );
        if locked {
            frame.failed();
            return;
        }
        // Étape 5 : format attendu, 4 octets par pixel, lignes jointives.
        let (w, h) = (region.size.w as u32, region.size.h as u32);
        frame.buffer(wl_shm::Format::Xrgb8888, w, h, w * 4);
        if frame.version() >= 3 {
            frame.buffer_done();
        }
    }
}

impl FrameData {
    /// Données factices d'une capture vouée à l'échec : sortie fictive,
    /// région vide, et déjà « utilisée » pour qu'un `copy` ultérieur soit
    /// refusé.
    fn failed() -> Self {
        FrameData {
            output: Output::new(
                "invalide".into(),
                smithay::output::PhysicalProperties {
                    size: (0, 0).into(),
                    subpixel: smithay::output::Subpixel::Unknown,
                    make: String::new(),
                    model: String::new(),
                },
            ),
            region: Rectangle::default(),
            overlay_cursor: false,
            used: AtomicBool::new(true),
        }
    }
}

/// Requête `copy` du client : vérification du tampon, puis mise en attente.
impl Dispatch<ZwlrScreencopyFrameV1, FrameData, Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
        let (buffer, with_damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        // `swap(true)` écrit `true` et rend l'ancienne valeur, en une seule
        // opération : vrai = une copie a déjà été demandée (ou la capture
        // est vouée à l'échec).
        if data.used.swap(true, Ordering::SeqCst) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::AlreadyUsed,
                "copie déjà demandée pour cette capture",
            );
            return;
        }
        // Le tampon doit correspondre à ce qui a été annoncé.
        // `with_buffer_contents_mut` échoue si ce n'est pas un tampon wl_shm.
        let (w, h) = (data.region.size.w, data.region.size.h);
        let valid = with_buffer_contents_mut(&buffer, |_, len, b| {
            b.format == wl_shm::Format::Xrgb8888
                && b.width == w
                && b.height == h
                && b.stride >= w * 4
                && (b.offset as usize + (b.stride * h) as usize) <= len
        })
        .unwrap_or(false);
        if !valid {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::InvalidBuffer,
                "tampon attendu : wl_shm XRGB8888 à la taille annoncée",
            );
            return;
        }
        state.screencopies.push(PendingCopy {
            frame: frame.clone(),
            buffer,
            output: data.output.clone(),
            region: data.region,
            overlay_cursor: data.overlay_cursor,
            with_damage,
        });
        // Le rendu à la demande doit produire une trame.
        // `full_redraw` sert au backend imbriqué ; sur TTY, la boucle
        // réveille les écrans au repos après chaque lot de requêtes clients.
        state.full_redraw = state.full_redraw.max(1);
    }
}

/// Fait les copies en attente pour `output` (appelé après le rendu d'une trame).
///
/// Une seule capture de la sortie sert à toutes les copies en attente
/// (curseur inclus si au moins une le demande). Chaque copie reçoit
/// ensuite `ready` avec l'horodatage, ou `failed` si son tampon ne peut pas
/// être rempli. Session verrouillée : toutes échouent.
pub fn process(state: &mut Waystep, renderer: &mut GlesRenderer, output: &Output) {
    if !state.screencopies.iter().any(|c| c.output == *output) {
        return;
    }
    // Étape 1 : séparer les copies de cette sortie (`partition` répartit
    // les éléments en deux listes selon la condition) des autres, qui
    // restent en attente.
    let (copies, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut state.screencopies)
        .into_iter()
        .partition(|c| c.output == *output);
    state.screencopies = rest;
    if state.is_locked() {
        for copy in copies {
            copy.frame.failed();
        }
        return;
    }
    // Étape 2 : capture de la sortie entière.
    let cursor = copies.iter().any(|c| c.overlay_cursor);
    let pixels = match capture(state, renderer, output, cursor) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(%err, "capture d'écran impossible");
            for copy in copies {
                copy.frame.failed();
            }
            return;
        }
    };
    // Étape 3 : écriture de la région de chaque copie dans son tampon.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    for copy in copies {
        let written = with_buffer_contents_mut(&copy.buffer, |ptr, len, b| {
            write_region(&pixels, copy.region, ptr, len, b)
        });
        if !matches!(written, Ok(true)) {
            copy.frame.failed();
            continue;
        }
        copy.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
        // Pas de suivi des dégâts entre captures : toute la région est
        // déclarée modifiée.
        if copy.with_damage {
            copy.frame
                .damage(0, 0, copy.region.size.w as u32, copy.region.size.h as u32);
        }
        // Le protocole découpe les secondes (64 bits) en deux mots de 32 bits.
        let secs = now.as_secs();
        copy.frame
            .ready((secs >> 32) as u32, secs as u32, now.subsec_nanos());
    }
}

/// Image d'une sortie entière : largeur, hauteur, pixels RGBA (haut en premier).
struct Pixels {
    width: i32,
    height: i32,
    rgba: Vec<u8>,
}

/// Rend la sortie dans une texture hors écran et en relit les pixels.
///
/// Mêmes éléments que pour l'écran (`render.rs`), curseur en option. Le
/// rendu est complet (âge 0) et sans transformation : l'image est dans le
/// sens où l'utilisateur voit l'écran. Toute erreur est convertie en texte
/// (`map_err`) et remontée par `?`.
fn capture(
    state: &mut Waystep,
    renderer: &mut GlesRenderer,
    output: &Output,
    cursor: bool,
) -> Result<Pixels, String> {
    // Étape 1 : texture de la taille de la sortie.
    let size = output_size(output).ok_or("sortie sans mode")?;
    let scale = output.current_scale().fractional_scale();
    let buffer_size: Size<i32, BufferCoord> = (size.w, size.h).into();
    let mut texture: GlesTexture =
        Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, buffer_size)
            .map_err(|e| e.to_string())?;
    // Étape 2 : éléments de la scène, puis rendu dans la texture.
    let mut elements = if cursor {
        render::cursor_elements(state, renderer, output)
    } else {
        Vec::new()
    };
    elements.extend(render::output_elements(state, renderer, output));
    let mut framebuffer = renderer.bind(&mut texture).map_err(|e| e.to_string())?;
    let mut tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
    tracker
        .render_output(
            renderer,
            &mut framebuffer,
            0,
            &elements,
            render::CLEAR_COLOR,
        )
        .map_err(|e| format!("{e:?}"))?;
    // Étape 3 : relecture en mémoire. OpenGL peut rendre les lignes de bas
    // en haut (`flipped`) : on les remet alors dans l'ordre.
    let mapping = renderer
        .copy_framebuffer(
            &framebuffer,
            Rectangle::from_size(buffer_size),
            Fourcc::Abgr8888,
        )
        .map_err(|e| e.to_string())?;
    let flipped = mapping.flipped();
    let data = renderer.map_texture(&mapping).map_err(|e| e.to_string())?;
    let row = size.w as usize * 4;
    let mut rgba = data.to_vec();
    if flipped {
        rgba = rgba
            .chunks_exact(row)
            .rev()
            .flat_map(|r| r.iter().copied())
            .collect();
    }
    Ok(Pixels {
        width: size.w,
        height: size.h,
        rgba,
    })
}

/// Copie `region` de l'image (RGBA) dans un tampon XRGB8888 (BGRX en mémoire).
///
/// Renvoie `false`, sans rien écrire, si la région sort de l'image ou si le
/// tampon n'a pas la taille attendue. Séparée de `process` pour être
/// testable sans GPU ni client.
fn write_region(
    pixels: &Pixels,
    region: Rectangle<i32, Physical>,
    ptr: *mut u8,
    len: usize,
    b: smithay::wayland::shm::BufferData,
) -> bool {
    // Contrôles de bornes, côté image puis côté tampon.
    if region.loc.x < 0
        || region.loc.y < 0
        || region.loc.x + region.size.w > pixels.width
        || region.loc.y + region.size.h > pixels.height
    {
        return false;
    }
    let needed = b.offset as usize + (b.stride * region.size.h) as usize;
    if needed > len || b.width != region.size.w || b.height != region.size.h {
        return false;
    }
    // SAFETY : la zone [offset, offset + stride × hauteur) est dans le pool
    // (vérifié ci-dessus) ; smithay protège l'accès contre un SIGBUS.
    let dst = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
    // Copie ligne par ligne : la ligne `y` de la région commence à
    // `offset + y × stride` dans le tampon (le stride peut dépasser la
    // largeur utile), et chaque pixel change d'ordre de composantes.
    let src_row = pixels.width as usize * 4;
    for y in 0..region.size.h as usize {
        let src = (region.loc.y as usize + y) * src_row + region.loc.x as usize * 4;
        let out = b.offset as usize + y * b.stride as usize;
        for x in 0..region.size.w as usize {
            let s = &pixels.rgba[src + x * 4..src + x * 4 + 4];
            let d = &mut dst[out + x * 4..out + x * 4 + 4];
            // XRGB8888 petit-boutiste : B, G, R, X.
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 0xff;
        }
    }
    true
}

/// Tests de la conversion de pixels, sans GPU : un tampon ordinaire tient
/// lieu de mémoire partagée.
#[cfg(test)]
mod tests {
    use super::*;

    /// Garantit que la bonne région est copiée (décalage, stride), que
    /// l'ordre RGBA → BGRX est respecté, et qu'une région qui déborde de
    /// l'image est refusée.
    #[test]
    fn region_is_copied_as_bgrx() {
        // Image 3×2 : pixel (x, y) = (R=x, G=y, B=9).
        let mut rgba = Vec::new();
        for y in 0..2u8 {
            for x in 0..3u8 {
                rgba.extend([x, y, 9, 255]);
            }
        }
        let pixels = Pixels {
            width: 3,
            height: 2,
            rgba,
        };
        let region = Rectangle::new((1, 1).into(), (2, 1).into());
        let mut buf = vec![0u8; 4 + 8];
        let b = smithay::wayland::shm::BufferData {
            offset: 4,
            width: 2,
            height: 1,
            stride: 8,
            format: wl_shm::Format::Xrgb8888,
        };
        let len = buf.len();
        assert!(write_region(&pixels, region, buf.as_mut_ptr(), len, b));
        assert_eq!(&buf[4..], &[9, 1, 1, 255, 9, 1, 2, 255]);
        // Zone hors de l'image : refusée.
        let outside = Rectangle::new((2, 1).into(), (2, 1).into());
        assert!(!write_region(&pixels, outside, buf.as_mut_ptr(), len, b));
    }
}
