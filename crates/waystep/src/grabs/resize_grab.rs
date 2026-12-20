//! Grab for resizing a window with the mouse.
//!
//! # Place in the whole
//!
//! Started by `Waystep::start_resize` (`shell.rs`: click on Waystep's
//! resize bar) or by `resize_request` (`handlers/xdg_shell.rs`: border
//! drawn by the application).
//!
//! Resizing a Wayland window is asynchronous: the compositor *proposes* a
//! size with a `configure`, and the client draws at that size (or at
//! another one, if it has constraints) then validates with a commit. When
//! the left or top edge is dragged, the window's position must change
//! together with its size; so it can only be moved at commit time, once the
//! actual size is known. That is the role of [`ResizeSurfaceState`], stored
//! in the surface, and of [`handle_commit`], called by
//! `handlers/compositor.rs`.
//!
//! X11 windows (through XWayland, the X server that runs legacy
//! applications under Wayland) on the contrary take their size
//! immediately: their case is handled directly in `motion`.
//!
//! # Rust notions met here
//!
//! - The `bitflags!` macro (external library): generates a set type of
//!   binary flags that can be combined with `|`, with `intersects`,
//!   `bits`…
//! - `impl From<A> for B`: the standard conversion; it also makes `a.into()`
//!   available wherever a `B` is expected.
//! - `enum` with data-carrying variants (`Resizing { edges, … }`): each
//!   variant has its own fields, and `match` extracts them.
//! - Generic with a bound `where F: FnOnce(&mut Self) -> T`: the function
//!   accepts any closure called once with the state, and returns whatever
//!   the closure returns.
//! - `RefCell`: interior mutability, see `move_grab.rs`.
//! - `bool::then` / `then_some`: turn a condition into an `Option`
//!   (`Some(value)` if true, `None` otherwise).

use crate::Waystep;
use smithay::utils::IsAlive;
use smithay::{
    desktop::{Space, Window},
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
        GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData,
        MotionEvent, PointerGrab, PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, Rectangle, Size},
    wayland::{compositor, shell::xdg::SurfaceCachedState},
};
use std::cell::RefCell;

// Grabbed edges. The values match exactly those of
// `xdg_toplevel::ResizeEdge` (top = 1, bottom = 2, left = 4, right = 8,
// corners = sums), which allows the direct conversion below.
bitflags::bitflags! {
    /// Edge or corner of the window dragged during a resize.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct ResizeEdge: u32 {
        const TOP          = 0b0001;
        const BOTTOM       = 0b0010;
        const LEFT         = 0b0100;
        const RIGHT        = 0b1000;

        const TOP_LEFT     = Self::TOP.bits() | Self::LEFT.bits();
        const BOTTOM_LEFT  = Self::BOTTOM.bits() | Self::LEFT.bits();

        const TOP_RIGHT    = Self::TOP.bits() | Self::RIGHT.bits();
        const BOTTOM_RIGHT = Self::BOTTOM.bits() | Self::RIGHT.bits();
    }
}

/// Conversion from the `xdg_shell` protocol's edge.
///
/// The `unwrap()` cannot fail for the values defined by the protocol, all
/// made of the four bits above.
impl From<xdg_toplevel::ResizeEdge> for ResizeEdge {
    #[inline]
    fn from(x: xdg_toplevel::ResizeEdge) -> Self {
        Self::from_bits(x as u32).unwrap()
    }
}

/// A window resize in progress.
pub struct ResizeSurfaceGrab {
    start_data: PointerGrabStartData<Waystep>,
    window: Window,

    /// Dragged edge or corner.
    edges: ResizeEdge,

    /// Position and size of the window at the start of the grab.
    initial_rect: Rectangle<i32, Logical>,
    /// Last size proposed to the client, clamped to its minimum and maximum
    /// sizes.
    last_window_size: Size<i32, Logical>,
}

impl ResizeSurfaceGrab {
    /// Prepares the grab and records in the surface (Wayland windows only)
    /// that a resize is in progress, so that [`handle_commit`] corrects the
    /// position on the following commits.
    pub fn start(
        start_data: PointerGrabStartData<Waystep>,
        window: Window,
        edges: ResizeEdge,
        initial_window_rect: Rectangle<i32, Logical>,
    ) -> Self {
        let initial_rect = initial_window_rect;
        tracing::debug!(?edges, ?initial_rect, "resize grab started");

        if let Some(t) = window.toplevel() {
            ResizeSurfaceState::with(t.wl_surface(), |state| {
                *state = ResizeSurfaceState::Resizing {
                    edges,
                    initial_rect,
                };
            });
        }

        Self {
            start_data,
            window,
            edges,
            initial_rect,
            last_window_size: initial_rect.size,
        }
    }
}

