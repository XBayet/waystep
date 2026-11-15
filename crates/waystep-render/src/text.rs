// SPDX-License-Identifier: GPL-3.0-or-later
//! Rendu de texte (cosmic-text) dans un pixmap tiny-skia.
//!
//! # Rôle dans l'ensemble
//!
//! Tous les textes dessinés par Waystep (titres de fenêtres, entrées de
//! menu, bulles d'aide, libellés des tuiles) passent par [`TextRenderer`].
//! cosmic-text s'occupe de trouver les polices du système, de la mise en
//! forme (« shaping » : choix des glyphes, ligatures, écritures complexes)
//! et de la rastérisation des glyphes ; ce module se charge de mesurer,
//! tronquer et composer le résultat dans un [`Pixmap`] de tiny-skia.
//!
//! Les tailles reçues ici sont déjà en pixels physiques : c'est l'appelant
//! (module `draw`, `menu`, `panel`) qui a multiplié la taille logique du
//! thème par le facteur d'échelle de la sortie.
//!
//! # Notions Rust rencontrées ici
//!
//! - **Emprunt mutable** (`&mut self`) : presque toutes les méthodes
//!   modifient le cache de glyphes et la base de polices, donc elles
//!   empruntent le `TextRenderer` en écriture. Rust interdit d'avoir deux
//!   emprunts mutables simultanés d'une même valeur ; c'est pour cela qu'on
//!   n'utilise qu'une seule instance, passée de fonction en fonction.
//! - **`enum`** : un type qui prend une valeur parmi une liste fixe
//!   ([`Align`]). Un `match` sur une `enum` doit traiter toutes les
//!   variantes, sinon le code ne compile pas.
//! - **Fermetures** (`|x| ...`) : fonctions anonymes qui peuvent capturer
//!   des variables locales. `draw_aligned` en passe une à cosmic-text, qui
//!   l'appelle pour chaque morceau de glyphe à peindre.

use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use resvg::tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::theme::Rgba;

/// Alignement horizontal d'un texte dans sa zone.
///
/// `Eq` en plus de `PartialEq` indique que l'égalité est totale (pas de cas
/// particulier comme le `NaN` des flottants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Polices système + cache de glyphes. Coûteux à créer (lecture des polices) :
/// une instance pour tout le compositeur.
///
/// Les champs ne sont pas `pub` : ils restent privés au module, et le reste
/// du programme ne peut passer que par les méthodes ci-dessous.
pub struct TextRenderer {
    fonts: FontSystem,
    cache: SwashCache,
}

