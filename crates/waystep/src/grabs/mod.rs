//! Grabs du pointeur : déplacement et redimensionnement interactifs des
//! fenêtres.
//!
//! # Place dans l'ensemble
//!
//! Un *grab* est un mode temporaire où un objet du compositeur reçoit tous
//! les événements du pointeur (mouvements, boutons, molette, gestes), au
//! lieu que Smithay les envoie au client sous le pointeur. On l'installe
//! par `pointer.set_grab(…)` et il se termine par `unset_grab`, en général
//! au relâchement du bouton.
//!
//! Chaque grab est une structure qui implémente le trait
//! `smithay::input::pointer::PointerGrab` : une fonction par type
//! d'événement. La plupart se contentent de transmettre l'événement tel
//! quel (`handle.axis(…)`…) ; seules `motion`, `button` et `unset`
//! portent la logique propre au grab.
//!
//! Les grabs sont lancés depuis `handlers/xdg_shell.rs` (demande du
//! client) et depuis `shell.rs` (clic sur la barre de titre ou la barre de
//! redimensionnement dessinées par Waystep, Alt + clic). Le dock a son
//! propre grab de glisser, dans `dock.rs`.
//!
//! Notion Rust : `pub mod x;` déclare le sous-module `x.rs` et le rend
//! public ; `pub use x::Type;` permet d'écrire `grabs::Type` au lieu de
//! `grabs::x::Type`.

pub mod move_grab;
pub use move_grab::MoveSurfaceGrab;

pub mod resize_grab;
pub use resize_grab::ResizeSurfaceGrab;
