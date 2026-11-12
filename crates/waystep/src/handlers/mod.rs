mod compositor;
pub mod layer_shell;
mod session;
pub use session::Lock;
mod protocols;
mod xdg_shell;

use crate::Waystep;

//
// Wl Seat
//

use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::wayland::output::OutputHandler;
use smithay::wayland::selection::data_device::{
    set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState,
    ServerDndGrabHandler,
};
use smithay::wayland::selection::SelectionHandler;
use smithay::{delegate_data_device, delegate_output, delegate_seat};

impl SeatHandler for Waystep {
    type KeyboardFocus = crate::focus::FocusTarget;
    type PointerFocus = crate::focus::FocusTarget;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Waystep> {
        &mut self.seat_state
    }

    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        self.cursor_status = image;
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&crate::focus::FocusTarget>) {
        let dh = &self.display_handle;
        let client = focused
            .and_then(|f| f.surface())
            .and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client);
    }
}

delegate_seat!(Waystep);

//
// Wl Data Device
//

impl SelectionHandler for Waystep {
    type SelectionUserData = ();
}

impl DataDeviceHandler for Waystep {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Waystep {}
impl ServerDndGrabHandler for Waystep {}

delegate_data_device!(Waystep);

//
// Wl Output & Xdg Output
//

impl OutputHandler for Waystep {}
delegate_output!(Waystep);
