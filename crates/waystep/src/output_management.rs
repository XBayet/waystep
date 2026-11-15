// SPDX-License-Identifier: GPL-3.0-or-later
//! Réglage des écrans : `wlr-output-management-unstable-v1` (wlr-randr,
//! kanshi, wdisplays).
//!
//! Appliqués : résolution (modes de l'écran ; tout mode en imbriqué),
//! rotation, échelle, position. Refusée : l'extinction d'un écran.
//!
//! # Le protocole en bref
//!
//! Un **protocole** Wayland est un ensemble d'objets et de messages entre
//! client et compositeur. Celui-ci en définit plusieurs :
//!
//! - `zwlr_output_manager_v1` : le **global** (objet de départ que le client
//!   découvre) ; le compositeur y annonce les écrans, puis envoie `done`
//!   avec un **sérial** qui identifie cette version de l'état ;
//! - `zwlr_output_head_v1` (« tête ») : un écran tel que le client le voit
//!   (nom, taille physique, position, échelle, rotation, mode courant) ;
//! - `zwlr_output_mode_v1` : un mode (résolution + fréquence) d'une tête ;
//! - `zwlr_output_configuration_v1` : une demande de changement que le
//!   client construit tête par tête, puis soumet par `test` (vérifier
//!   seulement) ou `apply` (appliquer) ; le compositeur répond
//!   `succeeded`, `failed` ou `cancelled` (état périmé) ;
//! - `zwlr_output_configuration_head_v1` : les réglages demandés pour une tête.
//!
//! # Place dans l'ensemble
//!
//! Le global est créé par [`create_global`] au démarrage. Les autres
//! modules appellent [`Waystep::output_management_refresh`] dès que les
//! sorties changent (branchement dans `udev.rs`, rechargement dans
//! `ipc.rs`…). Les changements de mode passent par
//! `Waystep::set_output_mode` (`outputs.rs`), qui délègue au backend.
//!
//! # Notions rencontrées
//!
//! - **traits `GlobalDispatch` / `Dispatch`** : wayland-server appelle
//!   `bind` quand un client s'attache au global, et `request` pour chaque
//!   message reçu sur un objet. Chaque objet porte des « données
//!   utilisateur » (le troisième paramètre de type : `()`, `Output`,
//!   `ConfigData`…) qu'on retrouve à chaque requête.
//! - **`Arc<Mutex<…>>`** : la configuration en cours est partagée entre
//!   l'objet configuration et ses objets « tête de configuration ».
//!   wayland-server exige des données partageables entre threads, d'où
//!   `Arc` (compteur de références atomique) et `Mutex` (verrou) plutôt
//!   que `Rc<RefCell<…>>`. `lock().unwrap()` prend le verrou.
//! - **`std::mem::take`** : sort une valeur d'un champ en y laissant la
//!   valeur par défaut, pour la modifier pendant qu'on emprunte `self`.
//! - **`post_error`** : erreur de protocole ; le client fautif est déconnecté.

use std::sync::{Arc, Mutex};

use smithay::{
    output::{Mode, Output, Scale},
    reexports::{
        wayland_protocols_wlr::output_management::v1::server::{
            zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
            zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
            zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
            zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
            zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
        },
        wayland_server::{
            protocol::wl_output, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New,
            Resource, WEnum,
        },
    },
    utils::{Logical, Point, Transform},
};

use crate::Waystep;

/// Version du protocole annoncée (la 4 ajoute la synchronisation adaptative).
const VERSION: u32 = 4;

/// Ce qu'un client voit d'une sortie : la tête et ses modes.
struct Head {
    /// Sortie décrite par cette tête.
    output: Output,
    /// Objet tête côté client.
    head: ZwlrOutputHeadV1,
    /// Modes annoncés, avec l'objet mode correspondant côté client.
    modes: Vec<(Mode, ZwlrOutputModeV1)>,
    /// Dernier état envoyé, pour n'envoyer ensuite que les différences.
    sent: HeadState,
}

