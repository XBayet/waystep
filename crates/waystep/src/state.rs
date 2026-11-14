use std::{collections::HashSet, ffi::OsString, sync::Arc};

use smithay::{
    desktop::{PopupManager, Space, Window},
    input::{Seat, SeatState},
    reexports::{
        calloop::{generic::Generic, EventLoop, Interest, LoopSignal, Mode, PostAction},
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
            Display, DisplayHandle,
        },
    },
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        fractional_scale::FractionalScaleManagerState,
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::xdg::{decoration::XdgDecorationState, XdgShellState},
        shm::ShmState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
    },
};

use smithay::input::keyboard::Keycode;
use waystep_config::Config;

use waystep_render::{TextRenderer, Theme};

use crate::{
    binds::CompiledBind,
    shell::{ClickTarget, DockTile, Miniaturized},
    CalloopData,
};

pub struct Waystep {
    pub start_time: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,

    pub space: Space<Window>,
    pub loop_signal: LoopSignal,

    // Smithay State
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Waystep>,
    pub data_device_state: DataDeviceState,
    pub popups: PopupManager,

    pub seat: Seat<Self>,

    // Waystep
    pub config: Config,
    pub binds: Vec<CompiledBind>,
    pub suppressed_keys: HashSet<Keycode>,
    /// Fenêtres créées qui recevront le focus à leur premier affichage.
    pub pending_focus: Vec<WlSurface>,

    pub theme: Theme,
    pub text: TextRenderer,
    pub icons: waystep_render::icon::IconFinder,
    pub dock: Vec<DockTile>,
    pub miniaturized: Vec<Miniaturized>,
    pub last_click: Option<(std::time::Instant, ClickTarget)>,
    pub dockapps: Vec<crate::dockapp::DockApp>,
    /// Commandes des dock-apps lancées au démarrage (state.kdl, sinon configuration).
    pub dockapp_commands: Vec<Vec<String>>,
    /// Changement de bureau en poussant une fenêtre au bord : direction, minuteur.
    pub edge_switch: Option<(isize, smithay::reexports::calloop::RegistrationToken)>,
    /// Clip replié (icônes masquées).
    pub clip_collapsed: bool,
    /// Applications attirées par le Clip (bureau courant).
    pub clip_attracted: Vec<String>,
    /// Tuile du dock dont le tiroir est ouvert.
    pub open_drawer: Option<usize>,
    /// Icônes rendues des rangées (Clip, tiroirs).
    pub row_cache: crate::rows::RowCache,
    /// Appicons des applications lancées sans tuile.
    pub app_icons: Vec<crate::appicons::AppIcon>,
    /// Fenêtres des applications cachées.
    pub hidden: Vec<crate::appicons::HiddenWindow>,
    /// Focus au survol, coins actifs, bulles.
    pub hover: crate::hover::Hover,
    /// Sélecteur de fenêtres (Alt-Tab) ouvert.
    pub switcher: Option<crate::switcher::Switcher>,
    /// Tuile ou appicon qu'on fait glisser vers le dock.
    pub dock_drag: Option<crate::dock::DockDrag>,
    /// `state.kdl` de la session (à côté de la configuration).
    pub state_path: Option<std::path::PathBuf>,
    /// PID des dock-apps lancées par Waystep → rang dans la configuration.
    pub dockapp_slots: std::collections::HashMap<u32, usize>,
    /// Image de curseur demandée par le client sous le pointeur.
    pub cursor_status: smithay::input::pointer::CursorImageStatus,
    pub cursors: crate::cursor::CursorCache,
    /// Trames à redessiner en entier (backend imbriqué).
    pub full_redraw: u8,
    /// Changement de console virtuelle demandé au clavier (backend TTY).
    pub pending_vt: Option<i32>,
    /// Données du backend TTY (absent en mode imbriqué).
    pub udev: Option<crate::udev::UdevData>,
    pub dmabuf_state: smithay::wayland::dmabuf::DmabufState,
    /// Cache de la tuile vide servant de fond aux dock-apps.
    pub empty_tile: Option<crate::shell::Cached<f64>>,

    pub xdg_decoration_state: XdgDecorationState,
    pub fractional_scale_state: FractionalScaleManagerState,
    pub viewporter_state: ViewporterState,
    pub layer_shell_state: smithay::wayland::shell::wlr_layer::WlrLayerShellState,

    /// Menus ouverts, du menu de départ au sous-menu le plus profond.
    pub menus: Vec<crate::menu::OpenMenu>,
    /// Aperçu de la zone d'ancrage pendant un déplacement de fenêtre.
    pub snap_preview: crate::layout::SnapPreview,
    /// Boutons dont l'appui a été pris par un menu : leur relâchement aussi.
    pub menu_buttons: HashSet<u32>,
    /// Menu en cours de défilement par une flèche : (profondeur, sens).
    pub menu_autoscroll: Option<(usize, i32)>,
    pub menu_autoscroll_timer: bool,
    /// Position du clic qui a ouvert le menu (jusqu'au relâchement).
    pub menu_open_pos: Option<smithay::utils::Point<f64, smithay::utils::Logical>>,
    /// Taille demandée pour la fenêtre hôte (backend winit).
    pub winit_resize: Option<smithay::utils::Size<i32, smithay::utils::Physical>>,
    pub loop_handle: smithay::reexports::calloop::LoopHandle<'static, Waystep>,

