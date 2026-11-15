// SPDX-License-Identifier: GPL-3.0-or-later
//! Horloge binaire, d'après wmBinClock : l'heure se lit en additionnant les
//! bits allumés. Deux dispositions, comme l'original ; un clic passe de l'une
//! à l'autre.
//!
//! - **Verticale** (par défaut) : six colonnes, une par chiffre décimal de
//!   `HH MM SS`, bit de poids faible en bas (rangées 8, 4, 2, 1).
//! - **Horizontale** : trois rangées (heures, minutes, secondes) en binaire
//!   pur, bit de poids fort à gauche.
//!
//! ## Place dans l'ensemble
//!
//! Ce module est une bibliothèque : le binaire `src/bin/waystep-binclock.rs`
//! se contente d'appeler [`crate::launch`] avec un [`BinClock`]. Le SDK
//! `waystep_dockapp` se charge du reste : connexion au compositeur Wayland
//! (le serveur d'affichage, ici Waystep, auquel les programmes clients
//! demandent des fenêtres), création de la surface de la tuile, appel
//! périodique de [`DockApp::draw`].
//!
//! Le calcul (quelles diodes allumer) est séparé du dessin : `bcd_leds` et
//! `binary_leds` sont des fonctions pures, testables sans écran, et
//! `BinClock::draw_at` reçoit l'heure en paramètre pour que les tests
//! puissent dessiner une heure fixe.
//!
//! ## Notions Rust rencontrées
//!
//! - Tableaux de taille fixe `[[T; 6]; 4]` : alloués d'un bloc, leur taille
//!   fait partie du type, donc vérifiée à la compilation.
//! - `Option<bool>` : `None` signifie « pas de diode ici », ce qui distingue
//!   l'absence de bit d'un bit éteint sans valeur spéciale.
//! - Implémentation d'un trait (`impl DockApp for BinClock`) : le SDK ne
//!   connaît que le contrat `DockApp`, chaque dock-app le remplit.
//! - Module de tests `#[cfg(test)]`, compilé seulement par `cargo test`.

use std::time::Duration;

use chrono::{Local, NaiveTime, Timelike};
use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    DockApp, Rgba, TextRenderer,
};

/// Côté d'une diode, en pt.
const LED: f32 = 6.0;
/// Reflet clair dans le coin d'une diode allumée.
const GLINT: Rgba = Rgba::rgb(215, 245, 255);

/// Encodage « BCD » (décimal codé binaire) : chaque chiffre décimal est
/// écrit séparément en binaire, ce qui rend l'heure lisible colonne par
/// colonne.
///
/// Disposition verticale : pour chaque rangée (8, 4, 2, 1) et chaque colonne
/// (`H H M M S S`), `Some(allumée)` ou `None` quand le bit n'existe pas (les
/// dizaines d'heures ne dépassent pas 2, celles des minutes et secondes 5).
pub fn bcd_leds(t: NaiveTime) -> [[Option<bool>; 6]; 4] {
    let digits = [
        t.hour() / 10,
        t.hour() % 10,
        t.minute() / 10,
        t.minute() % 10,
        t.second() / 10,
        t.second() % 10,
    ];
    // Nombre de bits utiles par colonne.
    const BITS: [u32; 6] = [2, 4, 3, 4, 3, 4];
    // Remplissage de la grille. `iter_mut()` donne une référence mutable
    // (`&mut`) sur chaque case, ce qui permet de l'écrire en place via
    // `*led = …` ; `enumerate()` ajoute l'indice. La rangée 0 porte le bit
    // de poids 8 (bit 3), la rangée 3 le bit de poids 1 (bit 0). Un bit
    // au-delà de la largeur utile de la colonne reste `None`.
    let mut leds = [[None; 6]; 4];
    for (row, line) in leds.iter_mut().enumerate() {
        let bit = 3 - row as u32;
        for (col, led) in line.iter_mut().enumerate() {
            if bit < BITS[col] {
                *led = Some(digits[col] >> bit & 1 == 1);
            }
        }
    }
    leds
}

/// Disposition horizontale : heures (5 bits), minutes et secondes (6 bits),
/// alignées à droite, bit de poids fort à gauche.
///
/// Même principe que [`bcd_leds`], mais chaque valeur est écrite en entier
/// en binaire : 5 bits suffisent pour 0 à 23, 6 pour 0 à 59. La colonne 0
/// correspond au bit 5 ; les bits qui dépassent la largeur de la rangée
/// restent `None`, d'où l'alignement à droite.
pub fn binary_leds(t: NaiveTime) -> [[Option<bool>; 6]; 3] {
    let rows = [(t.hour(), 5), (t.minute(), 6), (t.second(), 6)];
    // `zip` parcourt en parallèle les rangées de la grille et les couples
    // (valeur, nombre de bits) ; le motif `(line, (value, bits))` les
    // déstructure directement dans l'en-tête de la boucle.
    let mut leds = [[None; 6]; 3];
    for (line, (value, bits)) in leds.iter_mut().zip(rows) {
        for (col, led) in line.iter_mut().enumerate() {
            let bit = 5 - col as u32;
            if bit < bits {
                *led = Some(value >> bit & 1 == 1);
            }
        }
    }
    leds
}

