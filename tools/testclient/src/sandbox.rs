// SPDX-License-Identifier: GPL-3.0-or-later
//! `globals` : liste les globales visibles ; `sandbox` : relance `globals`
//! derrière un contexte `wp-security-context-v1`, comme un bac à sable
//! (Flatpak), pour vérifier ce qu'une application isolée voit.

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

struct State;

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

/// Une ligne `global <interface>` par globale annoncée.
pub fn print_globals() {
    let conn = Connection::connect_to_env().expect("connexion Wayland");
    let (globals, _queue) = registry_queue_init::<State>(&conn).expect("registre");
    for g in globals.contents().clone_list() {
        println!("global {}", g.interface);
    }
}

pub fn run_sandboxed() {
    let conn = Connection::connect_to_env().expect("connexion Wayland");
    let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("registre");
    let qh = queue.handle();
    let Ok(manager) = globals.bind::<WpSecurityContextManagerV1, _, _>(&qh, 1..=1, ()) else {
        println!("error no-security-context");
        std::process::exit(3);
    };
    let dir = std::env::var("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR");
    let path = format!("{dir}/waystep-sandbox-{}.sock", std::process::id());
    let _ = std::fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path).expect("socket du bac à sable");
    // Fermer `close_write` (à la fin du client isolé) ferme le contexte.
    let (close_read, close_write) =
        std::os::unix::net::UnixStream::pair().expect("paire de sockets");
    let context = manager.create_listener(listener.as_fd(), close_read.as_fd(), &qh, ());
    context.set_sandbox_engine("org.waystep.test".into());
    context.set_app_id("org.waystep.Sandboxed".into());
    context.commit();
    queue.roundtrip(&mut State).expect("aller-retour");
    let exe = std::env::current_exe().expect("exécutable");
    let status = std::process::Command::new(exe)
        .arg("globals")
        .env("WAYLAND_DISPLAY", &path)
        .status()
        .expect("client isolé");
    drop(close_write);
    let _ = std::fs::remove_file(&path);
    std::process::exit(status.code().unwrap_or(1));
}
