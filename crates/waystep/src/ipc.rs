// SPDX-License-Identifier: GPL-3.0-or-later
//! Canal de commande local et rechargement de la configuration à chaud.
//!
//! Un socket Unix `$XDG_RUNTIME_DIR/waystep-<affichage>.sock` (exporté dans
//! `WAYSTEP_SOCKET`) accepte une commande par ligne :
//! `reload`, `config-path`, `version`. La réponse tient sur une ligne :
//! `ok …` ou `erreur …`. En ligne de commande : `waystep msg reload`.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    time::Duration,
};

use smithay::{
    input::keyboard::XkbConfig,
    output::Scale,
    reexports::calloop::{generic::Generic, EventLoop, Interest, Mode as CMode, PostAction},
    utils::SERIAL_COUNTER,
};
use waystep_config::Config;

use crate::{workspace::Workspace, CalloopData, Waystep};

pub fn socket_path(display: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(Path::new(&dir).join(format!("waystep-{display}.sock")))
}

/// Ouvre le socket de commande et l'ajoute à la boucle d'événements.
pub fn listen(event_loop: &mut EventLoop<'static, CalloopData>, state: &mut Waystep) {
    let display = state.socket_name.to_string_lossy().into_owned();
    let Some(path) = socket_path(&display) else {
        return;
    };
    // Un socket laissé par une session précédente qui a planté.
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(err) => {
            tracing::warn!(%err, path = %path.display(), "canal de commande indisponible");
            return;
        }
    };
    // Réservé à l'utilisateur, quels que soient l'umask et le dossier.
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let _ = listener.set_nonblocking(true);
    std::env::set_var("WAYSTEP_SOCKET", &path);
    state.ipc_path = Some(path.clone());
    let inserted = event_loop.handle().insert_source(
        Generic::new(listener, Interest::READ, CMode::Level),
        |_, listener, state| {
            while let Ok((stream, _)) = listener.accept() {
                state.watch_connection(stream);
            }
            Ok(PostAction::Continue)
        },
    );
    if let Err(err) = inserted {
        tracing::warn!(%err, "canal de commande");
    } else {
        tracing::info!(path = %path.display(), "canal de commande");
    }
}

