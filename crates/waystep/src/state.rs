//! Central state of the compositor: the [`Waystep`] structure.
//!
//! # Role of this file
//!
//! Waystep runs in a single calloop event loop (see `main.rs`). Every
//! handler of that loop (client request, keyboard or mouse input, screen
//! vblank, timer, command channel) receives a `&mut Waystep`: exclusive,
//! mutable access to the whole structure. So there is no global variable and
//! no lock; the whole compositor state lives here.
//!
//! This file defines the structure, its constructor `Waystep::new` (creation
//! of the Wayland *globals*, the seat, the space, the listening socket) and
//! the data attached to each client (`ClientState`). The rest of the
//! behaviour is spread over the other modules, each of which adds methods to
//! `Waystep` through its own `impl Waystep { … }` block: Rust allows the same
//! type to be implemented in several places of the crate. For example
//! `shell.rs` (windows and dock), `layout.rs` (placement), `workspace.rs`
//! (workspaces), `input.rs` (input), `dock.rs` (`load_persisted_state`),
//! `toplevels.rs` (`refresh_toplevels`).
//!
//! # Content of the structure, in three families
//!
//! - Smithay protocol states (`compositor_state`, `xdg_shell_state`,
//!   `seat_state`…). Smithay implements the protocols; it only asks the
//!   compositor to keep these objects and hand them back through traits
//!   (`CompositorHandler`, `XdgShellHandler`… in `handlers/`).
//! - The *space* (`space`): the two-dimensional plane on which the windows
//!   of the current workspace and the outputs (screens) are placed.
//! - Waystep's own state: configuration, shortcuts, theme, dock, Clip,
//!   appicons, menus, workspaces, TTY backend, XWayland…
//!
//! # Wayland notions
//!
//! - *Global*: an object a compositor advertises to all clients
//!   (`wl_compositor`, `xdg_wm_base`, `wl_seat`…); a client binds to it to
//!   use the matching protocol. Creating a `…State::new::<Self>(&dh)` creates
//!   the global.
//! - *Seat*: a group of input devices belonging to one user (keyboard,
//!   pointer, touch), with a keyboard focus and a pointer focus.
//! - *Surface* (`WlSurface`): an image rectangle that a client fills; a
//!   window is a surface given a role (xdg_toplevel).
//!
//! # Rust notions met here
//!
//! - Generics: `Space<Window>`, `Seat<Self>` are parameterized types;
//!   `new::<Self>` spells out the parameter when the compiler cannot infer
//!   it. `Self` designates the type being implemented (`Waystep`).
//! - `Arc<T>`: a reference-counted shared pointer, usable across threads;
//!   Smithay requires it for client data.
//! - `unsafe`: a block where the programmer guarantees a rule that the
//!   compiler cannot check.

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

/// Effective theme from the configuration: the built-in theme `builtin`,
/// on top of which the Window Maker layer `wm` (a `Name.themed` directory
/// or a `.style` file) is loaded when set.
///
/// One single function for the three paths that apply a theme —
/// startup, configuration reload (`ipc.rs`), menu Thèmes (`menu.rs`) —
/// so that the three agree: the layer always sits over the *current*
/// built-in theme, never over NeXT. An unreadable layer is not an
/// error: the built-in theme is kept (warning in the log), the session
/// stays usable.
pub fn theme_from_config(builtin: &str, wm: Option<&str>) -> Theme {
    let base = Theme::built_in(builtin).unwrap_or_default();
    let Some(path) = wm else {
        return base;
    };
    match waystep_render::wmtheme::load_over(&base, std::path::Path::new(path)) {
        Some(t) => t,
        None => {
            tracing::warn!(path, "unreadable Window Maker theme, built-in theme kept");
            base
        }
    }
}

/// The complete compositor state, passed to every loop handler.
///
/// All fields are `pub`: the many modules that extend `Waystep` access them
/// directly. `Option<…>` fields are `None` when the thing does not exist (no
/// open menu, no TTY backend in nested mode…).
pub struct Waystep {
    /// Startup instant: origin of the timestamps sent to clients.
    pub start_time: std::time::Instant,
    /// Name of the Wayland socket (`wayland-1`…), exported in `WAYLAND_DISPLAY`.
    pub socket_name: OsString,
    /// Handle to the Wayland server: create globals, find a surface's
    /// client, send pending events (`flush_clients`).
    pub display_handle: DisplayHandle,