/// Abscisse (pt) de la colonne `col` en disposition verticale : trois groupes
/// de deux colonnes (heures, minutes, secondes).
fn bcd_x(col: usize) -> f32 {
    const PAIR_GAP: f32 = 1.5;
    const GROUP_GAP: f32 = 4.5;
    let width = 6.0 * LED + 3.0 * PAIR_GAP + 2.0 * GROUP_GAP;
    let left = INNER.x + (INNER.w - width) / 2.0;
    // Avant la colonne `col` : un petit écart par paire entamée, un grand par groupe franchi.
    left + col as f32 * LED + col.div_ceil(2) as f32 * PAIR_GAP + (col / 2) as f32 * GROUP_GAP
}

/// Ordonnée (pt) de la rangée `row` parmi `rows` rangées espacées de `gap`.
fn row_y(row: usize, rows: usize, gap: f32) -> f32 {
    let height = rows as f32 * LED + (rows - 1) as f32 * gap;
    INNER.y + (INNER.h - height) / 2.0 + row as f32 * (LED + gap)
}

/// Dessine une diode à la position `(x, y)` en pt : carré de couleur
/// principale avec un petit reflet si elle est allumée, carré sombre
/// (couleur des fonds de jauge) sinon.
fn led(g: &mut Painter, x: f32, y: f32, on: bool) {
    if on {
        g.rect(x, y, LED, LED, color::INK);
        g.rect(x + 1.0, y + 1.0, 1.5, 1.5, GLINT);
    } else {
        g.rect(x, y, LED, LED, color::TRACK);
    }
}

/// État de la dock-app : le moteur de texte exigé par [`Painter`] (inutilisé
/// ici, mais le peintre l'emprunte) et la disposition courante, que le clic
/// inverse.
pub struct BinClock {
    text: TextRenderer,
    pub horizontal: bool,
}

impl BinClock {
    /// Crée l'horloge ; `horizontal` vient de l'option `--horizontal` du
    /// binaire.
    pub fn new(horizontal: bool) -> Self {
        BinClock {
            text: TextRenderer::new(),
            horizontal,
        }
    }

    /// Dessine l'horloge pour l'heure `t` dans `canvas` au facteur d'échelle
    /// `scale` (1.0, 1.5, 2.0…). Appelée par [`DockApp::draw`] avec l'heure
    /// locale, et directement par les tests avec une heure fixe.
    ///
    /// Les positions sont calculées en pt ; le [`Painter`] les convertit en
    /// pixels. Il emprunte `canvas` et `self.text` en mutable pour la durée
    /// de la fonction : Rust garantit qu'aucun autre code n'y touche pendant
    /// ce temps.
    pub fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, t: NaiveTime) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        // Disposition horizontale : six positions réparties sur toute la
        // largeur utile, trois rangées. `if let Some(on) = state` ne dessine
        // que les diodes qui existent et extrait leur état au passage.
        if self.horizontal {
            let pitch = (INNER.w - LED) / 5.0;
            for (row, line) in binary_leds(t).iter().enumerate() {
                for (col, state) in line.iter().enumerate() {
                    if let Some(on) = state {
                        led(
                            &mut g,
                            INNER.x + col as f32 * pitch,
                            row_y(row, 3, 8.0),
                            *on,
                        );
                    }
                }
            }
        } else {
            // Disposition verticale : colonnes groupées par paires,
            // quatre rangées.
            for (row, line) in bcd_leds(t).iter().enumerate() {
                for (col, state) in line.iter().enumerate() {
                    if let Some(on) = state {
                        led(&mut g, bcd_x(col), row_y(row, 4, 3.5), *on);
                    }
                }
            }
        }
    }
}

/// Contrat avec le SDK : identifiant, redessin chaque seconde, bascule de
/// disposition au clic. Les méthodes non redéfinies (`tick`) gardent leur
/// comportement par défaut, fourni par le trait.
impl DockApp for BinClock {
    fn app_id(&self) -> String {
        "waystep-binclock".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.horizontal = !self.horizontal;
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        self.draw_at(canvas, scale, Local::now().time());
    }
}

