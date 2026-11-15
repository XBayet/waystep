// SPDX-License-Identifier: GPL-3.0-or-later
//! Dock-apps natives de Waystep.
//!
//! Réécritures en Rust des dock-apps les plus utiles de Window Maker
//! (<https://www.dockapps.net/>), dessinées en vectoriel pour rester nettes
//! de 1× à 3×. Chaque binaire `waystep-*` de ce crate en lance une.
//!
//! # Place dans l'ensemble
//!
//! Ce fichier est la racine de la bibliothèque (le « crate » `waystep_dockapps`).
//! Il ne contient presque pas de logique : il déclare les modules, réexporte
//! [`Lang`] et fournit [`launch`], la fonction que tous les petits programmes de
//! `src/bin/` appellent. Le travail réel est réparti ainsi :
//!
//! - `sources` lit `/proc` et `/sys` (les mesures brutes du noyau Linux) ;
//! - `monitors`, `sysmon`, `top`, `cpufreq`… transforment ces mesures en
//!   tuiles dessinées ;
//! - `i18n` choisit la langue des libellés ;
//! - le crate `waystep-dockapp` (le SDK) s'occupe de tout ce qui est Wayland :
//!   connexion au compositeur, tampons d'image, scale, clics.
//!
//! Rappel Wayland : le *compositeur* (ici Waystep) affiche les fenêtres et
//! distribue les événements ; chaque dock-app est un *client* séparé, un
//! processus qui lui envoie des images de sa tuile par un protocole dédié
//! (`waystep-dockapp-v1`).
//!
//! # Notions Rust rencontrées ici
//!
//! - `pub mod x;` déclare un module dont le code est dans `src/x.rs` ; `pub`
//!   le rend visible hors du crate (par les binaires, qui sont des crates
//!   distincts), `pub(crate)` le limite à ce crate.
//! - `pub use` réexporte un nom pour qu'on puisse écrire
//!   `waystep_dockapps::Lang` au lieu de `waystep_dockapps::i18n::Lang`.
//! - Génériques et traits dans la signature de [`launch`].
//! - `#[cfg(test)]` : code compilé uniquement pour `cargo test`.

pub mod binclock;
pub mod bubble;
pub mod calc;
pub mod calclock;
pub mod cpufreq;
pub mod fire;
pub mod fishtime;
pub mod fortune;
pub mod gauge;
pub mod globe;
pub mod i18n;
pub mod life;
pub mod mail;
pub mod matrix;
pub mod mixer;
pub mod monitors;
pub mod moon;
pub mod mounts;
pub mod netmon;
pub mod puzzle;
pub mod smpmon;
pub mod sources;
pub mod sun;
pub mod sysmon;
pub mod time;
pub mod timer;
pub mod top;
pub mod tz;
pub mod volumes;
pub mod wave;
pub mod weather;

pub use i18n::Lang;