/// Client : envoie une commande à l'instance en cours et affiche la réponse.
pub fn send(command: &str) -> Result<String, String> {
    let path = std::env::var_os("WAYSTEP_SOCKET")
        .map(PathBuf::from)
        .or_else(|| {
            let display = std::env::var("WAYLAND_DISPLAY").ok()?;
            socket_path(&display)
        })
        .ok_or("WAYSTEP_SOCKET et WAYLAND_DISPLAY absents : Waystep tourne-t-il ?")?;
    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("connexion à {} impossible : {e}", path.display()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    writeln!(stream, "{command}").map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    Ok(reply.trim_end().to_owned())
}

impl Waystep {
    /// Nouvelle connexion : surveillée sans bloquer la boucle ; la commande
    /// est lue au fil des réveils, et le pair abandonné s'il traîne.
    fn watch_connection(&mut self, stream: UnixStream) {
        if stream.set_nonblocking(true).is_err() {
            return;
        }
        let deadline = std::time::Instant::now() + COMMAND_TIMEOUT;
        let mut buf = Vec::new();
        let inserted = self.loop_handle.insert_source(
            Generic::new(stream, Interest::READ, CMode::Level),
            move |_, stream, state| {
                // SAFETY : le flux n'est pas fermé ici, seulement lu.
                let stream = unsafe { stream.get_mut() };
                if std::time::Instant::now() > deadline {
                    return Ok(PostAction::Remove);
                }
                match read_available(stream, &mut buf) {
                    Ok(None) => Ok(PostAction::Continue),
                    Ok(Some(line)) => {
                        state.serve(stream, &line);
                        crate::udev::wake(state);
                        Ok(PostAction::Remove)
                    }
                    Err(()) => Ok(PostAction::Remove),
                }
            },
        );
        match inserted {
            // Pair muet : la source est retirée à l'échéance.
            Ok(token) => {
                let handle = self.loop_handle.clone();
                let _ = self.loop_handle.insert_source(
                    smithay::reexports::calloop::timer::Timer::from_duration(COMMAND_TIMEOUT),
                    move |_, _, _| {
                        handle.remove(token);
                        smithay::reexports::calloop::timer::TimeoutAction::Drop
                    },
                );
            }
            Err(err) => tracing::warn!(%err, "connexion au canal de commande"),
        }
    }

    fn serve(&mut self, stream: &mut UnixStream, line: &str) {
        let reply = match line.trim() {
            "reload" => match self.reload_config() {
                Ok(()) => "ok configuration rechargée".to_owned(),
                Err(e) => format!("erreur {e}"),
            },
            "config-path" => match self.config_path() {
                Some(p) => format!("ok {}", p.display()),
                None => "erreur aucun chemin de configuration".to_owned(),
            },
            "version" => format!("ok {}", env!("CARGO_PKG_VERSION")),
            other => format!("erreur commande inconnue « {other} »"),
        };
        let _ = writeln!(stream, "{reply}");
    }

    /// Fichier de configuration en usage (celui de `--config`, sinon le
    /// fichier utilisateur).
    pub fn config_path(&self) -> Option<PathBuf> {
        self.config_file.clone().or_else(Config::user_path)
    }

    /// Change de thème sur-le-champ : tout ce qui est dessiné avec est
    /// redessiné (dock, dock-apps, appicons, rangées, cadres de toutes les
    /// fenêtres, y compris sur les autres bureaux, miniaturisées ou cachées).
    pub fn set_theme(&mut self, theme: waystep_render::Theme) {
        self.theme = theme;
        for tile in &mut self.dock {
            tile.cache = None;
        }
        self.empty_tile = None;
        for m in &mut self.miniaturized {
            m.cache = None;
        }
        for a in &mut self.app_icons {
            a.cache = None;
        }
        self.row_cache.clear();
        if let Some(s) = self.switcher.as_mut() {
            s.cache = None;
        }
        if let Some(b) = self.hover.balloon.as_mut() {
            b.cache = None;
        }
        let windows = self
            .space
            .elements()
            .chain(
                self.workspaces
                    .iter()
                    .flat_map(|ws| ws.windows.iter().map(|(w, _)| w)),
            )
            .chain(self.miniaturized.iter().map(|m| &m.window))
            .chain(self.hidden.iter().map(|h| &h.window));
        for window in windows {
            let mut data = crate::shell::window_data(window).borrow_mut();
            data.title_cache.clear();
            data.resize_cache.clear();
        }
        for m in &mut self.menus {
            m.cache = None;
        }
        crate::udev::wake(self);
    }

    /// Relit la configuration et applique ce qui peut l'être sans redémarrer.
    /// En cas d'erreur, l'ancienne configuration est gardée.
    pub fn reload_config(&mut self) -> Result<(), String> {
        let config = match self.config_path() {
            Some(p) if p.exists() => Config::load_from(&p),
            _ => Ok(Config::default()),
        }
        .map_err(|e| e.to_string())?;

        // Clavier : disposition et répétition.
        if config.keyboard != self.config.keyboard {
            if let Some(keyboard) = self.seat.get_keyboard() {
                let kb = &config.keyboard;
                let xkb = XkbConfig {
                    rules: "",
                    model: "",
                    layout: &kb.layout,
                    variant: &kb.variant,
                    options: kb.options.clone(),
                };
                keyboard
                    .set_xkb_config(self, xkb)
                    .map_err(|e| format!("disposition clavier refusée : {e:?}"))?;
                keyboard.change_repeat_info(kb.repeat_rate, kb.repeat_delay);
            }
        }
        self.binds = crate::binds::compile(&config.binds);

        // Dock : lanceurs de state.kdl (qui prime), sinon de la configuration ;
        // les nouvelles dock-apps démarreront à la prochaine session.
        let state = self
            .state_path
            .as_deref()
            .and_then(|p| waystep_config::State::load(p).ok())
            .unwrap_or_default();
        let launchers = state.launchers(&config).to_vec();
        if launchers != self.launchers() {
            self.dock = Waystep::build_dock(&launchers);
        }
        self.dockapp_commands = state.dockapps(&config).to_vec();
        if config.icon_theme != self.config.icon_theme {
            self.icons = waystep_render::icon::IconFinder::new(config.icon_theme.as_deref());
            for tile in &mut self.dock {
                tile.cache = None;
            }
        }

        self.apply_workspace_names(&config.workspaces);

        // Écrans configurés.
        let outputs: Vec<_> = self.space.outputs().cloned().collect();
        for output in outputs {
            let Some(conf) = config.output(&output.name()).cloned() else {
                continue;
            };
            if let Some(m) = conf.mode {
                let refresh = output.current_mode().map_or(60_000, |c| c.refresh);
                let mode = smithay::output::Mode {
                    size: (m.width, m.height).into(),
                    refresh: if m.refresh_mhz > 0 {
                        m.refresh_mhz
                    } else {
                        refresh
                    },
                };
                let same_size = output.current_mode().is_some_and(|c| c.size == mode.size);
                if !same_size && !self.set_output_mode(&output, mode, false) {
                    tracing::warn!(output = output.name(), ?m, "mode configuré refusé");
                }
            }
            if let Some(t) = conf.transform {
                crate::outputs::set_user_transform(&output, crate::outputs::from_config(t));
            }
            if let Some(s) = conf.scale {
                output.change_current_state(None, None, Some(Scale::Fractional(s)), None);
            }
            if let Some((x, y)) = conf.position {
                output.change_current_state(None, None, None, Some((x, y).into()));
                self.space.map_output(&output, (x, y));
            }
        }

        if config.theme != self.config.theme {
            if let Some(theme) = waystep_render::Theme::built_in(&config.theme) {
                self.set_theme(theme);
            }
        }

        let language_changed = config.language != self.config.language;
        self.config = config;
        crate::i18n::apply(&self.config);
        if language_changed {
            // Textes dessinés (Clip, menus) à refaire dans la nouvelle langue.
            for tile in &mut self.dock {
                tile.cache = None;
            }
        }
        self.close_menus();
        self.full_redraw = self.full_redraw.max(2);
        self.output_management_refresh();
        tracing::info!("configuration rechargée");
        Ok(())
    }

    /// Renomme les bureaux ; en ajoute ou en retire (les fenêtres d'un bureau
    /// retiré passent sur le dernier bureau restant).
    fn apply_workspace_names(&mut self, names: &[String]) {
        let names: Vec<String> = if names.is_empty() {
            vec!["1".into()]
        } else {
            names.to_vec()
        };
        while self.workspaces.len() < names.len() {
            self.workspaces.push(Workspace::new(String::new()));
        }
        if self.workspaces.len() > names.len() {
            let last = names.len() - 1;
            if self.current_workspace > last {
                self.switch_workspace(last);
            }
            let removed: Vec<Workspace> = self.workspaces.drain(names.len()..).collect();
            for ws in removed {
                if last == self.current_workspace {
                    for (w, loc) in ws.windows {
                        self.space.map_element(w, loc, false);
                    }
                } else {
                    self.workspaces[last].windows.extend(ws.windows);
                }
            }
            let top = self.space.elements().next_back().cloned();
            if self.focused_window().is_none() {
                self.focus_window(top.as_ref(), SERIAL_COUNTER.next_serial());
            }
        }
        for (ws, name) in self.workspaces.iter_mut().zip(names) {
            ws.name = name;
        }
        for tile in &mut self.dock {
            if tile.clip {
                tile.cache = None;
            }
        }
    }
}

/// Délai laissé à un pair pour envoyer sa commande.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
/// Taille maximale d'une commande.
const COMMAND_MAX: usize = 4096;

/// Ajoute à `buf` ce qui est lisible sans attendre. Rend la commande dès
/// qu'une ligne est complète (ou la connexion fermée), `Err` si le pair
/// est à abandonner (erreur, trop long).
fn read_available(stream: &mut UnixStream, buf: &mut Vec<u8>) -> Result<Option<String>, ()> {
    use std::io::Read;
    let mut chunk = [0u8; 512];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > COMMAND_MAX {
                    return Err(());
                }
                if buf.contains(&b'\n') {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(()),
        }
    }
    let end = buf.iter().position(|&b| b == b'\n').unwrap_or(buf.len());
    String::from_utf8(buf[..end].to_vec())
        .map(Some)
        .map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_then_complete_command() {
        let (mut a, mut b) = UnixStream::pair().unwrap();
        b.set_nonblocking(true).unwrap();
        let mut buf = Vec::new();
        a.write_all(b"rel").unwrap();
        assert_eq!(read_available(&mut b, &mut buf), Ok(None));
        a.write_all(b"oad\nreste").unwrap();
        assert_eq!(read_available(&mut b, &mut buf), Ok(Some("reload".into())));
        let mut buf = Vec::new();
        a.write_all(&vec![b'x'; COMMAND_MAX + 1]).unwrap();
        assert_eq!(read_available(&mut b, &mut buf), Err(()));
    }
}
