// SPDX-License-Identifier: GPL-3.0-or-later
//! Données et actions de l'outil de préférences, sans interface graphique :
//! dispositions clavier, locales, imprimantes, écrans, rechargement de
//! Waystep. Utilisées par l'interface GTK et par la ligne de commande.

pub mod locales;
pub mod outputs;
pub mod printers;
pub mod session;
pub mod xkb;