    /// Bureaux virtuels ; les fenêtres du bureau courant sont dans `space`.
    pub workspaces: Vec<crate::workspace::Workspace>,
    pub current_workspace: usize,

    // Session
    pub session_lock_state: smithay::wayland::session_lock::SessionLockManagerState,
    pub lock: crate::handlers::Lock,
    pub idle_notifier_state: smithay::wayland::idle_notify::IdleNotifierState<Waystep>,
    pub idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState,
    pub idle_inhibitors: Vec<WlSurface>,
    /// Captures d'écran à faire à la prochaine trame.
    pub screencopies: Vec<crate::screencopy::PendingCopy>,
    /// Fenêtres annoncées aux barres des tâches.
    pub toplevels: crate::toplevels::Toplevels,
    /// Clients de réglage des écrans (wlr-randr, kanshi).
    pub output_management: crate::output_management::OutputManagement,

    // XWayland
    pub xstate: crate::xwayland::XState,
    pub xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState,
    /// Fichier de configuration donné par `--config`.
    pub config_file: Option<std::path::PathBuf>,
    /// Socket du canal de commande (supprimé à la sortie).
    pub ipc_path: Option<std::path::PathBuf>,
    /// Programmes de démarrage pas encore lancés (`Some(commande -c)`).
    pub startup: Option<Option<String>>,
}

impl Waystep {
    /// Lance le terminal (ou la commande `-c`), l'autostart et les dock-apps,
    /// une seule fois.
    pub fn launch_startup_programs(&mut self) {
        let Some(command) = self.startup.take() else {
            return;
        };
        match command {
            Some(command) => {
                crate::spawn(&[command]);
            }
            None => {
                crate::spawn(&self.config.terminal);
                for cmd in &self.config.autostart {
                    crate::spawn(cmd);
                }
                for (slot, cmd) in self.dockapp_commands.clone().iter().enumerate() {
                    if let Some(pid) = crate::spawn_dockapp(cmd) {
                        self.dockapp_slots.insert(pid, slot);
                    }
                }
            }
        }
    }
}

impl Waystep {
    pub fn new(
        event_loop: &mut EventLoop<'static, CalloopData>,
        display: Display<Self>,
        config: Config,
    ) -> Self {
        let start_time = std::time::Instant::now();
        let workspaces = config
            .workspaces
            .iter()
            .cloned()
            .map(crate::workspace::Workspace::new)
            .collect();

        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let popups = PopupManager::default();
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&dh);
        let fractional_scale_state = FractionalScaleManagerState::new::<Self>(&dh);
        let viewporter_state = ViewporterState::new::<Self>(&dh);
        let layer_shell_state =
            smithay::wayland::shell::wlr_layer::WlrLayerShellState::new_with_filter::<Self, _>(
                &dh, trusted,
            );
        let session_lock_state =
            smithay::wayland::session_lock::SessionLockManagerState::new::<Self, _>(&dh, trusted);
        // Les applications isolées ne créent pas de contexte à leur tour.
        smithay::wayland::security_context::SecurityContextState::new::<Self, _>(&dh, trusted);
        let idle_notifier_state =
            smithay::wayland::idle_notify::IdleNotifierState::new(&dh, event_loop.handle());
        let idle_inhibit_state =
            smithay::wayland::idle_inhibit::IdleInhibitManagerState::new::<Self>(&dh);
        crate::dockapp::create_global(&dh);
        crate::screencopy::create_global(&dh);
        let toplevels = crate::toplevels::Toplevels::new(&dh);
        crate::output_management::create_global(&dh);
        let xwayland_shell_state =
            smithay::wayland::xwayland_shell::XWaylandShellState::new::<Self>(&dh);

        // A seat is a group of keyboards, pointer and touch devices.
        // A seat typically has a pointer and maintains a keyboard focus and a pointer focus.
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");

        // Clavier : disposition de la configuration ; si elle est invalide, on
        // retombe sur celle de l'environnement plutôt que de refuser de démarrer.
        let kb = &config.keyboard;
        let xkb = smithay::input::keyboard::XkbConfig {
            layout: &kb.layout,
            variant: &kb.variant,
            options: kb.options.clone(),
            ..Default::default()
        };
        if let Err(err) = seat.add_keyboard(xkb, kb.repeat_delay, kb.repeat_rate) {
            tracing::error!(?err, layout = %kb.layout, variant = %kb.variant,
                "disposition de clavier invalide, disposition par défaut utilisée");
            seat.add_keyboard(Default::default(), kb.repeat_delay, kb.repeat_rate)
                .expect("la disposition de clavier par défaut doit se charger");
        }

