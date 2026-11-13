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
    let _ = listener.set_nonblocking(true);
    std::env::set_var("WAYSTEP_SOCKET", &path);
    state.ipc_path = Some(path.clone());
    let inserted = event_loop.handle().insert_source(
        Generic::new(listener, Interest::READ, CMode::Level),
        |_, listener, state| {
            // Quelques connexions par réveil : la boucle reste aux mains de
            // l'affichage même si un programme en ouvre à la chaîne.
            for _ in 0..8 {
                let Ok((stream, _)) = listener.accept() else {
                    break;
                };
                state.serve(stream);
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
    fn serve(&mut self, stream: UnixStream) {
        let Some(line) = read_command(&stream) else {
            return;
        };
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
        let mut stream = stream;
        let _ = writeln!(stream, "{reply}");
    }

    /// Fichier de configuration en usage (celui de `--config`, sinon le
    /// fichier utilisateur).
    pub fn config_path(&self) -> Option<PathBuf> {
        self.config_file.clone().or_else(Config::user_path)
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

        // Dock : lanceurs (les nouvelles dock-apps démarreront à la prochaine session).
        if config.dock != self.config.dock {
            self.dock = Waystep::build_dock(&config.dock);
        }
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
                self.theme = theme;
                for tile in &mut self.dock {
                    tile.cache = None;
                }
                for window in self.space.elements() {
                    let data = crate::shell::window_data(window).borrow_mut();
                    data.title_cache.clear();
                    data.resize_cache.clear();
                }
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

/// Lit une ligne de commande, au plus 4 Kio en 500 ms en tout : un pair lent
/// ou bavard ne peut pas figer le compositeur, qui le sert sur son fil.
fn read_command(stream: &UnixStream) -> Option<String> {
    use std::io::Read;
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    let _ = stream.set_nonblocking(false);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 256];
    let mut reader = stream;
    while !buf.contains(&b'\n') {
        let left = deadline.checked_duration_since(std::time::Instant::now())?;
        stream
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
        if buf.len() > 4096 {
            return None;
        }
    }
    let end = buf.iter().position(|&b| b == b'\n').unwrap_or(buf.len());
    String::from_utf8(buf[..end].to_vec()).ok()
}