/// Point d'entrée commun des binaires `waystep-*` : affiche l'aide sur
/// `--help`, sinon construit la dock-app à partir de ses arguments et de la
/// langue, puis la fait tourner jusqu'à ce que Waystep la retire.
///
/// Paramètres :
/// - `name`, `about`, `usage` : textes de l'aide (`--help`) et préfixe des
///   messages d'erreur ;
/// - `build` : fermeture (fonction anonyme, écrite `|args, lang| …` chez
///   l'appelant) qui reçoit les arguments de la ligne de commande et la
///   langue, et renvoie la dock-app prête à tourner. Chaque binaire n'a donc
///   qu'à dire *comment construire* son application ; le reste est commun.
///
/// Notions Rust de la signature :
/// - `<A: waystep_dockapp::DockApp + 'static>` : `launch` est *générique* sur
///   le type `A` de la dock-app ; la contrainte (le *trait* `DockApp`)
///   garantit que `A` sait se dessiner, réagir aux clics, etc. Le compilateur
///   génère une version de `launch` par type concret, sans coût à l'exécution.
///   `'static` signifie que `A` ne contient pas de référence empruntée à
///   durée de vie limitée : elle peut vivre aussi longtemps que le programme.
/// - `&str` : chaîne *empruntée* (lecture seule, sans copie) ; l'appelant en
///   reste propriétaire.
/// - `impl FnOnce(&[String], Lang) -> A` : « n'importe quelle fermeture
///   appelable une seule fois » avec ces paramètres. `FnOnce` suffit car on
///   ne construit l'application qu'une fois.
///
/// En cas d'échec de la connexion Wayland (pas de compositeur, protocole
/// absent), le message est écrit sur la sortie d'erreur et le processus
/// se termine avec le code 1.
pub fn launch<A: waystep_dockapp::DockApp + 'static>(
    name: &str,
    about: &str,
    usage: &str,
    build: impl FnOnce(&[String], Lang) -> A,
) {
    // Étape 1 : récupérer les arguments, sans le nom du programme (`skip(1)`).
    // `std::env::args()` est un itérateur ; `collect()` le matérialise en
    // vecteur (`Vec<String>`, tableau dynamique de chaînes possédées).
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Étape 2 : `--help`/`-h` n'importe où affiche l'aide et quitte sans se
    // connecter au compositeur. `{name}` dans `println!` insère la variable
    // du même nom (macro de formatage).
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{name} : {about}\nUsage : {usage}");
        return;
    }
    // Étape 3 : construire l'application puis la confier au SDK, qui ne rend
    // la main qu'à la fermeture. `run` renvoie un `Result` (succès `Ok` ou
    // erreur `Err`) ; `if let Err(err) = …` ne traite que le cas d'erreur.
    if let Err(err) = waystep_dockapp::run(build(&args, Lang::from_env())) {
        eprintln!("{name} : {err}");
        std::process::exit(1);
    }
}

/// Outils partagés par les tests des différents modules : arborescence
/// `/proc`/`/sys` factice et rendu d'une tuile dans une image en mémoire.
///
/// `#[cfg(test)]` exclut ce module de la bibliothèque normale ; `pub(crate)`
/// le rend accessible aux tests des autres fichiers du crate, mais pas
/// au-delà.
#[cfg(test)]
pub(crate) mod testutil {
    use std::sync::atomic::{AtomicU64, Ordering};

    use waystep_dockapp::{tiny_skia::Pixmap, DockApp};

    use crate::sources::Sys;

    /// Scales testés : entier, fractionnaire, HiDPI.
    pub const SCALES: [f64; 3] = [1.0, 1.5, 2.0];

    /// Compteur de fixtures : deux tests parallèles ne doivent jamais
    /// partager le même dossier, même sous le même nom.
    static FIXTURE_N: AtomicU64 = AtomicU64::new(0);

    /// Arborescence `/proc` et `/sys` factice dans un dossier temporaire.
    ///
    /// `files` associe des chemins relatifs (ex. `proc/stat`) à leur contenu.
    /// Le dossier porte le nom du test et le PID pour que des tests lancés en
    /// parallèle ne se marchent pas dessus ; il est vidé au départ. La valeur
    /// renvoyée, [`Sys`], est la même racine que celle que lisent les
    /// dock-apps : les tests exercent donc le vrai code de lecture.
    /// `unwrap()` arrête le test immédiatement si une écriture échoue.
    pub fn fixture(name: &str, files: &[(&str, &str)]) -> Sys {
        let n = FIXTURE_N.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("waystep-sys-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (path, content) in files {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        Sys::at(root)
    }

    /// Dessine une dock-app dans une tuile de 64 pt au scale donné.
    ///
    /// Reproduit ce que fait le SDK : une image de `64 × scale` pixels de
    /// côté, puis appel à `draw`. `&mut impl DockApp` accepte un emprunt
    /// modifiable de n'importe quel type qui implémente le trait.
    pub fn render(app: &mut impl DockApp, scale: f64) -> Pixmap {
        let px = (64.0 * scale).round() as u32;
        let mut p = Pixmap::new(px, px).unwrap();
        app.draw(&mut p, scale);
        p
    }

    /// Couleur (rouge, vert, bleu) du pixel `(x, y)`, sans l'alpha.
    pub fn rgb(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let c = p.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    }
}