/// Behavior of the grab for each pointer event. As for moving
/// (`move_grab.rs`), only `motion`, `button` and `unset` have their own
/// logic; the others forward the event unchanged.
impl PointerGrab<Waystep> for ResizeSurfaceGrab {
    /// The pointer moves: we compute the new size and propose it to the
    /// window.
    fn motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        _focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);
        // Window closed or removed from the screen during the resize.
        if !self.window.alive() || data.space.element_location(&self.window).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }

        // Step 1: raw new size from the pointer movement. Dragging the left
        // (or top) edge to the left (or up) enlarges the window: the
        // movement is then taken in the opposite direction.
        let mut delta = event.location - self.start_data.location;

        let mut new_window_width = self.initial_rect.size.w;
        let mut new_window_height = self.initial_rect.size.h;

        if self.edges.intersects(ResizeEdge::LEFT | ResizeEdge::RIGHT) {
            if self.edges.intersects(ResizeEdge::LEFT) {
                delta.x = -delta.x;
            }

            new_window_width = (self.initial_rect.size.w as f64 + delta.x) as i32;
        }

        if self.edges.intersects(ResizeEdge::TOP | ResizeEdge::BOTTOM) {
            if self.edges.intersects(ResizeEdge::TOP) {
                delta.y = -delta.y;
            }

            new_window_height = (self.initial_rect.size.h as f64 + delta.y) as i32;
        }

        // Step 2: bounds imposed by the application. A Wayland window
        // declares them in its surface state (`set_min_size`,
        // `set_max_size`), an X11 window in its size hints. A zero value
        // means "no limit".
        let (min_size, max_size) = match (self.window.toplevel(), self.window.x11_surface()) {
            (Some(t), _) => compositor::with_states(t.wl_surface(), |states| {
                let mut guard = states.cached_state.get::<SurfaceCachedState>();
                let data = guard.current();
                (data.min_size, data.max_size)
            }),
            (None, Some(x)) => (
                x.min_size().unwrap_or_default(),
                x.max_size().unwrap_or_default(),
            ),
            (None, None) => (Size::default(), Size::default()),
        };

        let min_width = min_size.w.max(1);
        let min_height = min_size.h.max(1);

        let max_width = if max_size.w == 0 {
            i32::MAX
        } else {
            max_size.w
        };
        let max_height = if max_size.h == 0 {
            i32::MAX
        } else {
            max_size.h
        };

        // Step 3: final size, clamped.
        self.last_window_size = Size::from((
            new_window_width.max(min_width).min(max_width),
            new_window_height.max(min_height).min(max_height),
        ));

        if let Some(x) = self.window.x11_surface() {
            // X11: the window takes its new size at once; the left and top
            // edges move its corner.
            let size = self.last_window_size;
            let mut loc = self.initial_rect.loc;
            if self.edges.intersects(ResizeEdge::LEFT) {
                loc.x += self.initial_rect.size.w - size.w;
            }
            if self.edges.intersects(ResizeEdge::TOP) {
                loc.y += self.initial_rect.size.h - size.h;
            }
            let _ = x.configure(Rectangle::new(loc, size));
            data.space.map_element(self.window.clone(), loc, true);
            return;
        }
        // Step 4 (Wayland): propose the size with a `configure`. The
        // position will be corrected on the client's commit
        // (`handle_commit`).
        let Some(xdg) = self.window.toplevel() else {
            return;
        };
        xdg.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Resizing);
            state.size = Some(self.last_window_size);
        });

        let sent = xdg.send_pending_configure();
        tracing::trace!(size = ?self.last_window_size, ?sent, "resize configure");
    }

    fn relative_motion(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        focus: Option<(crate::focus::FocusTarget, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    /// Button: releasing the left button ends the resize.
    fn button(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);

        // The grab lasts as long as the button that started it is held:
        // the left one (resize bar, side strips, client request) or the
        // right one (Alt + right drag). Codes from the kernel's
        // linux/input-event-codes.h.
        if !handle.current_pressed().contains(&self.start_data.button) {
            // That button is released: end the grab (see `unset`).
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        details: AxisFrame,
    ) {
        handle.axis(data, details)
    }

    fn frame(&mut self, data: &mut Waystep, handle: &mut PointerInnerHandle<'_, Waystep>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event)
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event)
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event)
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event)
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event)
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event)
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event)
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Waystep,
        handle: &mut PointerInnerHandle<'_, Waystep>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event)
    }

    fn start_data(&self) -> &PointerGrabStartData<Waystep> {
        &self.start_data
    }

    /// End of the resize, button released or grab cancelled (lock, another
    /// grab): the "Resizing" state must not stay set.
    ///
    /// The surface switches to "waiting for the last commit": the client
    /// will answer this last configure, and it is on that commit that the
    /// position is corrected one last time. Nothing to do for an X11 window.
    fn unset(&mut self, _data: &mut Waystep) {
        tracing::debug!(size = ?self.last_window_size, "resize grab ended");
        let Some(xdg) = self.window.toplevel() else {
            return;
        };
        if !self.window.alive() {
            return;
        }
        xdg.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Resizing);
            state.size = Some(self.last_window_size);
        });
        xdg.send_pending_configure();
        ResizeSurfaceState::with(xdg.wl_surface(), |state| {
            *state = ResizeSurfaceState::WaitingForLastCommit {
                edges: self.edges,
                initial_rect: self.initial_rect,
            };
        });
    }
}

