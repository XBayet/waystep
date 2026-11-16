// SPDX-License-Identifier: GPL-3.0-or-later
//! Edges during a window move, as in Window Maker: attraction (the window
//! sticks to the edges of the usable area and of other windows, and resists
//! there as long as one does not push further than `edge-resistance`);
//! workspace switching by pushing against the left or right edge of the
//! screen (`edge-workspace-delay`).
//!
//! # Place in the whole
//!
//! The two public functions are called on every motion by the move grab
//! (`grabs/move_grab.rs`). The pure geometric computations (`span`,
//! `attract`, `facing`) are free functions, testable without a compositor;
//! the `Waystep` methods add the state (windows, outputs, configuration).
//!
//! Workspace switching relies on a timer of the *calloop* event loop: the
//! compositor's central loop, which waits on clients, devices and timers at
//! the same time, and calls the closure associated with each ready source.
//!
//! # Rust notions met here
//!
//! - Tuples `(i32, i32)`: pairs of values without a named type.
//! - Closures `move |_, _, state| { … }`: the timer keeps its own copy of
//!   the window (`w`) and of the direction (`dir`), because it is called
//!   long after `edge_push` has returned.
//! - `std::mem::replace`: replace a value while getting the old one back,
//!   in a single operation.
//! - Iterators: `fold` accumulates a value (here the outermost edges) while
//!   walking all the elements.

use std::time::Duration;

use smithay::{
    desktop::Window,
    reexports::calloop::timer::{TimeoutAction, Timer},
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER},
};

use crate::{shell::window_data, Waystep};

/// Edges (start, end) of a rectangle along one axis.
///
/// `horizontal` true: left and right edges; false: top and bottom.
fn span(r: Rectangle<i32, Logical>, horizontal: bool) -> (i32, i32) {
    if horizontal {
        (r.loc.x, r.loc.x + r.size.w)
    } else {
        (r.loc.y, r.loc.y + r.size.h)
    }
}

/// Offset that sticks `frame` (along one axis) to the closest edge among
/// `edges`, if it is closer than `dist`.
///
/// Both sides of the frame are tried against each edge; the smallest gap
/// wins. Returns 0 if no edge is close enough.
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

/// Do the two rectangles overlap on the other axis (neighboring edges)?
///
/// For horizontal attraction, two windows only attract each other if they
/// face each other vertically; otherwise their edges, although aligned in
/// x, do not touch.
fn facing(a: Rectangle<i32, Logical>, b: Rectangle<i32, Logical>, horizontal: bool) -> bool {
    let (a0, a1) = span(a, !horizontal);
    let (b0, b1) = span(b, !horizontal);
    a0 < b1 && b0 < a1
}

/// Edge attraction and workspace switching at the screen edge.
impl Waystep {
    /// Full frame (decorations included) of a window placed at `loc`.
    ///
    /// `loc` is the corner of the content; the title bar is above it, the
    /// resize bar below.
    fn frame_at(&self, window: &Window, loc: Point<i32, Logical>) -> Rectangle<i32, Logical> {
        let (title, bottom) = self.decoration_heights(window);
        let size = window.geometry().size;
        Rectangle::new(
            (loc.x, loc.y - title).into(),
            (size.w, size.h + title + bottom).into(),
        )
    }

