// SPDX-License-Identifier: GPL-3.0-or-later
//! Canal de commande local et rechargement de la configuration à chaud.
//!
//! Un socket Unix `$XDG_RUNTIME_DIR/waystep-<affichage>.sock` (exporté dans
//! `WAYSTEP_SOCKET`) accepte une commande par ligne :
//! `reload`, `config-path`, `version`. La réponse tient sur une ligne :
//! `ok …` ou `erreur …`. En ligne de commande : `waystep msg reload`.
//!
//! # Place dans l'ensemble
//!
//! Ce fichier a deux côtés :
//!
//! - **serveur**, dans le compositeur : [`listen`] (appelée par `main.rs` au
//!   démarrage) ouvre le socket et l'inscrit dans la boucle d'événements ;
//!   chaque connexion est lue sans bloquer, puis `serve` exécute la commande ;
//! - **client** : [`send`], utilisée par `waystep msg …` et par
//!   `waystep import-wmaker`, se connecte à l'instance en cours et rend sa
//!   réponse. L'application de préférences (`waystep-prefs`) parle le même
//!   protocole avec son propre client (`session.rs`).
//!
//! On y trouve aussi le rechargement de la configuration
//! ([`Waystep::reload_config`]) et le changement de thème
//! ([`Waystep::set_theme`]), qui touchent beaucoup de caches d'autres
//! modules (dock, menus, cadres de fenêtres…).
//!
//! # Protocole
//!
//! Texte, une requête par connexion : le client écrit une ligne terminée
//! par `\n`, le compositeur répond par une ligne commençant par `ok` ou
//! `erreur`, puis ferme. Les commandes sont une liste fermée de mots-clés ;
//! rien n'est interprété ni exécuté au-delà.
//!
//! # Garde-fous de sécurité
//!
//! - **Accès local réservé à l'utilisateur** : le socket vit dans
//!   `XDG_RUNTIME_DIR` (dossier privé de la session) et ses droits sont
//!   forcés à `0600` après sa création.
//! - **Pas d'exécution arbitraire** : seules trois commandes fixes existent ;
//!   tout autre texte reçoit `erreur commande inconnue`.
//! - **Boucle jamais bloquée** : le compositeur est mono-thread. Un client
//!   lent ou malveillant ne doit pas figer l'écran ; les sockets sont donc
//!   non bloquants et lus au fil des réveils de la boucle.
//! - **Délai** : un pair qui n'a pas envoyé sa ligne en [`COMMAND_TIMEOUT`]
//!   est abandonné (une minuterie retire sa source même s'il reste muet).
//! - **Taille bornée** : au-delà de [`COMMAND_MAX`] octets sans fin de
//!   ligne, la connexion est abandonnée (pas de croissance mémoire sans fin).
//! - **Texte valide** : une commande qui n'est pas en UTF-8 est rejetée.
//!
//! # Notions rencontrées
//!
//! - **socket Unix** : canal de communication local entre processus,
//!   représenté par un fichier spécial.
//! - **source `Generic` de calloop** : surveille un descripteur de fichier
//!   et appelle une fermeture quand il est lisible ; la fermeture renvoie
//!   `PostAction::Continue` (garder la source) ou `Remove` (la retirer).
//! - Rust : `Result<T, E>` et `?` pour propager les erreurs, `while let`,
//!   `unsafe` justifié par un commentaire `SAFETY`, fermetures `move`,
//!   macro `env!` (valeur lue à la compilation), tests `#[cfg(test)]`.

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

/// Chemin du socket de commande pour un affichage Wayland donné
/// (`wayland-1` → `$XDG_RUNTIME_DIR/waystep-wayland-1.sock`).
///
/// `None` si `XDG_RUNTIME_DIR` n'est pas défini : on ne crée alors pas de
/// socket plutôt que d'en mettre un dans un dossier moins protégé.
pub fn socket_path(display: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(Path::new(&dir).join(format!("waystep-{display}.sock")))
}