        // Notify clients that we have a pointer (mouse)
        // Here we assume that there is always pointer plugged in
        seat.add_pointer();

        // A space represents a two-dimensional plane. Windows and Outputs can be mapped onto it.
        //
        // Windows get a position and stacking order through mapping.
        // Outputs become views of a part of the Space and can be rendered via Space::render_output.
        let space = Space::default();

        let socket_name = Self::init_wayland_listener(display, event_loop);

        // Get the loop signal, used to stop the event loop
        let loop_signal = event_loop.get_signal();

        let dock = Waystep::build_dock(&config.dock);
        let dockapp_commands = config.dockapps.clone();
        let icons = waystep_render::icon::IconFinder::new(config.icon_theme.as_deref());
        let theme = Theme::built_in(&config.theme).unwrap_or_default();

        Self {
            start_time,
            display_handle: dh,

            space,
            loop_signal,
            socket_name,

            compositor_state,
            xdg_shell_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            popups,
            seat,

            binds: crate::binds::compile(&config.binds),
            config,
            suppressed_keys: HashSet::new(),
            pending_focus: Vec::new(),

            theme,
            text: TextRenderer::new(),
            icons,
            dock,
            miniaturized: Vec::new(),
            last_click: None,
            dockapps: Vec::new(),
            dockapp_commands,
            dock_drag: None,
            switcher: None,
            hover: Default::default(),
            app_icons: Vec::new(),
            clip_collapsed: false,
            edge_switch: None,
            clip_attracted: Vec::new(),
            open_drawer: None,
            row_cache: Default::default(),
            hidden: Vec::new(),
            state_path: None,
            dockapp_slots: std::collections::HashMap::new(),
            cursor_status: smithay::input::pointer::CursorImageStatus::default_named(),
            cursors: crate::cursor::CursorCache::default(),
            full_redraw: 0,
            pending_vt: None,
            udev: None,
            dmabuf_state: smithay::wayland::dmabuf::DmabufState::new(),
            empty_tile: None,

            xdg_decoration_state,
            fractional_scale_state,
            viewporter_state,
            layer_shell_state,
            menus: Vec::new(),
            snap_preview: Default::default(),
            workspaces,
            current_workspace: 0,
            session_lock_state,
            lock: Default::default(),
            idle_notifier_state,
            idle_inhibit_state,
            idle_inhibitors: Vec::new(),
            screencopies: Vec::new(),
            toplevels,
            output_management: Default::default(),
            xstate: Default::default(),
            xwayland_shell_state,
            startup: None,
            config_file: None,
            ipc_path: None,
            menu_buttons: HashSet::new(),
            menu_autoscroll: None,
            menu_autoscroll_timer: false,
            menu_open_pos: None,
            winit_resize: None,
            loop_handle: event_loop.handle(),
        }
    }

    fn init_wayland_listener(
        display: Display<Waystep>,
        event_loop: &mut EventLoop<CalloopData>,
    ) -> OsString {
        // Creates a new listening socket, automatically choosing the next available `wayland` socket name.
        let listening_socket = ListeningSocketSource::new_auto().unwrap();

        // Get the name of the listening socket.
        // Clients will connect to this socket.
        let socket_name = listening_socket.socket_name().to_os_string();

        let loop_handle = event_loop.handle();

        loop_handle
            .insert_source(listening_socket, move |client_stream, _, state| {
                // Inside the callback, you should insert the client into the display.
                //
                // You may also associate some data with the client when inserting the client.
                // Client parti entre-temps (ou plus de descripteurs) : on l'ignore.
                if let Err(err) = state
                    .display_handle
                    .insert_client(client_stream, Arc::new(ClientState::default()))
                {
                    tracing::warn!(%err, "client Wayland refusé");
                }
            })
            .expect("Failed to init the wayland event source.");

        // You also need to add the display itself to the event loop, so that client events will be processed by wayland-server.
        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // Safety: we don't drop the display
                    unsafe {
                        if let Err(err) = display.get_mut().dispatch_clients(state) {
                            tracing::warn!(%err, "lecture des requêtes des clients");
                        }
                    }
                    // Une requête de client a pu changer l'affichage.
                    crate::udev::wake(state);
                    Ok(PostAction::Continue)
                },
            )
            .unwrap();

        socket_name
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Contexte de sécurité (`wp-security-context-v1`) des applications
    /// isolées (Flatpak…) : `None` pour un programme de l'utilisateur.
    pub security_context: Option<smithay::wayland::security_context::SecurityContext>,
}

/// Client de confiance : programme non isolé (ni Flatpak ni autre bac à
/// sable déclaré par `wp-security-context-v1`). Seuls ces clients voient les
/// protocoles sensibles : verrouillage, captures d'écran, réglage des écrans,
/// barres layer-shell, barres des tâches, dock-apps.
pub fn trusted(client: &smithay::reexports::wayland_server::Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_none_or(|d| d.security_context.is_none())
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
