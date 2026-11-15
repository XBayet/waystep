// SPDX-License-Identifier: GPL-3.0-or-later
//! Waystep — compositeur Wayland dans l'esprit de Window Maker.
//!
//! Deux backends : imbriqué (`winit`) et console (`tty`). Le socle dérive de
//! l'exemple `smallvil` et du backend `udev` d'anvil (Smithay, MIT, voir NOTICE).
//!
//! # Rôle de ce fichier
//!
//! C'est le point d'entrée du programme (`fn main`). Il lit la ligne de
//! commande, traite les sous-commandes qui ne lancent pas de session
//! (`waystep msg …`, `waystep import-wmaker`, `--check-config`), charge la
//! configuration, construit l'état du compositeur, choisit un backend, puis
//! lance la boucle d'événements jusqu'à la fin de la session.
//!
//! # Ce qu'est un compositeur Wayland
//!
//! Sous Wayland, le *compositeur* est à la fois le serveur d'affichage et le
//! gestionnaire de fenêtres. Les applications (les *clients*) se connectent à
//! lui par un socket Unix (`$XDG_RUNTIME_DIR/wayland-N`) et lui envoient des
//! *requêtes* définies par des *protocoles* (xdg-shell pour les fenêtres,
//! wl_seat pour le clavier et la souris…). Le compositeur leur renvoie des
//! *événements* (« voici une touche », « redimensionne-toi »), assemble
//! l'image de toutes les fenêtres et l'affiche. Waystep s'appuie sur la
//! bibliothèque Smithay, qui fournit les briques (protocoles, rendu, entrées).
//!
//! # Architecture d'ensemble
//!
//! - **Boucle d'événements calloop.** Tout le compositeur tourne dans un seul
//!   fil d'exécution, autour d'une boucle `calloop::EventLoop`. On y
//!   enregistre des *sources* (le socket d'écoute Wayland, les requêtes des
//!   clients, les entrées clavier et souris, les vblanks de l'écran, des
//!   minuteries, le canal de commande…). Quand une source est prête, la
//!   boucle appelle sa fermeture avec un accès mutable à l'état central.
//!   Pas de verrou ni de concurrence : un seul gestionnaire s'exécute à la fois.
//! - **État central `Waystep`** (`state.rs`). Une seule structure contient
//!   tout : états des protocoles Smithay, `Space` (le plan où sont posées
//!   les fenêtres), seat, configuration, dock, menus, bureaux… La boucle la
//!   passe à chaque gestionnaire (alias [`CalloopData`]). Les autres modules
//!   ajoutent des méthodes à ce type par des blocs `impl Waystep { … }`
//!   répartis dans plusieurs fichiers.
//! - **Backends.** `winit.rs` : mode imbriqué, Waystep s'affiche dans une
//!   fenêtre d'une session existante, rendu cadencé par une minuterie.
//!   `udev.rs` : mode console (TTY), Waystep pilote lui-même l'écran par
//!   DRM/KMS et les périphériques par libinput, au travers d'une session
//!   libseat ; le rendu suit les vblanks de chaque écran.
//!
//! # Les modules
//!
//! - Protocoles : `handlers/` (implémentations des traits Smithay : surfaces,
//!   xdg-shell, layer-shell, seat, presse-papiers, verrouillage, inactivité…),
//!   `dockapp.rs` (protocole `waystep-dockapp-v1`), `screencopy.rs`
//!   (captures), `toplevels.rs` (barres des tâches), `output_management.rs`
//!   (réglage des écrans), `xwayland.rs` (applications X11).
//! - Fenêtres : `shell.rs` (cadres, shade, miniaturisation, cibles de clic),
//!   `layout.rs` (zone utile, placement, maximisation), `workspace.rs`
//!   (bureaux virtuels), `focus.rs` (cible du focus), `edges.rs` (attraction
//!   aux bords), `grabs/` (déplacement et redimensionnement à la souris).
//! - Interface Window Maker : `dock.rs`, `rows.rs` (Clip et tiroirs),
//!   `appicons.rs`, `menu.rs`, `switcher.rs` (Alt-Tab), `hover.rs` (focus au
//!   survol, coins actifs, bulles), `apps.rs` (fichiers `.desktop`).
//! - Entrées et affichage : `input.rs` (clavier, souris), `binds.rs`
//!   (raccourcis), `cursor.rs` (curseur Xcursor), `render.rs` (éléments à
//!   dessiner), `outputs.rs` (rotation, résolution des sorties).
//! - Divers : `ipc.rs` (canal de commande, rechargement à chaud), `i18n.rs`
//!   (langue).
//!
//! Les autres crates du dépôt fournissent la configuration KDL
//! (`waystep_config`), le rendu logiciel des décorations et du texte
//! (`waystep_render`, avec tiny-skia), les traductions, les préférences GTK4
//! et les dock-apps.
//!
//! # Notions Rust rencontrées ici
//!
//! - `mod x;` déclare un module : son code est dans `x.rs` (ou `x/mod.rs`).
//!   Un élément n'est visible hors de son module que s'il est marqué `pub`.
//! - `Result<T, E>` et `Option<T>` remplacent les exceptions et les pointeurs
//!   nuls ; l'opérateur `?` renvoie aussitôt l'erreur (ou `None`) à
//!   l'appelant.
//! - `match` compare une valeur à des motifs ; le compilateur vérifie que
//!   tous les cas sont couverts.
//! - Les fermetures `|x| …` sont des fonctions anonymes ; `move` leur fait
//!   prendre possession des variables capturées.