/// Tests : encodage aller-retour de toutes les heures, motifs connus,
/// géométrie de la grille et couleur réelle des pixels dessinés.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{rgb, SCALES};

    fn time(h: u32, m: u32, s: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, s).unwrap()
    }
    /// Relit l'heure à partir des diodes, pour vérifier l'encodage dans les deux sens.
    ///
    /// `digit` est une fermeture (closure, `|col| …`) : une fonction anonyme
    /// qui capture `leds` depuis son environnement. `fold` additionne le
    /// poids (8, 4, 2, 1) des diodes allumées de la colonne.
    fn decode_bcd(leds: [[Option<bool>; 6]; 4]) -> (u32, u32, u32) {
        let digit = |col: usize| {
            (0..4).fold(0, |acc, row| {
                acc + ((leds[row][col] == Some(true)) as u32) * (8 >> row)
            })
        };
        (
            digit(0) * 10 + digit(1),
            digit(2) * 10 + digit(3),
            digit(4) * 10 + digit(5),
        )
    }

    /// Relit l'heure en disposition horizontale : chaque rangée se lit comme
    /// un nombre binaire de gauche à droite.
    fn decode_binary(leds: [[Option<bool>; 6]; 3]) -> (u32, u32, u32) {
        let value = |row: usize| {
            (0..6).fold(0, |acc, col| {
                acc * 2 + (leds[row][col] == Some(true)) as u32
            })
        };
        (value(0), value(1), value(2))
    }

    /// Garantit que le décodage redonne toujours l'heure de départ, dans les
    /// deux dispositions (toutes les heures et minutes, un échantillon de
    /// secondes couvrant les cas limites 0, 9, 10 et 59).
    #[test]
    fn every_second_of_the_day_round_trips() {
        for h in 0..24 {
            for m in 0..60 {
                for s in [0, 1, 9, 10, 37, 59] {
                    let t = time(h, m, s);
                    assert_eq!(decode_bcd(bcd_leds(t)), (h, m, s));
                    assert_eq!(decode_binary(binary_leds(t)), (h, m, s));
                }
            }
        }
    }

    #[test]
    fn known_patterns() {
        // 23:59:58 → chiffres 2 3 5 9 5 8.
        let leds = bcd_leds(time(23, 59, 58));
        let column = |col: usize| [leds[0][col], leds[1][col], leds[2][col], leds[3][col]];
        // Dizaines d'heures : 2 bits seulement, « 2 » = 10.
        assert_eq!(column(0), [None, None, Some(true), Some(false)]);
        assert_eq!(
            column(1),
            [Some(false), Some(false), Some(true), Some(true)]
        );
        // Dizaines de minutes : 3 bits, « 5 » = 101.
        assert_eq!(column(2), [None, Some(true), Some(false), Some(true)]);
        assert_eq!(
            column(3),
            [Some(true), Some(false), Some(false), Some(true)]
        );
        assert_eq!(
            column(5),
            [Some(true), Some(false), Some(false), Some(false)]
        );

        // 21 h = 10101 sur 5 bits : la première diode de la rangée n'existe pas.
        let h = binary_leds(time(21, 0, 3))[0];
        assert_eq!(
            h,
            [
                None,
                Some(true),
                Some(false),
                Some(true),
                Some(false),
                Some(true)
            ]
        );
    }

    #[test]
    fn columns_are_grouped_and_centred() {
        // Paires serrées, groupes écartés, grille centrée dans l'écran.
        assert_eq!(bcd_x(1) - bcd_x(0), LED + 1.5);
        assert_eq!(bcd_x(2) - bcd_x(1), LED + 4.5);
        assert_eq!(bcd_x(5) - bcd_x(4), LED + 1.5);
        let (left, right) = (bcd_x(0), bcd_x(5) + LED);
        assert!((left - INNER.x - (INNER.x + INNER.w - right)).abs() < 0.01);
        assert!(left >= INNER.x && right <= INNER.x + INNER.w);
    }

    /// Vérifie les couleurs de pixels réelles aux trois scales : diode
    /// allumée, diode éteinte, emplacement sans diode ; puis la bascule par
    /// clic vers la disposition horizontale.
    #[test]
    fn draws_lit_and_unlit_leds_at_every_scale() {
        let mut clock = BinClock::new(false);
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut p = Pixmap::new(px, px).unwrap();
            // 00:00:01 : seule la diode « 1 » des unités de secondes est allumée.
            clock.draw_at(&mut p, scale, time(0, 0, 1));
            let s = scale as f32;
            let at = |col: usize, row: usize| {
                (
                    ((bcd_x(col) + LED - 1.5) * s) as u32,
                    ((row_y(row, 4, 3.5) + LED - 1.5) * s) as u32,
                )
            };
            let (x, y) = at(5, 3);
            assert_eq!(rgb(&p, x, y), (130, 220, 255), "scale {scale}");
            let (x, y) = at(5, 2);
            assert_eq!(rgb(&p, x, y), (46, 54, 64), "scale {scale}");
            // Bit inexistant (8 des dizaines d'heures) : fond de l'écran.
            let (x, y) = at(0, 0);
            assert_eq!(rgb(&p, x, y), (24, 28, 34), "scale {scale}");
        }
        // Clic : disposition horizontale ; la dernière diode des secondes est allumée.
        assert!(clock.on_click(0.0, 0.0, 0x110));
        let mut p = Pixmap::new(128, 128).unwrap();
        clock.draw_at(&mut p, 2.0, time(0, 0, 1));
        let x = ((INNER.x + INNER.w - 1.5) * 2.0) as u32;
        let y = ((row_y(2, 3, 8.0) + LED - 1.5) * 2.0) as u32;
        assert_eq!(rgb(&p, x, y), (130, 220, 255));
        let y = ((row_y(1, 3, 8.0) + LED - 1.5) * 2.0) as u32;
        assert_eq!(rgb(&p, x, y), (46, 54, 64));
    }
}