    /// Windows of the current workspace and outputs, with positions and stacking.
    pub space: Space<Window>,
    /// Allows stopping the event loop ("Quit" action).
    pub loop_signal: LoopSignal,

    // Smithay State
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Waystep>,
    pub data_device_state: DataDeviceState,
    /// Primary selection (select, then paste with the middle button).
    pub primary_selection_state:
        smithay::wayland::selection::primary_selection::PrimarySelectionState,
    pub popups: PopupManager,

    /// The single seat (`seat0`): one keyboard and one pointer.
    pub seat: Seat<Self>,

    // Waystep
    pub config: Config,
    /// Shortcuts from the configuration, already translated into keysyms (`binds.rs`).
    pub binds: Vec<CompiledBind>,
    /// Keys whose press was intercepted (shortcut, menu…): their release must
    /// not reach the client either.
    pub suppressed_keys: HashSet<Keycode>,
    /// Newly created windows that will receive focus when first shown.
    pub pending_focus: Vec<WlSurface>,
    /// Applications of the saved session, waiting for their window to
    /// appear: pid of the launched process, then what to restore for each
    /// of its windows, in order (position, size, workspace, miniaturized).
    /// Consumed as the windows are first displayed (`crate::session`).
    pub pending_restore: Vec<(u32, Vec<waystep_config::session::SessionApp>)>,

    pub theme: Theme,
    pub text: TextRenderer,
    pub icons: waystep_render::icon::IconFinder,
    /// Icons taken from the applications themselves (`emulate-app-icon`):
    /// for the moment, the `_NET_WM_ICON` property of X11 windows, keyed by
    /// the window's class. Consulted by `render.rs` when an application
    /// has no icon elsewhere.
    pub emulated_icons: std::collections::HashMap<String, waystep_render::Pixmap>,
    /// Icons of the menu entries (`menu-icons`), by icon and physical
    /// side; `None` for an icon found nowhere, so that it is not looked up
    /// again at every redraw. Emptied when the icon theme changes.
    pub menu_icons:
        std::collections::HashMap<(waystep_render::MenuIcon, u32), Option<waystep_render::Pixmap>>,
    /// Dock tiles, in order.
    pub dock: Vec<DockTile>,
    /// Wallpapers already decoded and scaled to an output's physical size
    /// (`backdrop` configuration), keyed by image path, width, height and
    /// scale (`render::BackdropKey`); `None` while being decoded, or when
    /// the file could not be read. Cleared when the configuration touches
    /// the backdrops (`invalidate_backdrops`).
    pub backdrops:
        std::collections::HashMap<crate::render::BackdropKey, Option<crate::shell::Cached<()>>>,
    /// Channel through which the decoding threads hand the wallpapers back
    /// (created on first use, `render::decode_backdrop`).
    pub backdrop_tx: Option<
        smithay::reexports::calloop::channel::Sender<(
            crate::render::BackdropKey,
            Option<waystep_render::Pixmap>,
        )>,
    >,
    /// Miniaturized windows (their icon at the bottom of the screen).
    pub miniaturized: Vec<Miniaturized>,
    /// Last click (instant and target), to recognize a double-click.
    pub last_click: Option<(std::time::Instant, ClickTarget)>,
    /// Pipe menus: last results, programs running (`crate::pipemenu`).
    pub pipes: crate::pipemenu::PipeMenus,
    /// Workspace switch being animated (`workspace-animation "slide"`):
    /// start time, and the side the windows come in from (1: right, -1:
    /// left). `None` once the animation is over.
    pub workspace_slide: Option<(std::time::Instant, i32)>,
    /// Connected dock-apps (`waystep-dockapp-v1` protocol or XWayland).
    pub dockapps: Vec<crate::dockapp::DockApp>,
    /// Commands of the dock-apps launched at startup (state.kdl, otherwise configuration).
    pub dockapp_commands: Vec<Vec<String>>,
    /// Text prompt (renaming a workspace, `workspaces_edit.rs`), when open.
    pub prompt: Option<crate::workspaces_edit::Prompt>,
    /// Keyboard move/resize mode (`keymove.rs`), when active.
    pub key_move: Option<crate::keymove::KeyMove>,
    /// Workspace switch by pushing a window against the edge: direction, timer.
    pub edge_switch: Option<(isize, smithay::reexports::calloop::RegistrationToken)>,
    /// Clip collapsed (icons hidden).
    pub clip_collapsed: bool,
    /// Applications attracted by the Clip (current workspace).
    pub clip_attracted: Vec<String>,
    /// Dock tile whose drawer is open.
    pub open_drawer: Option<usize>,
    /// Rendered icons of the rows (Clip, drawers).
    pub row_cache: crate::rows::RowCache,
    /// Appicons of applications launched without a tile.
    pub app_icons: Vec<crate::appicons::AppIcon>,
    /// Windows of hidden applications.
    pub hidden: Vec<crate::appicons::HiddenWindow>,
    /// Focus follows mouse, hot corners, balloons.
    pub hover: crate::hover::Hover,
    /// Open window switcher (Alt-Tab).
    pub switcher: Option<crate::switcher::Switcher>,
    /// Tile or appicon being dragged towards the dock.
    pub dock_drag: Option<crate::dock::DockDrag>,
    /// The session's `state.kdl` (next to the configuration).
    pub state_path: Option<std::path::PathBuf>,
    /// PID of the dock-apps launched by Waystep → index in the configuration.
    pub dockapp_slots: std::collections::HashMap<u32, usize>,
    /// Cursor image requested by the client under the pointer.
    pub cursor_status: smithay::input::pointer::CursorImageStatus,
    /// Cursor images already loaded (TTY backend, `cursor.rs`).
    pub cursors: crate::cursor::CursorCache,
    /// Frames to redraw entirely (nested backend).
    pub full_redraw: u8,
    /// Virtual console switch requested from the keyboard (TTY backend).
    pub pending_vt: Option<i32>,
    /// TTY backend data (absent in nested mode).
    pub udev: Option<crate::udev::UdevData>,
    /// dmabuf protocol: buffers in graphics memory (accelerated clients).
    pub dmabuf_state: smithay::wayland::dmabuf::DmabufState,
    /// Cache of the empty tile used as background for dock-apps.
    pub empty_tile: Option<crate::shell::Cached<f64>>,

