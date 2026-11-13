// SPDX-License-Identifier: GPL-3.0-or-later
//! Session : verrouillage (ext-session-lock, swaylock), inactivité
//! (ext-idle-notify, swayidle) et inhibition de la mise en veille
//! (idle-inhibit, lecteurs vidéo).

use smithay::{
    delegate_idle_inhibit, delegate_idle_notify, delegate_session_lock,
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER},
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
    },
};

use crate::Waystep;

/// État du verrouillage.
#[derive(Default)]
pub struct Lock {
    /// Écrans masqués : rien d'autre que les surfaces de verrouillage n'est
    /// affiché ni ne reçoit d'entrées. Reste vrai si le client de
    /// verrouillage meurt sans déverrouiller.
    pub locked: bool,
    /// Confirmation à envoyer au client une fois les écrans masqués.
    pub pending: Option<SessionLocker>,
    /// Surface de verrouillage de chaque sortie.
    pub surfaces: Vec<(Output, LockSurface)>,
    /// Sorties redessinées depuis le verrouillage (bureau masqué).
    pub blanked: Vec<Output>,
}

impl SessionLockHandler for Waystep {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        tracing::info!("session verrouillée");
        self.lock.locked = true;
        self.lock.surfaces.clear();
        self.lock.blanked.clear();
        // Le « locked » part après la prochaine trame, où plus rien n'est visible.
        self.lock.pending = Some(confirmation);
        self.close_menus();
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), 0);
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
            keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        }
        self.full_redraw = 2;
    }

    fn unlock(&mut self) {
        tracing::info!("session déverrouillée");
        self.lock = Lock::default();
        let top = self.space.elements().next_back().cloned();
        self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
        self.full_redraw = 2;
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(output) = Output::from_resource(&output) else {
            return;
        };
        if let Some(geo) = self.space.output_geometry(&output) {
            surface.with_pending_state(|s| {
                s.size = Some((geo.size.w as u32, geo.size.h as u32).into());
            });
            surface.send_configure();
        }
        // Le clavier va à la surface de la première sortie.
        if self.lock.surfaces.is_empty() {
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(
                    self,
                    Some(surface.wl_surface().clone().into()),
                    SERIAL_COUNTER.next_serial(),
                );
            }
        }
        self.lock.surfaces.retain(|(o, _)| *o != output);
        self.lock.surfaces.push((output, surface));
    }
}
delegate_session_lock!(Waystep);

impl Waystep {
    pub fn is_locked(&self) -> bool {
        self.lock.locked
    }

    /// Surface de verrouillage d'une sortie.
    pub fn lock_surface_for(&self, output: &Output) -> Option<&LockSurface> {
        self.lock
            .surfaces
            .iter()
            .find(|(o, s)| o == output && s.alive())
            .map(|(_, s)| s)
    }

    /// Surface de verrouillage sous le pointeur, avec sa position globale.
    pub fn lock_surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self.space.output_under(pos).next()?;
        let loc = self.space.output_geometry(output)?.loc;
        let surface = self.lock_surface_for(output)?;
        Some((surface.wl_surface().clone(), loc.to_f64()))
    }

    /// Après une trame rendue verrouillée sur `output` : le verrouillage est
    /// confirmé au client quand toutes les sorties ont masqué le bureau.
    pub fn confirm_lock(&mut self, output: &Output) {
        if self.lock.pending.is_none() {
            return;
        }
        if !self.lock.blanked.contains(output) {
            self.lock.blanked.push(output.clone());
        }
        let all = self.space.outputs().all(|o| self.lock.blanked.contains(o));
        if all {
            if let Some(locker) = self.lock.pending.take() {
                locker.lock();
            }
        }
    }

    /// Activité de l'utilisateur (entrée clavier ou souris).
    pub fn notify_activity(&mut self) {
        let seat = self.seat.clone();
        self.idle_notifier_state.notify_activity(&seat);
    }

    /// Recalcule l'inhibition de la veille : au moins une surface vivante
    /// qui l'a demandée.
    pub fn update_idle_inhibit(&mut self) {
        self.idle_inhibitors.retain(|s| s.alive());
        let inhibited = !self.idle_inhibitors.is_empty();
        self.idle_notifier_state.set_is_inhibited(inhibited);
    }
}

impl IdleNotifierHandler for Waystep {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}
delegate_idle_notify!(Waystep);

impl IdleInhibitHandler for Waystep {
    fn inhibit(&mut self, surface: WlSurface) {
        if !self.idle_inhibitors.contains(&surface) {
            self.idle_inhibitors.push(surface);
        }
        self.update_idle_inhibit();
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.idle_inhibitors.retain(|s| *s != surface);
        self.update_idle_inhibit();
    }
}
delegate_idle_inhibit!(Waystep);