/// Ouvre le socket de commande et l'ajoute à la boucle d'événements.
///
/// Un échec n'est pas fatal : Waystep fonctionne sans canal de commande,
/// on se contente de le journaliser.
pub fn listen(event_loop: &mut EventLoop<'static, CalloopData>, state: &mut Waystep) {
    // Étape 1 : chemin du socket, dérivé du nom de l'affichage Wayland pour
    // que plusieurs instances (TTY et imbriquée) ne se marchent pas dessus.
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
    // Étape 2 : droits d'accès.
    // Réservé à l'utilisateur, quels que soient l'umask et le dossier.
    // Le trait `PermissionsExt` (importé seulement dans ce bloc) ajoute
    // `from_mode` aux permissions : c'est ainsi que Rust expose des
    // fonctions propres à Unix.
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    // Étape 3 : écoute non bloquante, publication du chemin pour les
    // programmes lancés depuis la session, et mémorisation pour supprimer
    // le socket à la sortie (voir `main.rs`).
    let _ = listener.set_nonblocking(true);
    std::env::set_var("WAYSTEP_SOCKET", &path);
    state.ipc_path = Some(path.clone());
    // Étape 4 : inscription dans la boucle. À chaque réveil, on accepte
    // toutes les connexions en attente (`while let` s'arrête au premier
    // `Err`, ici « plus rien en attente ») et on confie chacune à
    // `watch_connection`.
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
///
/// Exécutée dans un processus séparé (`waystep msg …`), pas dans le
/// compositeur : on peut donc bloquer, avec un délai de lecture de 10 s.
/// Le socket est trouvé par `WAYSTEP_SOCKET`, sinon déduit de
/// `WAYLAND_DISPLAY`. Les erreurs sont rendues sous forme de texte
/// lisible ; chaque `?` interrompt la fonction à la première erreur.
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
    // Une ligne envoyée, une ligne lue : c'est tout le protocole.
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
    ///
    /// Deux sources sont inscrites : la lecture du flux (retirée dès que la
    /// commande est servie ou en cas d'erreur) et une minuterie de
    /// [`COMMAND_TIMEOUT`] qui retire la première si le pair ne dit rien.
    /// Retirer la source ferme le flux, puisqu'elle en est propriétaire.
    fn watch_connection(&mut self, stream: UnixStream) {
        if stream.set_nonblocking(true).is_err() {
            return;
        }
        let deadline = std::time::Instant::now() + COMMAND_TIMEOUT;
        // Tampon propre à cette connexion, déplacé (`move`) dans la fermeture :
        // il accumule les morceaux reçus d'un réveil à l'autre.
        let mut buf = Vec::new();
        let inserted = self.loop_handle.insert_source(
            Generic::new(stream, Interest::READ, CMode::Level),
            move |_, stream, state| {
                // SAFETY : le flux n'est pas fermé ici, seulement lu.
                let stream = unsafe { stream.get_mut() };
                // Garde-fou pour un pair qui envoie au compte-gouttes : passé
                // le délai, on abandonne même s'il reste actif.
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
            // Si elle l'a déjà été (commande servie), ce retrait est sans effet.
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

    /// Exécute une commande reçue et écrit la réponse d'une ligne.
    ///
    /// La liste des commandes est fermée : un `match` sur des chaînes
    /// littérales, tout le reste tombe dans `other` et reçoit une erreur.
    /// L'échec d'écriture de la réponse (pair parti) est ignoré.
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
            // `env!` lit la version du paquet au moment de la compilation.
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
    ///
    /// Principe : chaque élément garde une image pré-calculée (`cache`) de
    /// son apparence ; la vider (`None`, `clear()`) force à la recalculer avec
    /// le nouveau thème au prochain rendu. Appelée par le rechargement de la
    /// configuration et depuis `menu.rs`.
    pub fn set_theme(&mut self, theme: waystep_render::Theme) {
        self.theme = theme;
        // Étape 1 : caches des tuiles et éléments du dock, du sélecteur de
        // fenêtres et de la bulle d'aide.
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
        // Étape 2 : cadres de toutes les fenêtres, où qu'elles soient. Les
        // itérateurs `chain` mettent bout à bout les quatre listes sans les
        // copier.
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
        // Étape 3 : menus, puis réveil du rendu.
        for m in &mut self.menus {
            m.cache = None;
        }
        crate::udev::wake(self);
    }

    /// Relit la configuration et applique ce qui peut l'être sans redémarrer.
    /// En cas d'erreur, l'ancienne configuration est gardée.
    ///
    /// Appelée par la commande `reload`. Seule la lecture du fichier et le
    /// réglage du clavier peuvent échouer, et ils ont lieu avant toute autre
    /// modification. Ce qui exige un redémarrage (nouvelles dock-apps,
    /// par exemple) prendra effet à la session suivante.
    pub fn reload_config(&mut self) -> Result<(), String> {
        // Étape 1 : lecture. Fichier absent → configuration par défaut ;
        // fichier invalide → erreur renvoyée au client, rien n'est changé.
        let config = match self.config_path() {
            Some(p) if p.exists() => Config::load_from(&p),
            _ => Ok(Config::default()),
        }
        .map_err(|e| e.to_string())?;

        // Clavier : disposition et répétition.
        // Seulement si la section a changé, pour ne pas réinitialiser l'état
        // du clavier (touches de verrouillage) à chaque rechargement.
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
        // Raccourcis clavier recompilés à partir de la nouvelle configuration.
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
        // Nouveau thème d'icônes : nouvelle recherche d'icônes et tuiles à redessiner.
        if config.icon_theme != self.config.icon_theme {
            self.icons = waystep_render::icon::IconFinder::new(config.icon_theme.as_deref());
            for tile in &mut self.dock {
                tile.cache = None;
            }
        }

        // Bureaux : noms et nombre.
        self.apply_workspace_names(&config.workspaces);

        // Écrans configurés.
        // Pour chaque sortie présente qui a un bloc `output "<nom>"` : mode
        // (seulement si la résolution change ; la fréquence par défaut est
        // celle en cours), rotation, échelle, position.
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

        // Thème : seulement s'il a changé et qu'il est connu.
        if config.theme != self.config.theme {
            if let Some(theme) = waystep_render::Theme::built_in(&config.theme) {
                self.set_theme(theme);
            }
        }

        // Étape finale : la nouvelle configuration remplace l'ancienne,
        // la langue est appliquée, les menus ouverts sont fermés (leur
        // contenu peut avoir changé), deux trames complètes sont demandées
        // au backend imbriqué et les outils d'écrans sont notifiés.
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
    ///
    /// Une liste vide équivaut à un seul bureau nommé « 1 ». Si le bureau
    /// courant disparaît, on bascule d'abord sur le dernier restant ; les
    /// fenêtres déplacées sont alors affichées directement (elles rejoignent
    /// l'espace visible) au lieu d'être rangées.
    fn apply_workspace_names(&mut self, names: &[String]) {
        let names: Vec<String> = if names.is_empty() {
            vec!["1".into()]
        } else {
            names.to_vec()
        };
        // Étape 1 : ajout des bureaux manquants (nommés à l'étape 3).
        while self.workspaces.len() < names.len() {
            self.workspaces.push(Workspace::new(String::new()));
        }
        // Étape 2 : retrait des bureaux en trop. `drain(a..)` retire et rend
        // les éléments à partir de l'indice `a`.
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
        // Étape 3 : noms. `zip` parcourt les deux listes en parallèle ;
        // les noms sont déplacés (pas copiés) dans les bureaux.
        for (ws, name) in self.workspaces.iter_mut().zip(names) {
            ws.name = name;
        }
        // Le Clip affiche le nom du bureau : sa tuile est à redessiner.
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
///
/// Trois issues : `Ok(None)` = ligne incomplète, rappeler au prochain
/// réveil ; `Ok(Some(ligne))` = commande prête (sans le `\n`, et sans ce qui
/// suit) ; `Err(())` = abandon (erreur de lecture, plus de
/// [`COMMAND_MAX`] octets, ou texte qui n'est pas de l'UTF-8).
fn read_available(stream: &mut UnixStream, buf: &mut Vec<u8>) -> Result<Option<String>, ()> {
    use std::io::Read;
    let mut chunk = [0u8; 512];
    // Lecture par morceaux de 512 octets jusqu'à ce que le socket n'ait plus
    // rien (`WouldBlock`), qu'une fin de ligne arrive ou que le pair ferme
    // (`Ok(0)`). `Interrupted` (signal reçu) : on recommence simplement.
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
    // Commande = tout jusqu'au premier `\n` (ou tout le tampon si le pair a
    // fermé sans fin de ligne), convertie en texte UTF-8.
    let end = buf.iter().position(|&b| b == b'\n').unwrap_or(buf.len());
    String::from_utf8(buf[..end].to_vec())
        .map(Some)
        .map_err(|_| ())
}

/// Tests du lecteur de commandes, sur une paire de sockets reliés entre eux
/// (`UnixStream::pair`), sans compositeur.
#[cfg(test)]
mod tests {
    use super::*;

    /// Garantit qu'une commande reçue en deux morceaux est reconstituée,
    /// que ce qui suit la fin de ligne est ignoré, et qu'une commande trop
    /// longue fait abandonner la connexion.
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
