//! Pointer grabs: interactive moving and resizing of windows.
//!
//! # Place in the whole
//!
//! A *grab* is a temporary mode in which one object of the compositor
//! receives every pointer event (motion, buttons, scroll wheel, gestures),
//! instead of Smithay sending them to the client under the pointer. It is
//! installed with `pointer.set_grab(…)` and ends with `unset_grab`, usually
//! when the button is released.
//!
//! Each grab is a struct that implements the trait
//! `smithay::input::pointer::PointerGrab`: one function per event type.
//! Most of them simply forward the event unchanged (`handle.axis(…)`…);
//! only `motion`, `button` and `unset` carry the grab's own logic.
//!
//! Grabs are started from `handlers/xdg_shell.rs` (request from the client)
//! and from `shell.rs` (click on the title bar or the resize bar drawn by
//! Waystep, Alt + click). The dock has its own drag grab, in `dock.rs`.
//!
//! Rust notion: `pub mod x;` declares the submodule `x.rs` and makes it
//! public; `pub use x::Type;` lets other code write `grabs::Type` instead of
//! `grabs::x::Type`.

pub mod move_grab;
pub use move_grab::MoveSurfaceGrab;

pub mod resize_grab;
pub use resize_grab::ResizeSurfaceGrab;
