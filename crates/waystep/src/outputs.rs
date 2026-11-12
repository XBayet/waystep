// SPDX-License-Identifier: GPL-3.0-or-later
//! Réglages des sorties communs aux backends : rotation (paysage / portrait)
//! et résolution propres à chaque écran.
//!
//! En mode imbriqué (winit), le tampon OpenGL est retourné verticalement :
//! la transformation réelle de la sortie compose ce retournement avec la
//! rotation voulue par l'utilisateur, seule montrée aux clients de réglage.

use std::cell::Cell;

use smithay::{
    output::{Mode, Output},
    utils::{Logical, Physical, Point, Size, Transform},
};
use waystep_config::OutputTransform;

use crate::Waystep;

/// Rotation choisie par l'utilisateur, rangée dans la sortie.
struct UserTransform(Cell<Transform>);

const ALL: [Transform; 8] = [
    Transform::Normal,
    Transform::_90,
    Transform::_180,
    Transform::_270,
    Transform::Flipped,
    Transform::Flipped90,
    Transform::Flipped180,
    Transform::Flipped270,
];

pub fn from_config(t: OutputTransform) -> Transform {
    match t {
        OutputTransform::Normal => Transform::Normal,
        OutputTransform::Rotate90 => Transform::_90,
        OutputTransform::Rotate180 => Transform::_180,
        OutputTransform::Rotate270 => Transform::_270,
        OutputTransform::Flipped => Transform::Flipped,
        OutputTransform::Flipped90 => Transform::Flipped90,
        OutputTransform::Flipped180 => Transform::Flipped180,
        OutputTransform::Flipped270 => Transform::Flipped270,
    }
}

/// Sortie imbriquée (fenêtre du backend winit) ?
pub fn is_nested(output: &Output) -> bool {
    output.name() == "winit"
}

/// Transformation qui applique `first` puis `then`.
fn compose(first: Transform, then: Transform) -> Transform {
    let size: Size<f64, Logical> = (10.0, 10.0).into();
    let probes = [(1.0, 2.0), (7.0, 3.0), (4.0, 9.0)];
    ALL.into_iter()
        .find(|c| {
            probes.iter().all(|&(x, y)| {
                let p: Point<f64, Logical> = (x, y).into();
                let direct = c.transform_point_in(p, &size);
                let chained = then.transform_point_in(first.transform_point_in(p, &size), &size);
                (direct.x - chained.x).abs() < 1e-6 && (direct.y - chained.y).abs() < 1e-6
            })
        })
        .unwrap_or(first)
}

/// Rotation telle que l'utilisateur la voit.
pub fn user_transform(output: &Output) -> Transform {
    output
        .user_data()
        .get::<UserTransform>()
        .map(|u| u.0.get())
        .unwrap_or_else(|| output.current_transform())
}

/// Transformation réelle à donner à la sortie pour la rotation `user`.
pub fn backend_transform(output: &Output, user: Transform) -> Transform {
    if is_nested(output) {
        compose(user, Transform::Flipped180)
    } else {
        user
    }
}

/// Tourne une sortie.
pub fn set_user_transform(output: &Output, user: Transform) {
    output
        .user_data()
        .insert_if_missing(|| UserTransform(Cell::new(user)));
    if let Some(u) = output.user_data().get::<UserTransform>() {
        u.0.set(user);
    }
    output.change_current_state(None, Some(backend_transform(output, user)), None, None);
}

impl Waystep {
    /// Point d'un périphérique absolu (fenêtre hôte, tablette), en pixels de
    /// la sortie non tournée, vers l'espace global.
    pub fn absolute_to_global(
        &self,
        output: &Output,
        pixel: Point<f64, Physical>,
    ) -> Option<Point<f64, Logical>> {
        let mode = output.current_mode()?;
        let geo = self.space.output_geometry(output)?;
        let user = user_transform(output);
        let mode_size = mode.size.to_f64();
        // Pixel du tampon → pixel de l'image tournée (ce que voit l'utilisateur).
        let rotated = user
            .invert()
            .transform_point_in(Point::<f64, Physical>::from((pixel.x, pixel.y)), &mode_size);
        let rotated_size = user.transform_size(mode.size).to_f64();
        let x = rotated.x / rotated_size.w * geo.size.w as f64;
        let y = rotated.y / rotated_size.h * geo.size.h as f64;
        Some(Point::<f64, Logical>::from((x, y)) + geo.loc.to_f64())
    }

    /// Change la résolution d'une sortie. Renvoie faux si le backend ne
    /// peut pas (mode inconnu de l'écran…).
    pub fn set_output_mode(&mut self, output: &Output, mode: Mode, custom: bool) -> bool {
        if output.current_mode() == Some(mode) {
            return true;
        }
        if is_nested(output) {
            // Mode imbriqué : la fenêtre hôte prend la taille demandée.
            self.winit_resize = Some(mode.size);
            return true;
        }
        if custom {
            return false;
        }
        crate::udev::use_mode(self, output, mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition() {
        assert_eq!(
            compose(Transform::Normal, Transform::Flipped180),
            Transform::Flipped180
        );
        assert_eq!(compose(Transform::_90, Transform::_90), Transform::_180);
        assert_eq!(compose(Transform::_180, Transform::_180), Transform::Normal);
        // Retourner deux fois revient au point de départ.
        for t in ALL {
            let flipped = compose(t, Transform::Flipped180);
            assert_eq!(compose(flipped, Transform::Flipped180), t);
        }
    }
}
