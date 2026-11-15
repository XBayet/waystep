// SPDX-License-Identifier: GPL-3.0-or-later
//! Données et actions de l'outil de préférences, sans interface graphique :
//! dispositions clavier, locales, imprimantes, écrans, rechargement de
//! Waystep. Utilisées par l'interface GTK et par la ligne de commande.
//!
//! Ce fichier est la racine de la *bibliothèque* du crate `waystep-prefs`.
//! Le crate contient aussi un exécutable (`main.rs`) : en Rust, un même
//! paquet peut fournir une bibliothèque (`lib.rs`) et un binaire
//! (`main.rs`). Le binaire utilise la bibliothèque comme n'importe quel
//! autre crate, sous le nom `waystep_prefs::…`. Séparer ainsi la logique
//! (ici, testable sans écran) de l'interface (`gui.rs`, `cli.rs`) permet de
//! tester le traitement des données sans lancer GTK.
//!
//! Notion Rust : `pub mod nom;` déclare un module dont le code est dans
//! `nom.rs` à côté de ce fichier, et le rend visible de l'extérieur
//! (`pub`). Sans `pub`, le module ne serait utilisable que dans ce crate.

/// Locales UTF-8 installées sur le système (`locale -a`).
pub mod locales;
/// Écrans (sorties) : lecture et écriture de leur réglage dans la configuration KDL.
pub mod outputs;
/// Imprimantes CUPS : liste, état, imprimante par défaut.
pub mod printers;
/// Dialogue avec la session Waystep en cours via sa socket de commande.
pub mod session;
/// Dispositions et variantes clavier connues de XKB.
pub mod xkb;