/// État annoncé d'une sortie.
///
/// `#[derive(PartialEq)]` permet de comparer deux états avec `==` / `!=`.
#[derive(Debug, Clone, PartialEq)]
struct HeadState {
    mode: Option<Mode>,
    position: Point<i32, Logical>,
    transform: Transform,
    scale: f64,
}

/// Un client attaché au global, et les têtes qu'on lui a annoncées.
struct Manager {
    manager: ZwlrOutputManagerV1,
    heads: Vec<Head>,
}

/// État du protocole, rangé dans `Waystep::output_management`.
pub struct OutputManagement {
    /// Un gestionnaire par client attaché.
    managers: Vec<Manager>,
    /// Sérial de l'état courant des sorties, envoyé avec `done`. Une
    /// configuration construite sur un sérial plus ancien est annulée.
    serial: u32,
}

/// Valeur initiale écrite à la main (et non dérivée) parce que le sérial
/// doit commencer à 1.
impl Default for OutputManagement {
    fn default() -> Self {
        // Jamais 0 : wlr-randr attend un numéro non nul.
        OutputManagement {
            managers: Vec::new(),
            serial: 1,
        }
    }
}

/// Réglages demandés pour une sortie.
///
/// Chaque champ est un `Option` : `None` = « pas de changement demandé ».
#[derive(Debug, Default, Clone)]
struct HeadConfig {
    /// Un des modes annoncés de l'écran.
    mode: Option<Mode>,
    /// Mode libre (largeur, hauteur, fréquence en mHz), accepté seulement
    /// en mode imbriqué.
    custom_mode: Option<(i32, i32, i32)>,
    position: Option<Point<i32, Logical>>,
    transform: Option<Transform>,
    scale: Option<f64>,
}

/// Configuration en cours de construction par un client.
pub struct PendingConfig {
    /// Sérial sur lequel le client s'est basé.
    serial: u32,
    /// `None` : sortie à éteindre.
    heads: Vec<(Output, Option<HeadConfig>)>,
    /// Une configuration ne sert qu'une fois (test ou application).
    used: bool,
}

/// Données de l'objet configuration : la configuration partagée.
type ConfigData = Arc<Mutex<PendingConfig>>;
/// Données d'un objet « tête de configuration » : la configuration
/// partagée et l'indice de la tête dans `heads` (`usize::MAX` = aucune).
type ConfigHeadData = (ConfigData, usize);

/// Crée le global du protocole ; appelée une fois au démarrage.
pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Waystep, ZwlrOutputManagerV1, _>(VERSION, ());
}

use crate::outputs::user_transform;

impl Waystep {
    /// État actuel d'une sortie, sous la forme annoncée aux clients. La
    /// rotation est celle choisie par l'utilisateur (`outputs.rs`), pas la
    /// rotation interne de la sortie.
    fn head_state(&self, output: &Output) -> HeadState {
        HeadState {
            mode: output.current_mode(),
            position: self
                .space
                .output_geometry(output)
                .map(|g| g.loc)
                .unwrap_or_default(),
            transform: user_transform(output),
            scale: output.current_scale().fractional_scale(),
        }
    }

