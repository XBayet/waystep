// SPDX-License-Identifier: GPL-3.0-or-later
//! Bords pendant un déplacement de fenêtre, comme dans Window Maker :
//! attraction (la fenêtre se colle aux bords de la zone utile et des autres
//! fenêtres, et y résiste tant qu'on ne pousse pas plus loin que
//! `edge-resistance`) ; changement de bureau en poussant contre le bord
//! gauche ou droit de l'écran (`edge-workspace-delay`).

use std::time::Duration;

use smithay::{
    desktop::Window,
    reexports::calloop::timer::{TimeoutAction, Timer},
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER},
};

use crate::{shell::window_data, Waystep};

/// Bords (début, fin) d'un axe d'un rectangle.
fn span(r: Rectangle<i32, Logical>, horizontal: bool) -> (i32, i32) {
    if horizontal {
        (r.loc.x, r.loc.x + r.size.w)
    } else {
        (r.loc.y, r.loc.y + r.size.h)
    }
}

/// Décalage qui colle `frame` (sur un axe) au bord le plus proche parmi
/// `edges`, s'il est à moins de `dist`.
fn attract(frame: (i32, i32), edges: &[i32], dist: i32) -> i32 {
    let mut best: Option<i32> = None;
    for &e in edges {
        for side in [frame.0, frame.1] {
            let d = e - side;
            if d.abs() < dist && best.is_none_or(|b| d.abs() < b.abs()) {
                best = Some(d);
            }
        }
    }
    best.unwrap_or(0)
}

/// Les deux rectangles se recouvrent-ils sur l'autre axe (bords voisins) ?
fn facing(a: Rectangle<i32, Logical>, b: Rectangle<i32, Logical>, horizontal: bool) -> bool {
    let (a0, a1) = span(a, !horizontal);
    let (b0, b1) = span(b, !horizontal);
    a0 < b1 && b0 < a1
}

impl Waystep {
    /// Cadre complet (décorations comprises) d'une fenêtre placée en `loc`.
    fn frame_at(&self, window: &Window, loc: Point<i32, Logical>) -> Rectangle<i32, Logical> {
        let (title, bottom) = self.decoration_heights(window);
        let size = window.geometry().size;
        Rectangle::new(
            (loc.x, loc.y - title).into(),
            (size.w, size.h + title + bottom).into(),
        )
    }

    /// Position d'une fenêtre déplacée vers `loc`, collée aux bords proches.
    pub fn attract_edges(
        &self,
        window: &Window,
        loc: Point<i32, Logical>,
        pointer: Point<f64, Logical>,
    ) -> Point<i32, Logical> {
        let dist = self.config.edge_resistance as i32;
        if dist == 0 {
            return loc;
        }
        let frame = self.frame_at(window, loc);
        let area = self
            .space
            .output_under(pointer)
            .next()
            .cloned()
            .and_then(|o| self.usable_area(&o));
        let others: Vec<Rectangle<i32, Logical>> = self
            .space
            .elements()
            .filter(|w| *w != window && !window_data(w).borrow().unmanaged)
            .filter_map(|w| Some(self.frame_at(w, self.space.element_location(w)?)))
            .collect();
        let mut out = loc;
        for horizontal in [true, false] {
            let mut edges = Vec::new();
            if let Some(a) = area {
                let (a0, a1) = span(a, horizontal);
                edges.extend([a0, a1]);
            }
            for o in others.iter().filter(|o| facing(frame, **o, horizontal)) {
                let (o0, o1) = span(*o, horizontal);
                // Bord à bord, et alignés.
                edges.extend([o0, o1]);
            }
            let d = attract(span(frame, horizontal), &edges, dist);
            if horizontal {
                out.x += d;
            } else {
                out.y += d;
            }
        }
        out
    }

    /// Le pointeur d'un déplacement est en `pos` : poussé contre le bord
    /// gauche ou droit de l'écran, la fenêtre change de bureau après le délai.
    pub fn edge_push(&mut self, window: &Window, pos: Point<f64, Logical>) {
        let delay = self.config.edge_workspace_delay as u64;
        let dir = if delay == 0 {
            0
        } else {
            let (x0, x1) = self
                .space
                .outputs()
                .filter_map(|o| self.space.output_geometry(o))
                .fold((i32::MAX, i32::MIN), |(a, b), g| {
                    (a.min(g.loc.x), b.max(g.loc.x + g.size.w))
                });
            if pos.x < x0 as f64 + 1.0 {
                -1
            } else if pos.x >= x1 as f64 - 1.0 {
                1
            } else {
                0
            }
        };
        if self.edge_switch.as_ref().map_or(0, |(d, _)| *d) == dir {
            return;
        }
        self.stop_edge_push();
        if dir == 0 {
            return;
        }
        let w = window.clone();
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(delay)),
            move |_, _, state| {
                if !w.alive() || state.space.element_location(&w).is_none() {
                    state.edge_switch = None;
                    return TimeoutAction::Drop;
                }
                let next = state.current_workspace as isize + dir;
                if next < 0 || next as usize >= state.workspaces.len() {
                    state.edge_switch = None;
                    return TimeoutAction::Drop;
                }
                // La fenêtre saisie suit : présente partout le temps du changement.
                let was = std::mem::replace(&mut window_data(&w).borrow_mut().omnipresent, true);
                state.switch_workspace(next as usize);
                window_data(&w).borrow_mut().omnipresent = was;
                state.focus_window(Some(&w), SERIAL_COUNTER.next_serial());
                crate::udev::wake(state);
                // Toujours contre le bord : on continue.
                TimeoutAction::ToDuration(Duration::from_millis(delay))
            },
        );
        if let Ok(token) = inserted {
            self.edge_switch = Some((dir, token));
        }
    }

    pub fn stop_edge_push(&mut self) {
        if let Some((_, token)) = self.edge_switch.take() {
            self.loop_handle.remove(token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attraction() {
        // Bord gauche à 3 du bord 0 : collé ; à 12 : libre.
        assert_eq!(attract((3, 103), &[0, 1000], 10), -3);
        assert_eq!(attract((12, 112), &[0, 1000], 10), 0);
        // Bord droit près de 1000.
        assert_eq!(attract((895, 995), &[0, 1000], 10), 5);
        // Le plus proche l'emporte.
        assert_eq!(attract((498, 600), &[500, 605], 10), 2);
        assert_eq!(attract((0, 10), &[], 10), 0);
    }

    #[test]
    fn facing_edges() {
        let r = |x, y, w, h| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        assert!(facing(r(0, 0, 100, 100), r(100, 50, 100, 100), true));
        assert!(!facing(r(0, 0, 100, 100), r(100, 200, 100, 100), true));
    }
}