    pub xdg_decoration_state: XdgDecorationState,
    pub fractional_scale_state: FractionalScaleManagerState,
    pub viewporter_state: ViewporterState,
    pub layer_shell_state: smithay::wayland::shell::wlr_layer::WlrLayerShellState,

    /// Open menus, from the root menu to the deepest submenu.
    pub menus: Vec<crate::menu::OpenMenu>,
    /// Preview of the snap zone while a window is being moved.
    pub snap_preview: crate::layout::SnapPreview,
    /// Buttons whose press was taken by a menu: their release too.
    pub menu_buttons: HashSet<u32>,
    /// Menu being scrolled by an arrow: (depth, direction).
    pub menu_autoscroll: Option<(usize, i32)>,
    /// Scroll timer already registered in the loop.
    pub menu_autoscroll_timer: bool,
    /// Position of the click that opened the menu (until release).
    pub menu_open_pos: Option<smithay::utils::Point<f64, smithay::utils::Logical>>,
    /// Size requested for the host window (winit backend).
    pub winit_resize: Option<smithay::utils::Size<i32, smithay::utils::Physical>>,
    /// Handle to the event loop: allows adding sources to it (mostly
    /// timers) from any handler.
    pub loop_handle: smithay::reexports::calloop::LoopHandle<'static, Waystep>,

    /// Virtual workspaces; the windows of the current workspace are in `space`.
    pub workspaces: Vec<crate::workspace::Workspace>,
    /// Index in `workspaces` of the displayed workspace.
    pub current_workspace: usize,