    /// Crée la tête d'une sortie pour un client et lui envoie tout son état.
    ///
    /// Renvoie `None` si le client a disparu ou si l'objet n'a pas pu être
    /// créé. L'ordre des messages suit le protocole : annonce de la tête,
    /// description, modes, puis état courant (sans `done`, envoyé par
    /// l'appelant).
    fn announce_head(&self, manager: &ZwlrOutputManagerV1, output: &Output) -> Option<Head> {
        // Étape 1 : création de l'objet tête côté client ; ses données
        // utilisateur sont la sortie, retrouvée dans les requêtes du client.
        let client = manager.client()?;
        let dh = &self.display_handle;
        let head = client
            .create_resource::<ZwlrOutputHeadV1, _, Waystep>(dh, manager.version(), output.clone())
            .ok()?;
        manager.head(&head);
        head.name(output.name());
        head.description(output.description());
        let props = output.physical_properties();
        if props.size.w > 0 && props.size.h > 0 {
            head.physical_size(props.size.w, props.size.h);
        }
        // Étape 2 : un objet mode par mode de l'écran, le préféré marqué.
        let mut modes = Vec::new();
        let preferred = output.preferred_mode();
        for mode in output.modes() {
            let Ok(res) = client.create_resource::<ZwlrOutputModeV1, _, Waystep>(
                dh,
                manager.version(),
                (output.clone(), mode),
            ) else {
                continue;
            };
            head.mode(&res);
            res.size(mode.size.w, mode.size.h);
            res.refresh(mode.refresh);
            if preferred == Some(mode) {
                res.preferred();
            }
            modes.push((mode, res));
        }
        // Les messages ajoutés par une version plus récente du protocole ne
        // sont envoyés qu'aux clients qui la connaissent.
        if head.version() >= 2 {
            head.make(props.make.clone());
            head.model(props.model.clone());
        }
        // Étape 3 : état complet.
        let sent = self.head_state(output);
        send_head_state(&head, &modes, &sent, None);
        Some(Head {
            output: output.clone(),
            head,
            modes,
            sent,
        })
    }

    /// À appeler quand les sorties changent (branchement, échelle, position…) :
    /// les clients reçoivent les différences, puis `done`.
    ///
    /// Pour chaque client : les têtes des sorties disparues sont closes
    /// (`finished`), les nouvelles sorties annoncées, les autres mises à
    /// jour. Si quelque chose a changé, le sérial avance et tous les clients
    /// reçoivent `done` : leurs configurations en cours deviennent périmées.
    pub fn output_management_refresh(&mut self) {
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        // La liste des clients est sortie de `self` le temps de la boucle :
        // `announce_head` emprunte `self` en lecture pendant qu'on modifie
        // les têtes, ce que Rust refuserait sur le même champ.
        let mut managers = std::mem::take(&mut self.output_management.managers);
        let mut changed = false;
        for m in &mut managers {
            // Sorties disparues.
            m.heads.retain(|h| {
                let keep = outputs.contains(&h.output);
                if !keep {
                    for (_, mode) in &h.modes {
                        mode.finished();
                    }
                    h.head.finished();
                    changed = true;
                }
                keep
            });
            // Sorties nouvelles ou modifiées.
            for output in &outputs {
                match m.heads.iter_mut().find(|h| h.output == *output) {
                    None => {
                        if let Some(head) = self.announce_head(&m.manager, output) {
                            m.heads.push(head);
                            changed = true;
                        }
                    }
                    Some(h) => {
                        let now = self.head_state(output);
                        if now != h.sent {
                            send_head_state(&h.head, &h.modes, &now, Some(&h.sent));
                            h.sent = now;
                            changed = true;
                        }
                    }
                }
            }
        }
        self.output_management.managers = managers;
        if changed {
            // `wrapping_add` repasse à 0 après le maximum au lieu de paniquer ;
            // `max(1)` évite alors la valeur 0.
            self.output_management.serial = self.output_management.serial.wrapping_add(1).max(1);
            let serial = self.output_management.serial;
            for m in &self.output_management.managers {
                m.manager.done(serial);
            }
        }
    }