    /// Position of a window moved to `loc`, stuck to nearby edges.
    ///
    /// Candidate edges: those of the usable area of the screen under the
    /// pointer and those of the other managed windows. A zero resistance in
    /// the configuration disables attraction.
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
        // Step 1: frame of the moved window, usable area and frames of the
        // other windows.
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
        // Step 2: each axis separately (horizontal then vertical); we gather
        // the candidate edges and apply the smallest offset.
        let mut out = loc;
        for horizontal in [true, false] {
            let mut edges = Vec::new();
            if let Some(a) = area {
                let (a0, a1) = span(a, horizontal);
                edges.extend([a0, a1]);
            }
            for o in others.iter().filter(|o| facing(frame, **o, horizontal)) {
                let (o0, o1) = span(*o, horizontal);
                // Edge to edge, and aligned.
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

    /// The pointer of a move is at `pos`: pushed against the left or right
    /// edge of the screen, the window changes workspace after the delay.
    ///
    /// `edge_switch` remembers the current direction (-1 left, 1 right) and
    /// the timer's token, so as not to restart it on every motion and to be
    /// able to cancel it as soon as the pointer leaves the edge.
    pub fn edge_push(&mut self, window: &Window, pos: Point<f64, Logical>) {
        // Step 1: pushed direction. The edges considered are those of the
        // set of screens as a whole (left edge of the leftmost, right edge of
        // the rightmost); a zero delay disables the feature.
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
        // Step 2: same direction as before, the running timer continues;
        // otherwise it is cancelled, and restarted if the pointer is at an
        // edge.
        if self.edge_switch.as_ref().map_or(0, |(d, _)| *d) == dir {
            return;
        }
        self.stop_edge_push();
        if dir == 0 {
            return;
        }
        // Step 3: schedule the workspace switch. The closure receives the
        // compositor state (`state`) on each expiry and tells the loop
        // whether to call it again (`ToDuration`) or remove it (`Drop`).
        let w = window.clone();
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(delay)),
            move |_, _, state| {
                // Window closed or removed in the meantime, or no workspace
                // in that direction: we stop.
                if !w.alive() || state.space.element_location(&w).is_none() {
                    state.edge_switch = None;
                    return TimeoutAction::Drop;
                }
                let next = state.current_workspace as isize + dir;
                if next < 0 || next as usize >= state.workspaces.len() {
                    state.edge_switch = None;
                    return TimeoutAction::Drop;
                }
                // The grabbed window follows: present everywhere for the duration of the switch.
                let was = std::mem::replace(&mut window_data(&w).borrow_mut().omnipresent, true);
                state.switch_workspace(next as usize);
                window_data(&w).borrow_mut().omnipresent = was;
                state.focus_window(Some(&w), SERIAL_COUNTER.next_serial());
                // Idle screens redrawn right away (TTY backend).
                crate::udev::wake(state);
                // Still against the edge: we keep going.
                TimeoutAction::ToDuration(Duration::from_millis(delay))
            },
        );
        if let Ok(token) = inserted {
            self.edge_switch = Some((dir, token));
        }
    }

    /// Cancels the workspace-switch timer, if there is one (pointer left the
    /// edge, or end of the move).
    pub fn stop_edge_push(&mut self) {
        if let Some((_, token)) = self.edge_switch.take() {
            self.loop_handle.remove(token);
        }
    }
}

/// Tests of the pure geometric computations.
#[cfg(test)]
mod tests {
    use super::*;

    /// Sticking to the closest edge, only below the given distance, whichever
    /// side of the frame is involved.
    #[test]
    fn attraction() {
        // Left edge 3 away from edge 0: stuck; 12 away: free.
        assert_eq!(attract((3, 103), &[0, 1000], 10), -3);
        assert_eq!(attract((12, 112), &[0, 1000], 10), 0);
        // Right edge near 1000.
        assert_eq!(attract((895, 995), &[0, 1000], 10), 5);
        // The closest one wins.
        assert_eq!(attract((498, 600), &[500, 605], 10), 2);
        assert_eq!(attract((0, 10), &[], 10), 0);
    }

    /// Two windows side by side face each other; shifted vertically so far
    /// that they no longer overlap, they do not.
    #[test]
    fn facing_edges() {
        // Helper closure to write the rectangles on one line.
        let r = |x, y, w, h| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        assert!(facing(r(0, 0, 100, 100), r(100, 50, 100, 100), true));
        assert!(!facing(r(0, 0, 100, 100), r(100, 200, 100, 100), true));
    }
}