/// Permet `TextRenderer::default()`, équivalent à `TextRenderer::new()`.
/// Clippy (l'analyseur de style de Rust) recommande de fournir `Default`
/// quand un type a un constructeur `new()` sans argument.
impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRenderer {
    /// Recense les polices du système (opération lente, d'où une seule
    /// instance) et crée un cache de glyphes vide.
    pub fn new() -> Self {
        TextRenderer {
            fonts: FontSystem::new(),
            cache: SwashCache::new(),
        }
    }

    /// Largeur en pixels physiques d'un texte d'une taille donnée (px physiques).
    ///
    /// Met le texte en forme dans un tampon cosmic-text sans largeur
    /// imposée (`set_size(None, None)`, donc sans retour à la ligne), puis
    /// renvoie la largeur de la ligne la plus longue. Le texte n'est pas
    /// dessiné. L'interligne de 1,3 fois la taille est celui utilisé aussi
    /// au dessin.
    pub fn measure(&mut self, text: &str, size_px: f32, bold: bool) -> f32 {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, size_px * 1.3));
        // `borrow_with` associe temporairement le tampon à la base de polices,
        // dont il a besoin pour chaque opération de mise en forme.
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(text, &attrs(bold), Shaping::Advanced, None);
        // Itérateur chaîné : pour chaque ligne mise en forme (`layout_runs`),
        // on prend sa largeur (`map`) et on garde la plus grande (`fold`, qui
        // accumule une valeur en partant de 0).
        b.layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
    }

    /// Ajuste un texte à une largeur maximale (px) en le tronquant avec « … ».
    ///
    /// Renvoie le texte inchangé s'il tient, sinon le plus long préfixe suivi
    /// de « … » qui tient, ou une chaîne vide si même « … » seul est trop
    /// large. Le résultat est une `String` (texte possédé, alloué) et non un
    /// `&str` (texte emprunté), car il peut être une nouvelle chaîne.
    pub fn fit(&mut self, text: &str, size_px: f32, bold: bool, max_w: f32) -> String {
        // Un titre démesuré (rien ne borne celui d'une fenêtre X11) est
        // d'abord écourté : aucune barre de titre n'affiche 512 caractères.
        // On travaille sur des `char` (caractères Unicode) et non sur des
        // octets : couper une chaîne UTF-8 au milieu d'un caractère serait
        // invalide.
        let chars: Vec<char> = text.chars().take(512).collect();
        let whole = chars.len() == text.chars().count();
        if whole && self.measure(text, size_px, bold) <= max_w {
            return text.to_owned();
        }
        // Fermeture qui construit le candidat « n premiers caractères + … ».
        let candidate = |n: usize| chars[..n].iter().collect::<String>() + "…";
        // Recherche dichotomique du plus long préfixe qui tient : la largeur
        // croît avec le nombre de caractères, ce qui permet de ne mesurer
        // qu'une dizaine de candidats au lieu de tous. `lo` est toujours un
        // préfixe qui tient (0 au départ), `hi` une borne supérieure.
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.measure(&candidate(mid), size_px, bold) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        // Aucun caractère ne tient : on n'affiche « … » seul que s'il tient.
        if lo == 0 && self.measure("…", size_px, bold) > max_w {
            return String::new();
        }
        candidate(lo)
    }

    /// Dessine `text` centré horizontalement dans `[x, x+w]` et verticalement
    /// autour de `center_y` (tout en pixels physiques).
    ///
    /// Raccourci vers [`TextRenderer::draw_aligned`] avec [`Align::Center`].
    /// L'attribut `#[allow(clippy::too_many_arguments)]` fait taire
    /// l'avertissement de Clippy sur le nombre de paramètres.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_centered(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        size_px: f32,
        bold: bool,
        color: Rgba,
        x: f32,
        w: f32,
        center_y: f32,
    ) {
        self.draw_aligned(
            pixmap,
            text,
            size_px,
            bold,
            color,
            x,
            w,
            center_y,
            Align::Center,
        );
    }

    /// Dessine `text` dans `[x, x+w]` avec l'alignement voulu, centré
    /// verticalement autour de `center_y`. Le texte trop long est tronqué.
    ///
    /// `pixmap: &mut Pixmap` : la fonction emprunte l'image en écriture pour
    /// y peindre ; l'appelant la récupère modifiée à la fin de l'appel.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_aligned(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        size_px: f32,
        bold: bool,
        color: Rgba,
        x: f32,
        w: f32,
        center_y: f32,
        align: Align,
    ) {
        // Étape 1 : tronquer le texte à la largeur disponible. La nouvelle
        // variable `text` masque le paramètre du même nom (« shadowing »),
        // ce qui est courant en Rust.
        let text = self.fit(text, size_px, bold, w);
        if text.is_empty() {
            return;
        }
        // Étape 2 : position du coin haut gauche du texte, selon
        // l'alignement horizontal et en centrant la ligne verticalement.
        let line_h = size_px * 1.3;
        let text_w = self.measure(&text, size_px, bold);
        let free = (w - text_w).max(0.0);
        let ox = x + match align {
            Align::Left => 0.0,
            Align::Center => free / 2.0,
            Align::Right => free,
        };
        let oy = center_y - line_h / 2.0;

        // Étape 3 : mise en forme du texte tronqué.
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size_px, line_h));
        let mut b = buffer.borrow_with(&mut self.fonts);
        b.set_size(None, None);
        b.set_text(&text, &attrs(bold), Shaping::Advanced, None);
        let base = Color::rgba(color.0, color.1, color.2, color.3);
        // Composition directe dans le pixmap (source « over », alpha
        // prémultiplié) : bien plus rapide qu'un rectangle par pixel de glyphe.
        //
        // Étape 4 : cosmic-text appelle la fermeture pour chaque rectangle
        // (`gx`, `gy`, `gw`, `gh`) d'une couleur `c` donnée, en coordonnées
        // relatives au texte. On mélange cette couleur avec le pixel déjà
        // présent : résultat = source + destination × (1 − alpha source).
        // Les bornes `max(0)` / `min(pw)` écartent ce qui déborde du pixmap.
        let (pw, ph) = (pixmap.width() as i32, pixmap.height() as i32);
        let (ox, oy) = (ox.round() as i32, oy.round() as i32);
        let pixels = pixmap.pixels_mut();
        b.draw(&mut self.cache, base, |gx, gy, gw, gh, c| {
            let a = c.a() as u32;
            if a == 0 {
                return;
            }
            let inv = 255 - a;
            let src = [
                c.r() as u32 * a / 255,
                c.g() as u32 * a / 255,
                c.b() as u32 * a / 255,
            ];
            for y in (oy + gy).max(0)..(oy + gy + gh as i32).min(ph) {
                for x in (ox + gx).max(0)..(ox + gx + gw as i32).min(pw) {
                    let px = &mut pixels[(y * pw + x) as usize];
                    let alpha = (a + px.alpha() as u32 * inv / 255).min(255);
                    let mix = |s: u32, d: u8| (s + d as u32 * inv / 255).min(alpha) as u8;
                    if let Some(out) = PremultipliedColorU8::from_rgba(
                        mix(src[0], px.red()),
                        mix(src[1], px.green()),
                        mix(src[2], px.blue()),
                        alpha as u8,
                    ) {
                        *px = out;
                    }
                }
            }
        });
    }
}

/// Attributs de police : sans empattement, en gras si demandé.
///
/// `Attrs<'static>` : `Attrs` contient des références, et `'static` indique
/// qu'elles ne pointent que vers des données valides pendant tout le
/// programme (ici, aucun nom de police dynamique). Le résultat peut donc être
/// utilisé librement, sans lien avec une variable locale.
fn attrs(bold: bool) -> Attrs<'static> {
    let a = Attrs::new().family(Family::SansSerif);
    if bold {
        a.weight(Weight::BOLD)
    } else {
        a
    }
}