// Attribut au niveau de la crate : autorise les `if let` dont le motif ne
// ne peut pas échouer, que le compilateur signalerait sinon par un
// avertissement.
#![allow(irrefutable_let_patterns)]

// Déclaration des modules de la crate (un fichier ou dossier chacun).
// Sans `pub`, ils restent privés à la crate du compositeur.
mod appicons;
mod apps;
mod binds;
mod cursor;
mod dock;
mod dockapp;
mod edges;
mod focus;
mod grabs;
mod handlers;
mod hover;
mod i18n;
mod input;
mod ipc;
mod layout;
mod menu;
mod output_management;
mod outputs;
mod render;
mod rows;
mod screencopy;
mod shell;
mod state;
mod switcher;
mod toplevels;
mod udev;
mod winit;
mod workspace;
mod xwayland;

// `use` importe des noms dans la portée ; `pub use` les réexporte, si bien que
// les autres modules écrivent `crate::Waystep` au lieu de `crate::state::Waystep`.
use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
pub use state::Waystep;
use waystep_config::Config;

/// Données de la boucle d'événements : l'état du compositeur lui-même
/// (certains modules de Smithay, comme ext-idle-notify, l'exigent).
///
/// `type` crée un alias : `CalloopData` et `Waystep` sont le même type. Le
/// nom rappelle seulement que c'est ce que reçoit chaque gestionnaire de la
/// boucle calloop.
pub type CalloopData = Waystep;

/// Texte de `--help`. Une constante `&str` est une chaîne figée dans
/// l'exécutable ; le `\` en fin de première ligne supprime le saut de ligne
/// initial.
const USAGE: &str = "\
Usage : waystep [OPTIONS]

Options :
      --backend <winit|tty>  Mode imbriqué (fenêtre) ou plein écran sur une console.
                             Par défaut : winit si une session graphique existe
                             (WAYLAND_DISPLAY ou DISPLAY), tty sinon.
  -c, --command <PROG>   Lance PROG au démarrage à la place du terminal et de l'autostart
      --config <FICHIER> Utilise ce fichier de configuration KDL
      --check-config     Vérifie la configuration et quitte

  waystep msg <commande> Envoie une commande à la session en cours
                         (reload, config-path, version)
  -h, --help             Affiche cette aide
  -V, --version          Affiche la version";