    /// Vérifie (et, si `apply`, applique) une configuration.
    ///
    /// Appelée par les requêtes `test` et `apply` du client. Toute la
    /// vérification a lieu avant la moindre modification ; l'application
    /// suit, sortie par sortie.
    fn run_config(&mut self, config: &ZwlrOutputConfigurationV1, data: &ConfigData, apply: bool) {
        // Étape 1 : contrôles du protocole (usage unique, sérial à jour,
        // toutes les sorties mentionnées).
        let mut pending = data.lock().unwrap();
        if pending.used {
            config.post_error(
                zwlr_output_configuration_v1::Error::AlreadyUsed,
                "configuration déjà appliquée ou testée",
            );
            return;
        }
        pending.used = true;
        // Configuration périmée (écran branché entre-temps) : annulée, avant
        // tout contrôle ; le client recommence avec les nouvelles sorties.
        if pending.serial != self.output_management.serial {
            config.cancelled();
            return;
        }
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        if outputs
            .iter()
            .any(|o| !pending.heads.iter().any(|(h, _)| h == o))
        {
            config.post_error(
                zwlr_output_configuration_v1::Error::UnconfiguredHead,
                "toutes les sorties doivent être activées ou désactivées",
            );
            return;
        }
        // Étape 2 : vérification de chaque sortie et préparation de la
        // liste des changements.
        // Vérification : modes connus de l'écran (ou personnalisés en mode
        // imbriqué), échelles raisonnables. L'extinction n'est pas prise en charge.
        let mut changes = Vec::new();
        for (output, conf) in &pending.heads {
            let Some(conf) = conf else {
                tracing::info!(
                    output = output.name(),
                    "extinction d'un écran : non prise en charge"
                );
                config.failed();
                return;
            };
            // Mode retenu et indicateur « personnalisé ». Le `match` sur un
            // couple traite les quatre combinaisons ; `_` accepte n'importe
            // quelle valeur.
            let mode = match (conf.mode, conf.custom_mode) {
                (Some(m), _) => Some((m, false)),
                (None, Some((w, h, refresh))) => {
                    if !crate::outputs::is_nested(output) {
                        tracing::info!(
                            output = output.name(),
                            "mode personnalisé : non pris en charge sur un vrai écran"
                        );
                        config.failed();
                        return;
                    }
                    let refresh = if refresh > 0 { refresh } else { 60_000 };
                    Some((
                        Mode {
                            size: (w, h).into(),
                            refresh,
                        },
                        true,
                    ))
                }
                (None, None) => None,
            };
            if conf.scale.is_some_and(|s| !(0.5..=4.0).contains(&s)) {
                config.failed();
                return;
            }
            changes.push((
                output.clone(),
                mode,
                conf.transform,
                conf.scale,
                conf.position,
            ));
        }
        // Le verrou est rendu avant d'appliquer : les fonctions appelées
        // ensuite n'en ont pas besoin et peuvent prendre du temps.
        drop(pending);
        // Étape 3 : application (requête `apply` seulement). Un mode refusé
        // par le backend interrompt tout ; les clients reçoivent alors l'état
        // réel des sorties.
        if apply {
            for (output, mode, transform, scale, position) in changes {
                if let Some((mode, custom)) = mode {
                    if !self.set_output_mode(&output, mode, custom) {
                        tracing::warn!(output = output.name(), ?mode, "changement de mode refusé");
                        config.failed();
                        self.output_management_refresh();
                        return;
                    }
                }
                if let Some(t) = transform {
                    crate::outputs::set_user_transform(&output, t);
                }
                if let Some(scale) = scale {
                    output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
                }
                if let Some(pos) = position {
                    output.change_current_state(None, None, None, Some(pos));
                    self.space.map_output(&output, pos);
                }
                tracing::info!(
                    output = output.name(),
                    ?mode,
                    ?transform,
                    ?scale,
                    ?position,
                    "sortie réglée"
                );
            }
            // Les menus ouverts se rapportaient à l'ancienne géométrie.
            self.close_menus();
            self.full_redraw = self.full_redraw.max(2);
            self.output_management_refresh();
        }
        config.succeeded();
    }
}

/// Envoie l'état d'une tête (complet si `before` est `None`, sinon les
/// différences), sans `done`.
///
/// `is_none_or(|b| …)` est vrai si `before` est absent, ou si la condition
/// est vraie sur sa valeur : soit tout envoyer, soit seulement ce qui a changé.
/// Le mode courant n'est envoyé que s'il fait partie des modes annoncés.
fn send_head_state(
    head: &ZwlrOutputHeadV1,
    modes: &[(Mode, ZwlrOutputModeV1)],
    now: &HeadState,
    before: Option<&HeadState>,
) {
    if before.is_none() {
        head.enabled(1);
    }
    if before.is_none_or(|b| b.mode != now.mode) {
        if let Some((_, res)) = modes.iter().find(|(m, _)| Some(*m) == now.mode) {
            head.current_mode(res);
        }
    }
    if before.is_none_or(|b| b.position != now.position) {
        head.position(now.position.x, now.position.y);
    }
    if before.is_none_or(|b| b.transform != now.transform) {
        head.transform(wl_output::Transform::from(now.transform));
    }
    if before.is_none_or(|b| b.scale != now.scale) {
        head.scale(now.scale);
    }
    if before.is_none() && head.version() >= 4 {
        head.adaptive_sync(zwlr_output_head_v1::AdaptiveSyncState::Disabled);
    }
}

