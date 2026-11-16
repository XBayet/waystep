// SPDX-License-Identifier: GPL-3.0-or-later
//! Output settings shared by the backends: rotation (landscape / portrait)
//! and per-screen resolution.
//!
//! In nested mode (winit), the OpenGL buffer is flipped vertically: the
//! output's actual transform composes that flip with the rotation the user
//! wants, which is the only one shown to configuration clients.
//!
//! # Place in the whole
//!
//! An *output* is a screen. Waystep has two *backends*: `udev.rs` drives
//! the screens directly from a console (TTY, through DRM, the Linux
//! kernel's access to graphics cards); `winit.rs` opens a window inside an
//! existing graphical session (nested mode, useful for development). This
//! file holds what does not depend on the backend; it is used by screen
//! configuration (`output_management.rs`, `ipc.rs`), by input (`input.rs`,
//! absolute pointers) and by the backends.
//!
//! A `Transform` describes the rotation (0, 90, 180, 270°) and the optional
//! flip of an image: 8 combinations in all.
//!
//! # Rust notions met here
//!
//! - `Cell<T>`: interior mutability for a simple copyable value; it can be
//!   changed (`set`) through a shared reference, which is required by the
//!   `Output`'s `user_data()` table, accessible only for reading.
//! - Tuple struct `struct UserTransform(Cell<Transform>)`: a type with a
//!   single field, accessed through `.0`. Here it serves as a unique key in
//!   the typed `user_data()` table (one entry per type).
//! - `const`: a value fixed at compile time.
//! - Unit tests (`#[cfg(test)]`, `#[test]`, `assert_eq!`).

use std::cell::Cell;

use smithay::{
    output::{Mode, Output},
    utils::{Logical, Physical, Point, Size, Transform},
};
use waystep_config::OutputTransform;

use crate::Waystep;

/// Rotation chosen by the user, stored in the output.
struct UserTransform(Cell<Transform>);

/// The eight possible transforms, for trial searches ([`compose`]) and
/// tests.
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

/// Translates the rotation read from the configuration (a type of the
/// `waystep-config` crate, independent of Smithay) into a Smithay
/// `Transform`.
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

/// Nested output (window of the winit backend)?
pub fn is_nested(output: &Output) -> bool {
    output.name() == "winit"
}

/// Transform that applies `first` then `then`.
///
/// Rather than writing out the composition table of the eight transforms,
/// we look for the one that sends three probe points to the same place as
/// applying `first` and then `then`. Three non-aligned points are enough to
/// tell the eight cases apart. If none fits (which should not happen),
/// `first` is returned.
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

/// Rotation as the user sees it.
///
/// Without a rotation recorded by [`set_user_transform`], it is the
/// output's current transform.
pub fn user_transform(output: &Output) -> Transform {
    output
        .user_data()
        .get::<UserTransform>()
        .map(|u| u.0.get())
        .unwrap_or_else(|| output.current_transform())
}

/// Actual transform to give the output for the rotation `user`.
pub fn backend_transform(output: &Output, user: Transform) -> Transform {
    if is_nested(output) {
        compose(user, Transform::Flipped180)
    } else {
        user
    }
}

/// Rotates an output.
///
/// The desired rotation is remembered in the output (created on the first
/// call, updated afterwards), then the actual transform is applied; Smithay
/// then informs the clients.
pub fn set_user_transform(output: &Output, user: Transform) {
    output
        .user_data()
        .insert_if_missing(|| UserTransform(Cell::new(user)));
    if let Some(u) = output.user_data().get::<UserTransform>() {
        u.0.set(user);
    }
    output.change_current_state(None, Some(backend_transform(output, user)), None, None);
}

/// Coordinate conversions and mode changes of outputs.
impl Waystep {
    /// A point from an absolute device (host window, tablet), in pixels of
    /// the unrotated output, converted to the global space.
    ///
    /// Three coordinate systems follow one another: pixels of the output's
    /// buffer (before rotation), pixels of the rotated image, then *logical*
    /// coordinates (pixels divided by the screen's scale) in the global
    /// space where all outputs are placed side by side.
    pub fn absolute_to_global(
        &self,
        output: &Output,
        pixel: Point<f64, Physical>,
    ) -> Option<Point<f64, Logical>> {
        let mode = output.current_mode()?;
        let geo = self.space.output_geometry(output)?;
        let user = user_transform(output);
        let mode_size = mode.size.to_f64();
        // Buffer pixel → pixel of the rotated image (what the user sees).
        let rotated = user
            .invert()
            .transform_point_in(Point::<f64, Physical>::from((pixel.x, pixel.y)), &mode_size);
        let rotated_size = user.transform_size(mode.size).to_f64();
        // Rotated image → logical space: rule of three on each axis, then
        // offset by the output's position.
        let x = rotated.x / rotated_size.w * geo.size.w as f64;
        let y = rotated.y / rotated_size.h * geo.size.h as f64;
        Some(Point::<f64, Logical>::from((x, y)) + geo.loc.to_f64())
    }

    /// Changes the resolution of an output. Returns false if the backend
    /// cannot (mode unknown to the screen…).
    ///
    /// `custom`: a mode requested outside the list advertised by the screen;
    /// only nested mode accepts it, since the host window can take any size.
    pub fn set_output_mode(&mut self, output: &Output, mode: Mode, custom: bool) -> bool {
        if output.current_mode() == Some(mode) {
            return true;
        }
        if is_nested(output) {
            // Nested mode: the host window takes the requested size.
            self.winit_resize = Some(mode.size);
            return true;
        }
        if custom {
            return false;
        }
        crate::udev::use_mode(self, output, mode)
    }
}

/// Tests of transform composition.
#[cfg(test)]
mod tests {
    use super::*;

    /// Known cases (rotations that add up) and a general property: applying
    /// the nested mode's flip twice brings back the starting transform,
    /// which guarantees that the rotation seen by the user can be recovered
    /// from the actual transform.
    #[test]
    fn composition() {
        assert_eq!(
            compose(Transform::Normal, Transform::Flipped180),
            Transform::Flipped180
        );
        assert_eq!(compose(Transform::_90, Transform::_90), Transform::_180);
        assert_eq!(compose(Transform::_180, Transform::_180), Transform::Normal);
        // Flipping twice returns to the starting point.
        for t in ALL {
            let flipped = compose(t, Transform::Flipped180);
            assert_eq!(compose(flipped, Transform::Flipped180), t);
        }
    }
}