    // Session
    pub session_lock_state: smithay::wayland::session_lock::SessionLockManagerState,
    /// Session lock in progress (ext-session-lock).
    pub lock: crate::handlers::Lock,
    pub idle_notifier_state: smithay::wayland::idle_notify::IdleNotifierState<Waystep>,
    pub idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState,
    /// Surfaces that prevent going idle (idle-inhibit).
    pub idle_inhibitors: Vec<WlSurface>,
    /// Screenshots to take at the next frame.
    pub screencopies: Vec<crate::screencopy::PendingCopy>,
    /// Files to write the dock image to at the next frame
    /// (`waystep msg dock-image`).
    pub dock_images: Vec<std::path::PathBuf>,
    /// Windows advertised to taskbars.
    pub toplevels: crate::toplevels::Toplevels,
    /// Screen settings clients (wlr-randr, kanshi).
    pub output_management: crate::output_management::OutputManagement,

    // XWayland
    /// X11 window manager and connection to XWayland, once ready.
    pub xstate: crate::xwayland::XState,
    pub xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState,
    /// Configuration file given by `--config`.
    pub config_file: Option<std::path::PathBuf>,
    /// Command channel socket (removed on exit).
    pub ipc_path: Option<std::path::PathBuf>,
    /// Startup programs not launched yet (`Some(-c command)`). `None` once
    /// launched; `Some(None)`: terminal, autostart and dock-apps;
    /// `Some(Some(cmd))`: only the `-c` command.
    pub startup: Option<Option<String>>,
}