/// Attachement d'un client au global : on lui annonce toutes les sorties
/// puis `done`, et on le mémorise pour les mises à jour suivantes.
impl GlobalDispatch<ZwlrOutputManagerV1, (), Waystep> for Waystep {
    /// Invisible aux applications isolées (voir [`crate::state::trusted`]).
    fn can_view(client: smithay::reexports::wayland_server::Client, _: &()) -> bool {
        crate::state::trusted(&client)
    }

    fn bind(
        state: &mut Waystep,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrOutputManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        let manager = data_init.init(resource, ());
        let outputs: Vec<Output> = state.space.outputs().cloned().collect();
        let heads = outputs
            .iter()
            .filter_map(|o| state.announce_head(&manager, o))
            .collect();
        manager.done(state.output_management.serial);
        state
            .output_management
            .managers
            .push(Manager { manager, heads });
    }
}

/// Requêtes sur le gestionnaire : créer une configuration (portant le
/// sérial que le client a vu), ou cesser de recevoir les mises à jour.
impl Dispatch<ZwlrOutputManagerV1, (), Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                data_init.init(
                    id,
                    Arc::new(Mutex::new(PendingConfig {
                        serial,
                        heads: Vec::new(),
                        used: false,
                    })),
                );
            }
            zwlr_output_manager_v1::Request::Stop => {
                state
                    .output_management
                    .managers
                    .retain(|m| m.manager != *manager);
                manager.finished();
            }
            _ => {}
        }
    }

    /// Objet détruit (client parti) : on l'oublie.
    fn destroyed(
        state: &mut Waystep,
        _: smithay::reexports::wayland_server::backend::ClientId,
        manager: &ZwlrOutputManagerV1,
        _: &(),
    ) {
        state
            .output_management
            .managers
            .retain(|m| m.manager != *manager);
    }
}

impl Dispatch<ZwlrOutputHeadV1, Output, Waystep> for Waystep {
    fn request(
        _: &mut Waystep,
        _: &Client,
        _: &ZwlrOutputHeadV1,
        _: zwlr_output_head_v1::Request,
        _: &Output,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
        // Seule requête : release (destructeur).
    }
}

/// Les objets mode n'ont pas de requête utile (seulement `release`).
impl Dispatch<ZwlrOutputModeV1, (Output, Mode), Waystep> for Waystep {
    fn request(
        _: &mut Waystep,
        _: &Client,
        _: &ZwlrOutputModeV1,
        _: zwlr_output_mode_v1::Request,
        _: &(Output, Mode),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
    }
}

