// SPDX-License-Identifier: GPL-3.0-or-later
//! Session : verrouillage (ext-session-lock, swaylock), inactivité
//! (ext-idle-notify, swayidle) et inhibition de la mise en veille
//! (idle-inhibit, lecteurs vidéo).
//!
//! # Place dans l'ensemble
//!
//! Trois protocoles, chacun selon le modèle de délégation décrit dans
//! `handlers/mod.rs` (trait `*Handler` + macro `delegate_*!`) :
//!
//! - **ext-session-lock** : un client de verrouillage (swaylock) demande au
//!   compositeur de cacher le bureau, puis fournit une surface par écran
//!   (champ de mot de passe). Le compositeur ne confirme le verrouillage
//!   qu'une fois le bureau réellement masqué sur tous les écrans, pour
//!   qu'aucune image du bureau ne reste visible. Le rendu (`render.rs`)
//!   consulte [`Waystep::is_locked`] et appelle [`Waystep::confirm_lock`]
//!   après chaque trame ; l'entrée (`input.rs`)
//!   renvoie tout vers la surface de verrouillage.
//! - **ext-idle-notify** : un client (swayidle) demande à être prévenu
//!   après N secondes sans activité ; `input.rs` signale chaque activité
//!   par [`Waystep::notify_activity`].
//! - **idle-inhibit** : une application (lecteur vidéo) empêche la mise en
//!   veille tant que sa surface existe.
//!
//! # Notions Rust rencontrées ici
//!
//! - `#[derive(Default)]` : attribut qui fait écrire par le compilateur une
//!   valeur par défaut du type (faux, `None`, listes vides) ; on s'en sert
//!   pour remettre l'état à zéro au déverrouillage.
//! - `let … else { return; }` : déstructurer une valeur, et quitter la
//!   fonction si elle ne correspond pas au motif attendu.
//! - `?` sur une `Option` : si la valeur est `None`, la fonction renvoie
//!   aussitôt `None` ; sinon on continue avec la valeur contenue.
//! - `retain(|x| …)` : garder dans un vecteur les seuls éléments pour
//!   lesquels la fermeture renvoie vrai.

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
///
/// Rangé dans le champ `lock` de [`Waystep`] ; `Lock::default()` correspond à
/// une session déverrouillée.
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

/// Réactions de Waystep au protocole de verrouillage.
impl SessionLockHandler for Waystep {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    /// Un client demande le verrouillage. On masque tout de suite, mais la
    /// confirmation (`locker.lock()`) attend que chaque écran ait été
    /// redessiné sans le bureau (voir [`Waystep::confirm_lock`]).
    fn lock(&mut self, confirmation: SessionLocker) {
        tracing::info!("session verrouillée");
        // Étape 1 : passer en mode verrouillé, en oubliant les surfaces d'un
        // verrouillage précédent.
        self.lock.locked = true;
        self.lock.surfaces.clear();
        self.lock.blanked.clear();
        // Le « locked » part après la prochaine trame, où plus rien n'est visible.
        self.lock.pending = Some(confirmation);
        // Étape 2 : couper tout ce qui pourrait encore capter les entrées :
        // menus de Waystep, grab du pointeur (déplacement de fenêtre en
        // cours, menu d'application…), grab et focus du clavier. Un *grab*
        // est un mode où un objet capte toutes les entrées en ignorant ce qui
        // est sous le pointeur ; le *sérial* est un numéro croissant qui
        // identifie chaque événement et permet de vérifier qu'une requête
        // répond à une action récente de l'utilisateur.
        self.close_menus();
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), 0);
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
            keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        }
        // Étape 3 : redessiner en entier les deux prochaines trames
        // (`full_redraw`, utilisé par le backend imbriqué).
        self.full_redraw = 2;
    }

    /// Le client de verrouillage a validé le mot de passe : tout revient,
    /// et le clavier va à la fenêtre du dessus.
    fn unlock(&mut self) {
        tracing::info!("session déverrouillée");
        self.lock = Lock::default();
        // `elements()` parcourt les fenêtres de l'arrière vers l'avant ;
        // `next_back()` prend donc la plus haute.
        let top = self.space.elements().next_back().cloned();
        self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
        self.refresh_pointer_focus();
        self.full_redraw = 2;
    }

    /// Le client de verrouillage fournit sa surface pour une sortie : elle
    /// reçoit la taille de l'écran entier, et le clavier si c'est la
    /// première.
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
        // Une seule surface par sortie : la nouvelle remplace l'ancienne.
        self.lock.surfaces.retain(|(o, _)| *o != output);
        self.lock.surfaces.push((output, surface));
    }
}
delegate_session_lock!(Waystep);

/// Fonctions de session utilisées par le rendu et l'entrée.
impl Waystep {
    pub fn is_locked(&self) -> bool {
        self.lock.locked
    }

    /// Surface de verrouillage d'une sortie.
    ///
    /// Les surfaces dont le client est mort (`alive()` faux) sont ignorées :
    /// l'écran reste alors masqué, sans rien d'interactif.
    pub fn lock_surface_for(&self, output: &Output) -> Option<&LockSurface> {
        self.lock
            .surfaces
            .iter()
            .find(|(o, s)| o == output && s.alive())
            .map(|(_, s)| s)
    }

    /// Surface de verrouillage sous le pointeur, avec sa position globale.
    ///
    /// La position renvoyée est le coin de la sortie : la surface couvre
    /// tout l'écran.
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
    ///
    /// Sans confirmation en attente (déjà envoyée, ou pas de verrouillage),
    /// rien à faire.
    pub fn confirm_lock(&mut self, output: &Output) {
        if self.lock.pending.is_none() {
            return;
        }
        if !self.lock.blanked.contains(output) {
            self.lock.blanked.push(output.clone());
        }
        let all = self.space.outputs().all(|o| self.lock.blanked.contains(o));
        if all {
            // `take()` retire la valeur de l'`Option` (qui devient `None`) :
            // la confirmation ne peut partir qu'une fois.
            if let Some(locker) = self.lock.pending.take() {
                locker.lock();
            }
        }
    }

    /// Activité de l'utilisateur (entrée clavier ou souris).
    ///
    /// Remet à zéro les minuteries d'inactivité des clients `ext-idle-notify`.
    pub fn notify_activity(&mut self) {
        // Copie du seat (pointeur partagé, copie peu coûteuse) : on ne peut
        // pas prêter `self.seat` en lecture tout en modifiant
        // `self.idle_notifier_state`, deux champs du même `self` empruntés
        // par des méthodes distinctes.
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

/// Inactivité : Smithay tient les minuteries, Waystep ne fournit que l'accès
/// à leur état.
impl IdleNotifierHandler for Waystep {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}
delegate_idle_notify!(Waystep);

/// Inhibition de la veille : la liste `idle_inhibitors` retient les surfaces
/// qui l'ont demandée.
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