impl Waystep {
    /// Launches the terminal (or the `-c` command), the autostart and the
    /// dock-apps, only once.
    ///
    /// Called by `main.rs` (without XWayland) or by `xwayland.rs` (XWayland
    /// ready, failed, or fallback delay elapsed): several calls are possible,
    /// hence the `take()` that empties `startup` on the first one. The
    /// dock-apps' PIDs are recorded to find their index in the configuration
    /// when they connect.
    ///
    /// `&mut self`: the method borrows the state for writing for the duration
    /// of the call. The `dockapp_commands` list is cloned before the loop,
    /// because it cannot be read through a borrow of `self` while
    /// `self.dockapp_slots` is modified in the same loop.
    pub fn launch_startup_programs(&mut self) {
        let Some(command) = self.startup.take() else {
            return;
        };
        // Saved session (Window Maker's restore), launched with the
        // startup programs so that X11 applications find `DISPLAY`; their
        // windows find their way back through `apply_restore`.
        let restored = self.restore_session();
        match command {
            Some(command) => {
                crate::spawn(&[command]);
            }
            None => {
                // The default terminal only opens on an empty session: a
                // restored session brings its own windows back.
                if restored == 0 && self.config.startup_terminal {
                    let terminal = self.config.terminal_command();
                    if self.config.terminal.first() != terminal.command.first() {
                        tracing::info!(
                            configured = ?self.config.terminal,
                            chosen = ?terminal.command,
                            "terminal chosen among the installed ones"
                        );
                    }
                    crate::spawn(&terminal.command);
                }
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
    /// Builds the initial state: Wayland globals, seat (keyboard and
    /// pointer), empty space, listening socket registered in the loop. The
    /// outputs (screens) are not there yet: the backend, called afterwards by
    /// `main`, creates them.
    ///
    /// `display` is passed *by value*: `new` takes ownership of it and hands
    /// it over to the event loop (`init_wayland_listener`).
    pub fn new(
        event_loop: &mut EventLoop<'static, CalloopData>,
        display: Display<Self>,
        config: Config,
    ) -> Self {
        // Step 1: one workspace per configuration entry. `iter()` walks the
        // list, `cloned()` copies each element, `map` builds a `Workspace`,
        // `collect()` gathers everything into a `Vec`.
        let start_time = std::time::Instant::now();
        let workspaces = config
            .workspaces
            .iter()
            .cloned()
            .map(crate::workspace::Workspace::new)
            .collect();

        // Step 2: create the globals, one per supported protocol. Sensitive
        // protocols (layer-shell, locking…) get the `trusted` filter: a
        // sandboxed client (Flatpak) does not see them.
        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state =
            smithay::wayland::selection::primary_selection::PrimarySelectionState::new::<Self>(&dh);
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
        // Sandboxed applications cannot create a context in turn.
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

        // Keyboard: layout from the configuration; if it is invalid, we fall
        // back to the environment's layout rather than refusing to start.
        let kb = &config.keyboard;
        let xkb = smithay::input::keyboard::XkbConfig {
            layout: &kb.layout,
            variant: &kb.variant,
            options: kb.options.clone(),
            ..Default::default()
        };
        if let Err(err) = seat.add_keyboard(xkb, kb.repeat_delay, kb.repeat_rate) {
            tracing::error!(?err, layout = %kb.layout, variant = %kb.variant,
                "invalid keyboard layout, default layout used");
            seat.add_keyboard(Default::default(), kb.repeat_delay, kb.repeat_rate)
                .expect("the default keyboard layout must load");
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

        // Step 3: Waystep's own state, taken from the configuration. An
        // unknown theme falls back to the default theme (`unwrap_or_default`).
        let dock = Waystep::build_dock(&config.dock);
        let dockapp_commands = config.dockapps.clone();
        let icons = waystep_render::icon::IconFinder::new(config.icon_theme.as_deref());
        let theme = theme_from_config(&config.theme, config.wm_theme.as_deref());

        // Step 4: assembly. `start_time,` is shorthand for
        // `start_time: start_time,`. `binds` is computed before `config` is
        // *moved* into the structure: after that move, the local variable
        // `config` can no longer be used.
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
            primary_selection_state,
            popups,
            seat,

            binds: crate::binds::compile(&config.binds),
            config,
            suppressed_keys: HashSet::new(),
            pending_focus: Vec::new(),
            pending_restore: Vec::new(),

            theme,
            text: TextRenderer::new(),
            icons,
            dock,
            miniaturized: Vec::new(),
            last_click: None,
            pipes: Default::default(),
            workspace_slide: None,
            dockapps: Vec::new(),
            dockapp_commands,
            dock_drag: None,
            switcher: None,
            hover: Default::default(),
            app_icons: Vec::new(),
            clip_collapsed: false,
            edge_switch: None,
            key_move: None,
            prompt: None,
            clip_attracted: Vec::new(),
            open_drawer: None,
            row_cache: Default::default(),
            hidden: Vec::new(),
            state_path: None,
            dockapp_slots: std::collections::HashMap::new(),
            backdrops: std::collections::HashMap::new(),
            backdrop_tx: None,
            emulated_icons: std::collections::HashMap::new(),
            menu_icons: std::collections::HashMap::new(),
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
            dock_images: Vec::new(),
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

    /// Creates the Wayland listening socket and plugs two sources into the
    /// loop: a new client arriving on the socket, and requests arriving from
    /// already connected clients. Returns the socket name.
    ///
    /// Both closures receive `state`, the `&mut Waystep` that the loop passes
    /// to every handler: so they do not need to capture the state themselves.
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
                // Client gone in the meantime (or out of descriptors): ignore it.
                if let Err(err) = state
                    .display_handle
                    .insert_client(client_stream, Arc::new(ClientState::default()))
                {
                    tracing::warn!(%err, "Wayland client refused");
                }
            })
            .expect("Failed to init the wayland event source.");

        // Second source: the `Display`'s file descriptor, watched for reading
        // (`Interest::READ`). `Mode::Level`: the source is called again as
        // long as data remains to be read. `dispatch_clients` reads the
        // requests and calls the `…Handler` traits implemented in `handlers/`.
        // You also need to add the display itself to the event loop, so that client events will be processed by wayland-server.
        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // `get_mut` is marked `unsafe`: the source watches the
                    // `Display`'s descriptor, which must not be destroyed
                    // while it is registered. We only use it.
                    // Safety: we don't drop the display
                    unsafe {
                        if let Err(err) = display.get_mut().dispatch_clients(state) {
                            tracing::warn!(%err, "reading client requests");
                        }
                    }
                    // A client request may have changed the display.
                    crate::udev::wake(state);
                    Ok(PostAction::Continue)
                },
            )
            .unwrap();

        socket_name
    }
}

/// Data that Waystep attaches to each Wayland client when it connects.
/// Smithay finds it again through `client.get_data::<ClientState>()`.
/// `#[derive(Default)]` provides `ClientState::default()` (everything empty).
#[derive(Default)]
pub struct ClientState {
    /// Per-client state of the `wl_compositor` protocol, required by Smithay.
    pub compositor_state: CompositorClientState,
    /// Security context (`wp-security-context-v1`) of sandboxed applications
    /// (Flatpak…): `None` for a regular user program.
    pub security_context: Option<smithay::wayland::security_context::SecurityContext>,
}