/// Construction d'une configuration : le client active (`enable_head`) ou
/// désactive (`disable_head`) chaque tête, puis demande `test` ou `apply`.
impl Dispatch<ZwlrOutputConfigurationV1, ConfigData, Waystep> for Waystep {
    fn request(
        state: &mut Waystep,
        _: &Client,
        config: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &ConfigData,
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Waystep>,
    ) {
        use zwlr_output_configuration_v1::Request;
        match request {
            // Activation d'une tête : on crée l'objet « tête de
            // configuration » qui recevra ses réglages, avec l'indice de son
            // entrée dans `heads`. Le protocole exige de créer l'objet `id`
            // même en cas de refus, d'où l'indice `usize::MAX` (« aucune »).
            Request::EnableHead { id, head } => {
                let output = head.data::<Output>().cloned();
                let mut pending = data.lock().unwrap();
                let Some(output) = output else {
                    // Tête inconnue : l'objet est créé mais ne règle rien.
                    drop(pending);
                    data_init.init(id, (data.clone(), usize::MAX));
                    return;
                };
                if pending.heads.iter().any(|(o, _)| *o == output) {
                    drop(pending);
                    data_init.init(id, (data.clone(), usize::MAX));
                    config.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                        "sortie déjà configurée",
                    );
                    return;
                }
                pending.heads.push((output, Some(HeadConfig::default())));
                let index = pending.heads.len() - 1;
                drop(pending);
                data_init.init(id, (data.clone(), index));
            }
            // Désactivation : notée (`None`), puis refusée par `run_config`.
            Request::DisableHead { head } => {
                let Some(output) = head.data::<Output>().cloned() else {
                    return;
                };
                let mut pending = data.lock().unwrap();
                if pending.heads.iter().any(|(o, _)| *o == output) {
                    config.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                        "sortie déjà configurée",
                    );
                    return;
                }
                pending.heads.push((output, None));
            }
            Request::Apply => state.run_config(config, data, true),
            Request::Test => state.run_config(config, data, false),
            _ => {}
        }
    }
}

/// Réglages d'une tête activée. Chaque réglage ne peut être donné qu'une
/// fois (erreur `AlreadySet` sinon) ; les valeurs manifestement invalides
/// sont refusées par une erreur de protocole. Les contrôles plus fins
/// (mode accepté par l'écran, plage d'échelle) ont lieu dans `run_config`.
impl Dispatch<ZwlrOutputConfigurationHeadV1, ConfigHeadData, Waystep> for Waystep {
    fn request(
        _: &mut Waystep,
        _: &Client,
        res: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        (data, index): &ConfigHeadData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Waystep>,
    ) {
        use zwlr_output_configuration_head_v1::{Error, Request};
        let mut pending = data.lock().unwrap();
        // Indice invalide (tête refusée) ou tête désactivée : rien à régler.
        let Some((_, Some(conf))) = pending.heads.get_mut(*index) else {
            return;
        };
        // Petite fermeture locale pour l'erreur « réglage déjà donné »,
        // commune à toutes les branches.
        let already = |res: &ZwlrOutputConfigurationHeadV1| {
            res.post_error(Error::AlreadySet, "réglage déjà donné");
        };
        match request {
            Request::SetMode { mode } => {
                if conf.mode.is_some() || conf.custom_mode.is_some() {
                    return already(res);
                }
                match mode.data::<(Output, Mode)>() {
                    Some((_, m)) => conf.mode = Some(*m),
                    None => res.post_error(Error::InvalidMode, "mode inconnu"),
                }
            }
            Request::SetCustomMode {
                width,
                height,
                refresh,
            } => {
                if conf.mode.is_some() || conf.custom_mode.is_some() {
                    return already(res);
                }
                if width <= 0 || height <= 0 || refresh < 0 {
                    return res.post_error(Error::InvalidCustomMode, "mode invalide");
                }
                conf.custom_mode = Some((width, height, refresh));
            }
            Request::SetPosition { x, y } => {
                if conf.position.is_some() {
                    return already(res);
                }
                conf.position = Some((x, y).into());
            }
            Request::SetTransform { transform } => {
                if conf.transform.is_some() {
                    return already(res);
                }
                // `WEnum` : valeur d'énumération venue du client, connue
                // (`Value`) ou non (`Unknown`, client plus récent ou fautif).
                match transform {
                    WEnum::Value(t) => conf.transform = Some(t.into()),
                    WEnum::Unknown(_) => {
                        res.post_error(Error::InvalidTransform, "rotation inconnue")
                    }
                }
            }
            Request::SetScale { scale } => {
                if conf.scale.is_some() {
                    return already(res);
                }
                if scale <= 0.0 {
                    return res.post_error(Error::InvalidScale, "échelle invalide");
                }
                conf.scale = Some(scale);
            }
            _ => {}
        }
    }
}
