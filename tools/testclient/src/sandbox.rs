// SPDX-License-Identifier: GPL-3.0-or-later
//! `globals`: lists the visible globals; `sandbox`: relaunches `globals`
//! behind a `wp-security-context-v1` context, like a sandbox (Flatpak), to
//! check what an isolated application can see.
//!
//! ## Role in the tests
//!
//! The "Isolated applications" section of `scripts/features.sh` compares the
//! two lists: an ordinary client must see the sensitive protocols (lock,
//! screen capture, layer-shell, window management…), an isolated client
//! must see none of them. Waystep indeed filters the advertised globals
//! according to the connection's security context.
//!
//! ## The wp-security-context-v1 protocol
//!
//! A sandbox manager (Flatpak) opens a **listening socket** itself and hands
//! it to the compositor together with metadata (sandbox engine, application
//! identifier). Every connection arriving through that socket is marked as
//! "sandboxed". A second descriptor (`close_fd`) acts as an end signal: when
//! the manager closes it, the compositor stops listening.
//!
//! ## wayland-client without SCTK
//!
//! Unlike `main.rs`, this module uses `wayland-client` alone: so the
//! `Dispatch<Interface, UserData>` trait must be implemented by hand for
//! every object type that can receive events. No event is useful here,
//! hence the empty bodies; these implementations are still required at
//! compile time, because `wayland-client` must know where to deliver every
//! event.

// `AsFd`: trait giving access to a socket's file descriptor, so it can be
// passed to the compositor in a request.
use std::os::fd::AsFd;

use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::wl_registry,
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::wp::security_context::v1::client::{
    wp_security_context_manager_v1::WpSecurityContextManagerV1,
    wp_security_context_v1::WpSecurityContextV1,
};

/// Application state: empty, but `wayland-client` requires a type that
/// receives the events. A struct with no field costs nothing.
struct State;

/// Registry events. `registry_queue_init` manages the list of globals itself
/// (`GlobalListContents`, the data attached to the registry); later
/// announcements are ignored.
///
/// `Dispatch<I, U>` is a generic trait: `I` is the Wayland object's
/// interface, `U` the type of the user data attached to that object when it
/// was created. `Dispatch` can therefore be implemented several times for
/// the same `State`, once per interface.
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// The security context manager sends no event; the implementation is
/// required by the type. `<X as Proxy>::Event` names the associated type
/// `Event` of the `Proxy` trait for interface `X`.
impl Dispatch<WpSecurityContextManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpSecurityContextManagerV1,
        _: <WpSecurityContextManagerV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Same for the context itself, which has no event either.
impl Dispatch<WpSecurityContextV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpSecurityContextV1,
        _: <WpSecurityContextV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// One `global <interface>` line per advertised global.
///
/// The connection follows `WAYLAND_DISPLAY`: Waystep's ordinary socket for
/// the `globals` subcommand, the sandbox socket when `run_sandboxed`
/// relaunches this program. `::<State>` ("turbofish") spells out the
/// generic parameter that the compiler cannot infer.
pub fn print_globals() {
    let conn = Connection::connect_to_env().expect("connexion Wayland");
    let (globals, _queue) = registry_queue_init::<State>(&conn).expect("registre");
    for g in globals.contents().clone_list() {
        println!("global {}", g.interface);
    }
}

/// Creates a security context, relaunches `globals` through it, and returns
/// the exit code of that isolated client.
///
/// `pub` makes the function visible from `main.rs`; without it, it would be
/// private to the module.
pub fn run_sandboxed() {
    // Step 1: ordinary connection and binding of the context manager
    // (exactly version 1). Missing: the compositor does not support the
    // protocol.
    let conn = Connection::connect_to_env().expect("connexion Wayland");
    let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("registre");
    let qh = queue.handle();
    let Ok(manager) = globals.bind::<WpSecurityContextManagerV1, _, _>(&qh, 1..=1, ()) else {
        println!("error no-security-context");
        std::process::exit(3);
    };
    // Step 2: the sandbox's listening socket, unique to this process (pid in
    // the name), in `XDG_RUNTIME_DIR` like Waystep's own socket.
    let dir = std::env::var("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR");
    let path = format!("{dir}/waystep-sandbox-{}.sock", std::process::id());
    let _ = std::fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path).expect("socket du bac à sable");
    // Step 3: hand the socket to the compositor with its metadata, then
    // `commit` to activate the context. The `roundtrip` waits until the
    // compositor has processed these requests before launching the client.
    // Closing `close_write` (once the isolated client is done) closes the
    // context.
    let (close_read, close_write) =
        std::os::unix::net::UnixStream::pair().expect("paire de sockets");
    let context = manager.create_listener(listener.as_fd(), close_read.as_fd(), &qh, ());
    context.set_sandbox_engine("org.waystep.test".into());
    context.set_app_id("org.waystep.Sandboxed".into());
    context.commit();
    queue.roundtrip(&mut State).expect("aller-retour");
    // Step 4: relaunch this same executable as `globals`, connected to the
    // sandbox socket (an absolute path is accepted in `WAYLAND_DISPLAY`).
    // `status()` waits for the child process to finish.
    let exe = std::env::current_exe().expect("exécutable");
    let status = std::process::Command::new(exe)
        .arg("globals")
        .env("WAYLAND_DISPLAY", &path)
        .status()
        .expect("client isolé");
    // Step 5: cleanup. `drop` releases the value right away (here, it closes
    // the descriptor) instead of waiting for the end of the scope;
    // `process::exit` would not run the remaining destructors.
    drop(close_write);
    let _ = std::fs::remove_file(&path);
    std::process::exit(status.code().unwrap_or(1));
}