/// Trusted client: a non-sandboxed program (neither Flatpak nor another
/// sandbox declared through `wp-security-context-v1`). Only these clients see
/// the sensitive protocols: locking, screenshots, screen settings,
/// layer-shell bars, taskbars, dock-apps.
pub fn trusted(client: &smithay::reexports::wayland_server::Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_none_or(|d| d.security_context.is_none())
}

/// Largest amount of events (bytes) kept for a client that does not read
/// its socket, beyond what the kernel's socket buffer holds.
///
/// wayland-server's default is 4 KiB: past that, the client is
/// disconnected ("Lost connection to Wayland compositor"). A client
/// blocked for a few seconds — LibreOffice reading its profile from a
/// slow disk, an application stopped in a debugger — misses pointer
/// motion and frame events and was cut off that way in the live run
/// (Calc, Snapshot, Electron). The buffer grows on demand up to this
/// size, so a client that keeps up costs nothing more. libwayland
/// compositors raise the same limit (`wl_display_set_default_max_buffer_size`).
pub const CLIENT_BUFFER_SIZE: usize = 1 << 20;

/// `impl Trait for Type`: `ClientState` fulfils the `ClientData` contract of
/// wayland-server, which notifies it of the client's connection and
/// disconnection.
impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}

    /// Logs why a client went away. A protocol error (the client broke
    /// the protocol, Waystep cut it off) is a warning; a closed connection
    /// is either the client quitting or, when its event buffer overflowed
    /// (see [`CLIENT_BUFFER_SIZE`]), the server dropping it — wayland-server
    /// gives the same reason for both.
    fn disconnected(&self, client_id: ClientId, reason: DisconnectReason) {
        match reason {
            DisconnectReason::ProtocolError(err) => tracing::warn!(
                ?client_id,
                object = %format!("{}@{}", err.object_interface, err.object_id),
                code = err.code,
                message = %err.message,
                "client disconnected: protocol error"
            ),
            DisconnectReason::ConnectionClosed => {
                tracing::debug!(?client_id, "client disconnected")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::wayland_server::Display;
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    /// Sends `syncs` `wl_display.sync` requests from a raw client that
    /// never reads its socket, and returns whether the server still knows
    /// the client afterwards. Each request makes the server queue two
    /// events (`wl_callback.done`, `wl_display.delete_id`, 24 bytes).
    fn survives_flood(max_buffer: Option<usize>, syncs: u32) -> bool {
        let mut display: Display<()> = Display::new().unwrap();
        if let Some(size) = max_buffer {
            display.handle().set_default_max_buffer_size(size);
        }
        let (server_side, mut client) = UnixStream::pair().unwrap();
        let id = display
            .handle()
            .insert_client(server_side, Arc::new(ClientState::default()))
            .unwrap()
            .id();
        client.set_nonblocking(true).unwrap();
        // Wire format of `wl_display@1.sync(new_id)`: object id, then
        // (size << 16 | opcode), then the argument; native byte order.
        let mut sent = 0;
        while sent < syncs {
            let mut chunk = Vec::new();
            for i in sent..(sent + 256).min(syncs) {
                // Opcode 0 (`sync`) in the low 16 bits.
                for word in [1u32, 12 << 16, 2 + i] {
                    chunk.extend_from_slice(&word.to_ne_bytes());
                }
            }
            if client.write_all(&chunk).is_err() {
                // The server closed the connection.
                break;
            }
            sent += (chunk.len() / 12) as u32;
            display.dispatch_clients(&mut ()).ok();
            display.flush_clients().ok();
        }
        display.dispatch_clients(&mut ()).ok();
        display.flush_clients().ok();
        display
            .handle()
            .backend_handle()
            .get_client_data(id)
            .is_ok()
    }

    /// A client that stops reading its socket while ~480 KB of events pile
    /// up (more than the kernel's socket buffer) is cut off with
    /// wayland-server's default 4 KiB buffer, and kept with
    /// `CLIENT_BUFFER_SIZE` — the disconnections of the live run.
    #[test]
    fn a_stalled_client_is_kept() {
        assert!(!survives_flood(None, 20_000), "the default buffer drops it");
        assert!(survives_flood(Some(CLIENT_BUFFER_SIZE), 20_000));
    }
}
