// SPDX-License-Identifier: GPL-3.0-or-later
//! `waystep-clock` : horloge ; un clic bascule entre chiffres et aiguilles.
//!
//! # Le motif commun à tous les binaires `waystep-*`
//!
//! Chaque fichier de `src/bin/` devient un exécutable séparé (Cargo les
//! détecte tout seul) ; Waystep lance ces exécutables pour peupler le dock
//! de dock-apps. Tous ont la même forme, détaillée ici une fois :
//!
//! - `use waystep_dockapps::{launch, time::Clock};` importe deux noms de la
//!   bibliothèque du crate (`src/lib.rs`). Le binaire est un crate distinct
//!   qui n'accède qu'aux éléments `pub` de la bibliothèque.
//! - `main` se contente d'appeler `launch(nom, description, usage, build)`.
//!   Les trois chaînes servent à l'aide affichée par `--help` et aux
//!   messages d'erreur. `launch` lit la ligne de commande, détermine la
//!   langue, se connecte au compositeur, et fait tourner la dock-app jusqu'à
//!   ce que Waystep la retire.
//! - `build` est une *fermeture* (fonction anonyme) écrite `|args, lang| …` :
//!   `args` est la liste des arguments (`&[String]`, tranche empruntée),
//!   `lang` la langue détectée. Elle renvoie la dock-app construite ; Rust
//!   déduit les types des paramètres de la signature de `launch`. Un
//!   paramètre inutile s'écrit `_` (ex. `|_, _| …` quand l'application n'a
//!   ni option ni texte traduit).
//!
//! Ainsi, chaque binaire ne contient que ce qui lui est propre : comment
//! transformer ses options en dock-app. Les options sont simples (présence
//! d'un drapeau, comme ici), ou confiées à une fonction `…_from_args` du
//! module concerné quand elles prennent une valeur.
//!
//! Ici, `args.iter().any(|a| a == "--analog")` vaut vrai si l'un des
//! arguments est `--analog` : l'horloge démarre alors en mode aiguilles.

use waystep_dockapps::{launch, time::Clock};

fn main() {
    launch(
        "waystep-clock",
        "horloge ; un clic bascule entre chiffres et aiguilles.",
        "waystep-clock [--analog]",
        |args, lang| Clock::new(args.iter().any(|a| a == "--analog"), lang),
    );
}