/// Backend choisi : fenêtre dans une session existante (`Winit`) ou écran
/// piloté directement depuis une console (`Tty`).
///
/// `#[derive(…)]` demande au compilateur d'écrire lui-même des
/// implémentations de traits : copie (`Clone`, `Copy`), comparaison
/// (`PartialEq`, `Eq`, nécessaire pour `backend == Backend::Tty`) et
/// affichage de débogage (`Debug`, utilisé par `?backend` dans les journaux).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Backend {
    Winit,
    Tty,
}

/// Options de la ligne de commande, une fois lues. `Option<T>` vaut
/// `None` quand l'option n'a pas été donnée.
struct Cli {
    backend: Option<Backend>,
    command: Option<String>,
    config: Option<std::path::PathBuf>,
    check_config: bool,
}

/// Lit les arguments du programme (hors sous-commandes `msg` et
/// `import-wmaker`, traitées avant dans `main`). `--help` et `--version`
/// affichent leur texte et quittent aussitôt. Une option inconnue ou
/// incomplète donne un `Err` avec le message à afficher.
fn parse_cli() -> Result<Cli, String> {
    // `let mut` : une variable n'est modifiable que si on le déclare.
    // `args` est un itérateur ; `skip(1)` saute le nom du programme et
    // `args.next()` consomme l'argument suivant (valeur d'une option).
    let mut cli = Cli {
        backend: None,
        command: None,
        config: None,
        check_config: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        // `ok_or` transforme un `None` (valeur manquante) en erreur, que `?`
        // renvoie aussitôt à l'appelant.
        match arg.as_str() {
            "-c" | "--command" => {
                cli.command = Some(args.next().ok_or("--command attend un programme")?);
            }
            "--config" => {
                cli.config = Some(args.next().ok_or("--config attend un chemin")?.into());
            }
            "--check-config" => cli.check_config = true,
            "--backend" => {
                cli.backend = Some(match args.next().as_deref() {
                    Some("winit") => Backend::Winit,
                    Some("tty") => Backend::Tty,
                    _ => return Err("--backend attend winit ou tty".into()),
                });
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("waystep {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => return Err(format!("option inconnue : {other}\n\n{USAGE}")),
        }
    }
    Ok(cli)
}

/// Lance une dock-app : un programme livré avec Waystep est cherché d'abord à
/// côté de l'exécutable `waystep` (utile en développement), puis dans le PATH.
///
/// `&[String]` est une *tranche empruntée* : la fonction lit la liste sans en
/// prendre possession, l'appelant la garde. Renvoie le PID, ou `None` si la
/// commande est vide ou ne se lance pas. Appelée au démarrage par
/// `launch_startup_programs` (`state.rs`).
pub fn spawn_dockapp(cmd: &[String]) -> Option<u32> {
    // Chemin local : seulement pour un nom nu (sans `/`), et seulement si un
    // fichier de ce nom existe à côté de l'exécutable. La chaîne
    // `then / flatten / and_then / filter` enchaîne des étapes qui peuvent
    // chacune donner `None` ; le premier `None` arrête tout.
    let (prog, args) = cmd.split_first()?;
    let local = (!prog.contains('/'))
        .then(|| std::env::current_exe().ok())
        .flatten()
        .and_then(|exe| exe.parent().map(|d| d.join(prog)))
        .filter(|p| p.is_file());
    let mut full = vec![local.map_or_else(|| prog.clone(), |p| p.to_string_lossy().into_owned())];
    full.extend(args.iter().cloned());
    spawn(&full)
}

/// Lance une commande (programme puis arguments) sans attendre sa fin.
/// Renvoie le PID du processus lancé.
///
/// Le compositeur ne doit jamais se bloquer : on ne fait pas `wait()` dans
/// la boucle d'événements. Un fil d'exécution séparé attend la fin du
/// processus ; la fermeture `move || …` lui transfère la possession de
/// `child`, qui ne peut plus être utilisé ici ensuite.
pub fn spawn(cmd: &[String]) -> Option<u32> {
    let (prog, args) = cmd.split_first()?;
    match std::process::Command::new(prog).args(args).spawn() {
        // Récolte le processus à sa fin pour ne pas laisser de zombie.
        Ok(mut child) => {
            let pid = child.id();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Some(pid)
        }
        Err(err) => {
            tracing::warn!(%prog, %err, "lancement impossible");
            None
        }
    }
}

const IMPORT_USAGE: &str = "\
usage : waystep import-wmaker [--dry-run] [--config FICHIER] [DOSSIER]

Reprend les réglages de Window Maker (DOSSIER, par défaut ~/GNUstep/Defaults :
WindowMaker, WMRootMenu, WMState) dans waystep.kdl et state.kdl. La
configuration existante est d'abord copiée en waystep.kdl.avant-import.
--dry-run affiche le résultat sans rien écrire.";

/// `waystep import-wmaker` : lit les réglages GNUstep et les écrit dans la
/// configuration de Waystep (et `state.kdl` pour le dock).
///
/// `reload` vaut `true` quand l'import est demandé à la main : une session
/// en cours est alors priée de relire sa configuration par le canal de
/// commande. Au premier lancement (`first_launch_import`), aucune session
/// n'existe encore, d'où `false`. `Result<(), String>` : rien à rendre en
/// cas de succès, un message en cas d'échec.
fn import_wmaker(args: &[String], reload: bool) -> Result<(), String> {
    // Étape 1 : lecture des options. Le motif `d if …` est un *garde* :
    // le premier argument qui ne commence pas par `-` est le dossier.
    use waystep_config::{wmaker, ConfigEditor, State};
    let (mut dry_run, mut config, mut dir) = (false, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" | "-n" => dry_run = true,
            "--config" | "-C" => {
                config = Some(std::path::PathBuf::from(it.next().ok_or(IMPORT_USAGE)?))
            }
            "-h" | "--help" => {
                println!("{IMPORT_USAGE}");
                return Ok(());
            }
            d if !d.starts_with('-') && dir.is_none() => dir = Some(std::path::PathBuf::from(d)),
            _ => return Err(IMPORT_USAGE.into()),
        }
    }
    // Étape 2 : dossier GNUstep (par défaut ~/GNUstep/Defaults) et lecture
    // des réglages Window Maker. `map_err` convertit l'erreur de la
    // bibliothèque en `String` pour que `?` puisse la propager.
    let dir = dir
        .or_else(wmaker::defaults_dir)
        .ok_or("dossier GNUstep introuvable (HOME non défini)")?;
    if !wmaker::present(&dir) {
        return Err(format!(
            "aucun réglage Window Maker dans {} (WindowMaker, WMRootMenu, WMState)",
            dir.display()
        ));
    }
    let import = wmaker::import(&dir).map_err(|e| e.to_string())?;
    // Étape 3 : application aux fichiers de Waystep, en mémoire seulement.
    // `ConfigEditor` modifie le texte KDL existant (en gardant ses
    // commentaires) ; `State` porte `state.kdl` (dock, dock-apps).
    let path = config
        .or_else(Config::user_path)
        .ok_or("chemin de la configuration introuvable")?;
    let mut editor = ConfigEditor::open(&path).map_err(|e| e.to_string())?;
    let state_path = State::path_for(&path);
    let mut state = State::load(&state_path).map_err(|e| e.to_string())?;
    import
        .apply(&mut editor, &mut state)
        .map_err(|e| e.to_string())?;
    // Étape 4 : compte rendu, puis soit affichage (`--dry-run`), soit
    // sauvegarde de l'ancienne configuration et écriture des deux fichiers.
    print!("{}", import.report());
    if dry_run {
        println!("\n--- {} ---\n{}", path.display(), editor.text());
        println!("--- {} ---\n{}", state_path.display(), state.to_kdl());
        return Ok(());
    }
    if path.exists() {
        let backup = path.with_extension("kdl.avant-import");
        std::fs::copy(&path, &backup).map_err(|e| format!("copie de sauvegarde : {e}"))?;
        println!("sauvegarde : {}", backup.display());
    }
    editor.save().map_err(|e| e.to_string())?;
    state.save(&state_path).map_err(|e| e.to_string())?;
    println!(
        "écrit : {}\nécrit : {}",
        path.display(),
        state_path.display()
    );
    // Session en cours : elle relit la configuration.
    if reload && ipc::send("reload").is_ok_and(|r| r.starts_with("ok")) {
        println!("appliqué à la session en cours");
    }
    Ok(())
}

/// Sans configuration Waystep mais avec des réglages Window Maker : import
/// automatique, une seule fois (la configuration écrite l'empêche ensuite).
/// Un échec n'empêche pas le démarrage : il est seulement signalé.
fn first_launch_import() {
    // `let … else` : si le motif ne correspond pas (l'un des deux chemins
    // est inconnu), le bloc `else` doit quitter la fonction.
    use waystep_config::wmaker;
    let (Some(config), Some(dir)) = (Config::user_path(), wmaker::defaults_dir()) else {
        return;
    };
    if config.exists() || !wmaker::present(&dir) {
        return;
    }
    match import_wmaker(&[dir.to_string_lossy().into_owned()], false) {
        Ok(()) => eprintln!(
            "waystep : réglages de Window Maker repris de {}",
            dir.display()
        ),
        Err(err) => eprintln!("waystep : import des réglages Window Maker impossible : {err}"),
    }
}

/// Point d'entrée. Déroulé : sous-commandes sans session, options, journaux,
/// configuration, état `Waystep`, backend, programmes de démarrage, puis
/// boucle d'événements jusqu'à l'arrêt (`loop_signal.stop()`).
///
/// `Box<dyn std::error::Error>` : « n'importe quel type d'erreur », alloué
/// sur le tas. Cela permet d'utiliser `?` sur des erreurs de types
/// différents (calloop, Wayland, winit) dans la même fonction.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Étape 1 : sous-commandes qui ne lancent pas de compositeur.
    // `waystep msg reload` : client du canal de commande.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("msg") {
        let command = args[1..].join(" ");
        if command.is_empty() {
            eprintln!("usage : waystep msg reload|config-path|version");
            std::process::exit(2);
        }
        match ipc::send(&command) {
            Ok(reply) if reply.starts_with("ok") => {
                println!("{}", reply.trim_start_matches("ok").trim_start());
                return Ok(());
            }
            Ok(reply) => {
                eprintln!("{}", reply.trim_start_matches("erreur").trim_start());
                std::process::exit(1);
            }
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }
    // `waystep import-wmaker` : reprise des réglages de Window Maker.
    if args.first().map(String::as_str) == Some("import-wmaker") {
        match import_wmaker(&args[1..], true) {
            Ok(()) => return Ok(()),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }
    // Étape 2 : options du compositeur, puis journaux. `tracing` écrit les
    // messages de journal ; leur niveau se règle par la variable
    // d'environnement `RUST_LOG` (sinon, réglage par défaut).
    let cli = match parse_cli() {
        Ok(cli) => cli,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };

    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }

    // Premier lancement d'un ancien utilisateur de Window Maker : ses
    // réglages sont repris (ses fichiers GNUstep restent intacts).
    if cli.config.is_none() && !cli.check_config {
        first_launch_import();
    }

    // Étape 3 : configuration KDL. Avec `--check-config`, on s'arrête au
    // verdict. Sinon, une configuration invalide ne bloque pas la session :
    // on démarre avec les valeurs par défaut.
    let loaded = match &cli.config {
        Some(path) => Config::load_from(path),
        None => Config::load(),
    };

    if cli.check_config {
        return match loaded {
            Ok(_) => {
                println!("configuration valide");
                Ok(())
            }
            Err(err) => {
                eprintln!("configuration invalide : {err}");
                std::process::exit(1);
            }
        };
    }

    let config = loaded.unwrap_or_else(|err| {
        tracing::error!(%err, "configuration invalide, valeurs par défaut utilisées");
        Config::default()
    });
    i18n::apply(&config);

    // Le socket Wayland est créé dans `XDG_RUNTIME_DIR` (dossier propre à
    // l'utilisateur, fourni par le gestionnaire de session) : sans lui,
    // aucun client ne pourrait se connecter.
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        eprintln!(
            "waystep : XDG_RUNTIME_DIR n'est pas défini (ouvrez une session via logind ou seatd)"
        );
        std::process::exit(1);
    }

    // Étape 4 : boucle d'événements, objet `Display` (le serveur Wayland
    // lui-même, qui tient la liste des clients et de leurs objets) et état
    // central. `'static` est une *durée de vie* : les sources enregistrées
    // dans la boucle ne contiennent pas de référence temporaire et peuvent
    // vivre aussi longtemps que le programme.
    let mut event_loop: EventLoop<'static, CalloopData> = EventLoop::try_new()?;

    let display: Display<Waystep> = Display::new()?;
    let mut data = Waystep::new(&mut event_loop, display, config);

    // Étape 5 : choix et initialisation du backend. Sans `--backend`, la
    // présence de WAYLAND_DISPLAY ou DISPLAY signale une session graphique
    // déjà ouverte : on s'y affiche en fenêtre. Chaque backend crée ses
    // sorties (écrans) et enregistre ses propres sources dans la boucle.
    let backend = cli.backend.unwrap_or_else(|| {
        let nested =
            std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
        if nested {
            Backend::Winit
        } else {
            Backend::Tty
        }
    });
    tracing::info!(?backend, "démarrage");
    match backend {
        Backend::Winit => crate::winit::init_winit(&mut event_loop, &mut data)?,
        Backend::Tty => {
            if let Err(err) = crate::udev::init_udev(&mut event_loop, &mut data) {
                eprintln!("waystep : {err}");
                std::process::exit(1);
            }
        }
    }

    // Étape 6 : état persistant (dock, `state.kdl`), canal de commande, puis
    // XWayland. Les programmes de démarrage attendent qu'XWayland soit prêt
    // (c'est `xwayland.rs` qui les lance alors, au plus tard après 5 s), pour
    // que `DISPLAY` soit défini dans leur environnement ; sans XWayland, ils
    // partent tout de suite.
    data.startup = Some(cli.command.clone());
    data.config_file = cli.config.clone();
    data.load_persisted_state();
    ipc::listen(&mut event_loop, &mut data);
    let xwayland_available = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join("Xwayland").is_file()));
    if data.config.xwayland && xwayland_available {
        crate::xwayland::start(&mut event_loop, &mut data);
    } else {
        if data.config.xwayland {
            tracing::info!("Xwayland introuvable : pas d'applications X11");
        }
        data.launch_startup_programs();
    }

    // Étape 7 : boucle principale. `run` attend qu'une source soit prête,
    // appelle son gestionnaire, puis la fermeture ci-dessous après chaque
    // tour : travaux à faire une fois les événements traités (changement de
    // console, barres des tâches, clients de réglage des écrans, nettoyage
    // de l'espace et des popups en mode TTY). Elle rend la main quand un
    // gestionnaire appelle `loop_signal.stop()`.
    event_loop.run(None, &mut data, move |data| {
        crate::udev::after_dispatch(data);
        data.refresh_toplevels();
        data.output_management_refresh();
        if backend == Backend::Tty {
            data.space.refresh();
            data.popups.cleanup();
        }
        // Les événements destinés aux clients partent sans attendre la trame suivante.
        let _ = data.display_handle.flush_clients();
    })?;

    // Étape 8 : fin de session, le socket du canal de commande est retiré.
    if let Some(path) = data.ipc_path.take() {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}