/// State of the resize operation.
///
/// It is stored inside of WlSurface,
/// and can be accessed using [`ResizeSurfaceState::with`]
///
/// A three-state machine: `Idle` (nothing in progress) → `Resizing` (during
/// the grab) → `WaitingForLastCommit` (grab over, last commit expected) →
/// `Idle`. Storing it in the surface rather than in the grab makes it
/// possible to handle commits that arrive after the grab has ended.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
enum ResizeSurfaceState {
    /// No resize in progress (the default value, `#[default]`).
    #[default]
    Idle,
    /// Grab in progress.
    Resizing {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
    /// Resize is done, we are now waiting for last commit, to do the final move
    WaitingForLastCommit {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
}

impl ResizeSurfaceState {
    /// Gives write access to the state stored in `surface`, creating it (as
    /// `Idle`) if it does not exist yet.
    ///
    /// Smithay attaches a typed data table (`data_map`) to each surface: we
    /// store a `RefCell<ResizeSurfaceState>` in it, which `borrow_mut()`
    /// lets us modify even though the table is only accessible for reading.
    fn with<F, T>(surface: &WlSurface, cb: F) -> T
    where
        F: FnOnce(&mut Self) -> T,
    {
        compositor::with_states(surface, |states| {
            states.data_map.insert_if_missing(RefCell::<Self>::default);
            let state = states.data_map.get::<RefCell<Self>>().unwrap();

            cb(&mut state.borrow_mut())
        })
    }

    /// On commit: returns the dragged edges and the starting rectangle if a
    /// resize is in progress or has just finished (and then goes back to
    /// `Idle`); `None` otherwise.
    fn commit(&mut self) -> Option<(ResizeEdge, Rectangle<i32, Logical>)> {
        match *self {
            Self::Resizing {
                edges,
                initial_rect,
            } => Some((edges, initial_rect)),
            Self::WaitingForLastCommit {
                edges,
                initial_rect,
            } => {
                // The resize is done, let's go back to idle
                *self = Self::Idle;

                Some((edges, initial_rect))
            }
            Self::Idle => None,
        }
    }
}

/// Should be called on `WlSurface::commit`
///
/// Corrects the position of a Wayland window resized by its left or top
/// edge: the opposite edge (right or bottom) must stay in place, whatever
/// size the client finally adopted.
///
/// The return type `Option<()>` carries no useful value: it only allows
/// using `?` to leave early when the surface is not a displayed window.
pub fn handle_commit(space: &mut Space<Window>, surface: &WlSurface) -> Option<()> {
    // Step 1: the window whose main surface is `surface`.
    let window = space
        .elements()
        .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
        .cloned()?;

    let mut window_loc = space.element_location(&window)?;
    let geometry = window.geometry();

    // Step 2: new position, axis by axis. `None` on an axis: nothing to
    // change (right or bottom edge dragged, or no resize).
    // Example: a window 400 wide at x = 100, dragged by the left edge to
    // 500 wide; x becomes 100 + (400 − 500) = 0.
    let new_loc: Point<Option<i32>, Logical> = ResizeSurfaceState::with(surface, |state| {
        state
            .commit()
            .and_then(|(edges, initial_rect)| {
                // If the window is being resized by top or left, its location must be adjusted
                // accordingly.
                edges.intersects(ResizeEdge::TOP_LEFT).then(|| {
                    let new_x = edges
                        .intersects(ResizeEdge::LEFT)
                        .then_some(initial_rect.loc.x + (initial_rect.size.w - geometry.size.w));

                    let new_y = edges
                        .intersects(ResizeEdge::TOP)
                        .then_some(initial_rect.loc.y + (initial_rect.size.h - geometry.size.h));

                    (new_x, new_y).into()
                })
            })
            .unwrap_or_default()
    });

    if let Some(new_x) = new_loc.x {
        window_loc.x = new_x;
    }
    if let Some(new_y) = new_loc.y {
        window_loc.y = new_y;
    }

    if new_loc.x.is_some() || new_loc.y.is_some() {
        // If TOP or LEFT side of the window got resized, we have to move it
        space.map_element(window, window_loc, false);
    }

    Some(())
}
