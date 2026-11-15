// SPDX-License-Identifier: GPL-3.0-or-later
//! Dessin des barres de titre, barres de redimensionnement et tuiles.
//!
//! # Rôle dans l'ensemble
//!
//! Chaque fonction publique de ce module produit un [`Pixmap`] neuf (une
//! image RGBA en mémoire) à partir d'un [`Theme`], d'une taille logique et
//! du facteur d'échelle de la sortie. Le compositeur (crate `waystep`,
//! module `render`) téléverse ensuite ces images en textures et les place
//! autour des fenêtres des clients ou dans le dock et le Clip. Ce module ne
//! connaît ni Wayland ni les fenêtres : il ne fait que dessiner.
//!
//! Les petites primitives (`fill`, `bevel`, `brush`, `line`, `new_pixmap`)
//! sont aussi utilisées par `menu` et `panel` : elles sont déclarées
//! `pub(crate)`, c'est-à-dire visibles dans tout le crate mais pas depuis
//! l'extérieur.
//!
//! Tout le dessin se fait en pixels physiques ; les positions logiques
//! (celles de [`Theme::titlebar_layout`], par exemple) sont converties en
//! multipliant par `scale` et en arrondissant, pour que les traits tombent
//! sur des pixels entiers et restent nets.
//!
//! # Notions Rust rencontrées ici
//!
//! - **Durée de vie `'a`** : `TileContent<'a>` contient des références
//!   (`&'a Pixmap`, `&'a str`) vers des données possédées par l'appelant.
//!   Le paramètre `'a` dit au compilateur que la tuile ne peut pas survivre à
//!   ces données ; il vérifie qu'aucune référence ne pointe vers une valeur
//!   déjà libérée.
//! - **`enum` avec données** : chaque variante de [`TileContent`] peut
//!   porter ses propres champs (`Icon(&Pixmap)`, `Clip { number, name }`).
//!   Un `match` les déstructure pour récupérer ces champs.
//! - **`if let` et `let ... else`** : raccourcis de `match` quand un seul
//!   cas intéresse. `if let Some(r) = ...` n'exécute le bloc que si la valeur
//!   est présente ; `let Some(x) = ... else { return; }` sort de la fonction
//!   sinon.
//! - **`vec!`** : macro qui crée un vecteur (tableau dynamique) à partir
//!   d'une liste de valeurs.

use resvg::tiny_skia::{
    Color, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, PixmapPaint, Point,
    Rect as SkRect, Shader, SpreadMode, Stroke, Transform,
};

use crate::{
    theme::{Rgba, Theme},
    to_physical, Rect, TextRenderer,
};

/// État visuel d'une barre de titre.
///
/// Une structure plutôt qu'un simple booléen : on peut y ajouter d'autres
/// états sans changer la signature de [`titlebar`]. `Default` donne
/// `focused: false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TitlebarState {
    pub focused: bool,
}

/// Contenu d'une tuile (dock, appicon).
///
/// Le fond (dégradé en relief) est commun à toutes les tuiles ; seul ce qui
/// est dessiné par-dessus change selon la variante.
#[derive(Debug, Clone)]
pub enum TileContent<'a> {
    Empty,
    /// Icône déjà rendue à la bonne taille physique.
    Icon(&'a Pixmap),
    /// Texte de repli (initiales d'une application sans icône).
    Label(&'a str),
    /// Logo de Waystep (tuile d'en-tête du dock).
    Logo,
    /// Clip : numéro et nom du bureau courant, flèches vers les bureaux
    /// voisins (suivant en haut à droite, précédent en bas à gauche).
    Clip {
        number: usize,
        name: &'a str,
    },
}

/// Partie du Clip sous le pointeur.
///
/// `Next` et `Previous` sont les flèches de changement de bureau ; `Body`
/// est le reste de la tuile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipPart {
    Next,
    Previous,
    Body,
}

/// Fraction du côté occupée par chaque flèche du Clip.
const CLIP_ARROW: f64 = 0.3;

/// Partie du Clip en (`x`, `y`), relatifs à son coin, pour un côté `size`
/// (mêmes unités).
///
/// Utilisée par le compositeur pour savoir sur quelle flèche porte un clic.
/// Elle partage la constante `CLIP_ARROW` avec le dessin de [`tile`], pour
/// que la zone cliquable corresponde exactement au triangle affiché.
pub fn clip_part(x: f64, y: f64, size: f64) -> ClipPart {
    let a = size * CLIP_ARROW;
    // Triangles rectangles dans les coins. Un point est dans le triangle
    // du coin haut droit si sa distance au bord droit plus sa distance au
    // bord haut ne dépasse pas le côté `a` du triangle ; même raisonnement
    // pour le coin bas gauche.
    if (size - x) + y <= a {
        ClipPart::Next
    } else if x + (size - y) <= a {
        ClipPart::Previous
    } else {
        ClipPart::Body
    }
}

/// Crée un pixmap transparent de `w` × `h` pixels physiques, en bornant la
/// taille entre 1 et 16384.
///
/// `Pixmap::new` renvoie une `Option` (`None` pour une taille nulle ou trop
/// grande). Ici le bornage garantit `Some`, d'où `expect`, qui extrait la
/// valeur et arrêterait le programme (« panique ») avec ce message dans le
/// cas contraire.
pub(crate) fn new_pixmap(w: u32, h: u32) -> Pixmap {
    // Les tailles viennent en partie des clients (largeur d'une fenêtre) :
    // bornées pour qu'un client ne puisse ni faire paniquer tiny-skia ni
    // réclamer des gigaoctets (16384 : taille de texture usuelle maximale).
    const MAX: u32 = 16384;
    Pixmap::new(w.clamp(1, MAX), h.clamp(1, MAX)).expect("taille de pixmap valide")
}

/// Épaisseur d'un trait de 1 pt en pixels physiques.
///
/// Arrondie à un entier (au moins 1) : un trait de 1,5 pixel serait flou,
/// car il couvrirait partiellement deux rangées de pixels.
pub(crate) fn line(scale: f64) -> f32 {
    (scale.round().max(1.0)) as f32
}

/// Remplit un rectangle (coordonnées physiques) d'une couleur unie.
///
/// `SkRect::from_xywh` renvoie `None` pour un rectangle invalide (largeur
/// négative ou nulle, par exemple) ; dans ce cas, on ne dessine rien, ce
/// qui évite de traiter ces cas à chaque appel.
pub(crate) fn fill(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
    if let Some(r) = SkRect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(c.skia());
        p.fill_rect(r, &paint, Transform::identity(), None);
    }
}

/// Relief « à la NeXT » : clair en haut et à gauche, sombre puis noir en bas et à droite.
///
/// Dessine seulement le cadre, d'épaisseur `t`, autour du rectangle : le
/// fond est peint avant par l'appelant. Le liseré sombre (`widget_dark`)
/// est placé juste à l'intérieur du liseré noir, ce qui donne l'effet de
/// bouton en saillie.
pub(crate) fn bevel(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, t: f32, theme: &Theme) {
    fill(p, x, y, w, t, theme.widget_light);
    fill(p, x, y, t, h, theme.widget_light);
    fill(p, x, y + h - t, w, t, theme.widget_black);
    fill(p, x + w - t, y, t, h, theme.widget_black);
    fill(p, x + t, y + h - 2.0 * t, w - 2.0 * t, t, theme.widget_dark);
    fill(p, x + w - 2.0 * t, y + t, t, h - 2.0 * t, theme.widget_dark);
}

/// Texture « métal brossé » : lignes horizontales d'un pixel, claires ou
/// sombres, d'intensité pseudo-aléatoire mais déterministe (une même barre
/// ne scintille pas d'une trame à l'autre).
pub(crate) fn brush(p: &mut Pixmap, x: f32, y: f32, w: f32, h: f32) {
    let (x0, y0) = (x.round() as i32, y.round() as i32);
    let (x1, y1) = ((x + w).round() as i32, (y + h).round() as i32);
    // Générateur congruentiel linéaire : chaque ligne tire un nouveau nombre
    // de la suite, toujours la même puisque la graine est fixe. Les
    // `wrapping_*` font un calcul modulo 2^32 sans déclencher l'erreur de
    // dépassement qu'un `*` ou `+` ordinaire provoquerait en mode debug.
    let mut seed: u32 = 0x9e37_79b9;
    for row in y0..y1.max(y0) {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        // Opacité faible (0 à 15 sur 255) et teinte claire ou sombre tirées
        // de bits différents de la graine ; une opacité nulle laisse la
        // ligne intacte.
        let alpha = ((seed >> 24) & 0x0f) as u8;
        if alpha == 0 {
            continue;
        }
        let c = if (seed >> 28) & 1 == 0 {
            Rgba(255, 255, 255, alpha)
        } else {
            Rgba(0, 0, 0, alpha)
        };
        fill(p, x0 as f32, row as f32, (x1 - x0).max(0) as f32, 1.0, c);
    }
}

/// Bouton carré en relief, coordonnées physiques.
fn button(p: &mut Pixmap, x: f32, y: f32, s: f32, t: f32, theme: &Theme) {
    fill(p, x, y, s, s, theme.widget);
    bevel(p, x, y, s, s, t, theme);
}

/// Convertit un rectangle logique en (x, y, largeur, hauteur) physiques
/// arrondis. Renvoie un tuple : un groupe de valeurs sans nom, que l'appelant
/// décompose avec `let (x, y, w, h) = ...` (`_` ignore un élément).
fn px_rect(r: Rect, scale: f64) -> (f32, f32, f32, f32) {
    (
        (r.x * scale).round() as f32,
        (r.y * scale).round() as f32,
        (r.w * scale).round() as f32,
        (r.h * scale).round() as f32,
    )
}

/// Barre de titre d'une fenêtre de largeur logique `width`.
///
/// Appelée par le compositeur à chaque fois que le titre, l'état de focus,
/// la largeur ou l'échelle d'une fenêtre change. Les paramètres `&Theme` et
/// `&mut TextRenderer` sont des emprunts : la fonction lit le thème et
/// utilise le moteur de texte sans en prendre possession. Le `Pixmap`
/// renvoyé, lui, appartient à l'appelant.
pub fn titlebar(
    theme: &Theme,
    text: &mut TextRenderer,
    width: f64,
    scale: f64,
    title: &str,
    state: TitlebarState,
) -> Pixmap {
    // Étape 1 : taille physique, épaisseur de trait et position des zones
    // (calculée en logique, puis convertie avec `px_rect`).
    let w = to_physical(width, scale);
    let h = to_physical(theme.title_height, scale);
    let mut p = new_pixmap(w, h);
    let t = line(scale);
    let layout = theme.titlebar_layout(width);

    // Étape 2 : fond selon le focus. `if` est une expression en Rust : il
    // renvoie ici un couple (fond, texte).
    let (bg, fg) = if state.focused {
        (theme.title_focused, theme.title_focused_text)
    } else {
        (theme.title_unfocused, theme.title_unfocused_text)
    };
    fill(&mut p, 0.0, 0.0, w as f32, h as f32, bg);
    // Liseré noir autour de la barre.
    fill(&mut p, 0.0, 0.0, w as f32, t, theme.widget_black);
    fill(&mut p, 0.0, h as f32 - t, w as f32, t, theme.widget_black);

    // Bouton miniaturiser : un petit rectangle évidé.
    let (mx, my, ms, _) = px_rect(layout.miniaturize, scale);
    button(&mut p, mx, my, ms, t, theme);
    let g = ms * 0.3;
    let gw = ms - 2.0 * g;
    fill(&mut p, mx + g, my + g, gw, t, theme.glyph);
    fill(&mut p, mx + g, my + ms - g - t, gw, t, theme.glyph);
    fill(&mut p, mx + g, my + g, t, gw, theme.glyph);
    fill(&mut p, mx + ms - g - t, my + g, t, gw, theme.glyph);

    // Bouton fermer : une croix, tracée en deux segments lissés
    // (`anti_alias`) car une diagonale en pixels entiers serait crénelée.
    let (cx, cy, cs, _) = px_rect(layout.close, scale);
    button(&mut p, cx, cy, cs, t, theme);
    let m = cs * 0.3;
    let mut pb = PathBuilder::new();
    pb.move_to(cx + m, cy + m);
    pb.line_to(cx + cs - m, cy + cs - m);
    pb.move_to(cx + cs - m, cy + m);
    pb.line_to(cx + m, cy + cs - m);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(theme.glyph.skia());
        paint.anti_alias = true;
        let stroke = Stroke {
            width: (1.6 * scale) as f32,
            ..Stroke::default()
        };
        p.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
    // Texture brossée par-dessus fond et boutons, mais avant le texte pour
    // ne pas le salir.
    if theme.brushed {
        brush(&mut p, 0.0, 0.0, w as f32, h as f32);
    }

    // Titre centré entre les boutons.
    let (tx, _, tw, _) = px_rect(layout.title, scale);
    let pad = (6.0 * scale) as f32;
    text.draw_centered(
        &mut p,
        title,
        (theme.title_font_size * scale) as f32,
        true,
        fg,
        tx + pad,
        (tw - 2.0 * pad).max(0.0),
        h as f32 / 2.0,
    );
    p
}

/// Barre de redimensionnement sous une fenêtre de largeur logique `width`.
///
/// Une bande en relief, coupée par deux rainures qui délimitent les
/// poignées d'angle (redimensionnement en diagonale) de la partie centrale.
pub fn resizebar(theme: &Theme, width: f64, scale: f64) -> Pixmap {
    let w = to_physical(width, scale);
    let h = to_physical(theme.resizebar_height, scale);
    let mut p = new_pixmap(w, h);
    let t = line(scale);
    fill(&mut p, 0.0, 0.0, w as f32, h as f32, theme.widget);
    bevel(&mut p, 0.0, 0.0, w as f32, h as f32, t, theme);
    if theme.brushed {
        brush(&mut p, 0.0, 0.0, w as f32, h as f32);
    }

    // Rainures séparant les poignées d'angle : un trait sombre suivi d'un
    // trait clair, ce qui donne l'impression d'un sillon creusé.
    let layout = theme.resizebar_layout(width);
    for x in [layout.middle.x, layout.right.x] {
        let xp = (x * scale).round() as f32;
        fill(&mut p, xp - t, t, t, h as f32 - 2.0 * t, theme.widget_dark);
        fill(&mut p, xp, t, t, h as f32 - 2.0 * t, theme.widget_light);
    }
    p
}

/// Tuile carrée du dock (taille logique `theme.tile_size`).
///
/// Sert aussi aux appicons (fenêtres miniaturisées), au Clip et aux tuiles
/// vides. Le compositeur y ajoute ensuite, si besoin, [`running_mark`] ou
/// [`dim`].
pub fn tile(theme: &Theme, text: &mut TextRenderer, scale: f64, content: TileContent) -> Pixmap {
    let s = to_physical(theme.tile_size, scale);
    let mut p = new_pixmap(s, s);
    let t = line(scale);
    let sf = s as f32;

    // Étape 1 : fond en dégradé vertical. `LinearGradient::new` renvoie une
    // `Option` ; en cas d'échec, `unwrap_or` fournit un gris uni de repli.
    let shader = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(0.0, sf),
        vec![
            GradientStop::new(0.0, theme.tile_top.skia()),
            GradientStop::new(1.0, theme.tile_bottom.skia()),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap_or(Shader::SolidColor(Color::from_rgba8(150, 150, 150, 255)));
    if let Some(r) = SkRect::from_xywh(0.0, 0.0, sf, sf) {
        let paint = Paint {
            shader,
            ..Paint::default()
        };
        p.fill_rect(r, &paint, Transform::identity(), None);
    }
    // Étape 2 : relief et texture éventuelle.
    bevel(&mut p, 0.0, 0.0, sf, sf, t, theme);
    if theme.brushed {
        brush(&mut p, 0.0, 0.0, sf, sf);
    }

    // Étape 3 : contenu propre à chaque variante. Le `match` déstructure la
    // variante et lie ses champs (`icon`, `number`, `name`, `label`) à des
    // variables locales.
    match content {
        TileContent::Empty => {}
        TileContent::Icon(icon) => {
            // Icône centrée. Calcul en `i32` (entiers signés) car la
            // différence serait négative pour une icône plus grande que la
            // tuile ; `max(0)` la cale alors dans le coin.
            let x = ((s as i32 - icon.width() as i32) / 2).max(0);
            let y = ((s as i32 - icon.height() as i32) / 2).max(0);
            p.draw_pixmap(
                x,
                y,
                icon.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        TileContent::Logo => logo(&mut p, sf, theme),
        TileContent::Clip { number, name } => {
            // Numéro du bureau en grand, nom en petit dessous, puis les deux
            // flèches triangulaires (haut droite : bureau suivant ; bas
            // gauche : bureau précédent), aux dimensions de `CLIP_ARROW`.
            text.draw_centered(
                &mut p,
                &number.to_string(),
                (24.0 * scale) as f32,
                true,
                theme.glyph,
                t * 2.0,
                sf - t * 4.0,
                sf * 0.45,
            );
            text.draw_centered(
                &mut p,
                name,
                (9.0 * scale) as f32,
                false,
                theme.glyph,
                sf * CLIP_ARROW as f32,
                sf * (1.0 - 2.0 * CLIP_ARROW as f32),
                sf * 0.8,
            );
            // Chaque élément du tableau décrit un triangle : le sommet de
            // l'angle droit (`x0`, `y0`) et les longueurs signées de ses deux
            // côtés (`dx`, `dy`).
            let a = sf * CLIP_ARROW as f32 - t;
            for (x0, y0, dx, dy) in [(sf - t, t, -a, a), (t, sf - t, a, -a)] {
                let mut pb = PathBuilder::new();
                pb.move_to(x0, y0);
                pb.line_to(x0 + dx, y0);
                pb.line_to(x0, y0 + dy);
                pb.close();
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    // La couleur suit le thème (noir NeXT, gris anthracite
                    // du métal brossé) au lieu d'une valeur codée en dur.
                    paint.set_color(theme.widget_black.skia());
                    paint.anti_alias = true;
                    p.fill_path(
                        &path,
                        &paint,
                        resvg::tiny_skia::FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
        TileContent::Label(label) => {
            text.draw_centered(
                &mut p,
                label,
                (22.0 * scale) as f32,
                true,
                theme.glyph,
                t * 2.0,
                sf - t * 4.0,
                sf / 2.0,
            );
        }
    }
    p
}

/// Logo original : trois marches montantes en relief, dans un carré de côté `s`.
///
/// Le carré est découpé en huitièmes (`unit`) ; chaque marche est plus haute
/// et plus à droite que la précédente, avec un reflet clair en haut et sur
/// le côté gauche. Utilisé quand aucun logo de distribution n'est trouvé.
fn logo(p: &mut Pixmap, s: f32, theme: &Theme) {
    let unit = s / 8.0;
    let t = (s / 64.0).round().max(1.0);
    let base = s - 2.0 * unit;
    for i in 0..3 {
        let x = unit * (1.5 + 1.75 * i as f32);
        let h = unit * (1.5 + 1.5 * i as f32);
        let w = unit * 1.5;
        let y = base - h;
        fill(p, x, y, w, h, Rgba::rgb(30, 30, 34));
        fill(p, x, y, w, t, theme.widget_light);
        fill(p, x, y, t, h, Rgba::rgb(120, 120, 130));
    }
    // Sol.
    fill(
        p,
        unit * 1.0,
        base,
        unit * 6.0,
        t * 2.0,
        Rgba::rgb(30, 30, 34),
    );
}

/// Voile sur une tuile : application cachée (Window Maker l'affiche estompée).
///
/// Modifie le pixmap reçu en place (`&mut Pixmap`) au lieu d'en créer un
/// nouveau : un gris semi-transparent est composé par-dessus.
pub fn dim(p: &mut Pixmap) {
    let (w, h) = (p.width() as f32, p.height() as f32);
    fill(p, 0.0, 0.0, w, h, Rgba(60, 60, 60, 130));
}

/// Témoin « application lancée » : un point en bas à gauche de la tuile.
///
/// Un disque sombre entouré d'un halo blanc d'un point, pour rester visible
/// quelle que soit la couleur de l'icône en dessous. Comme [`dim`], modifie
/// le pixmap en place.
pub fn running_mark(p: &mut Pixmap, scale: f64) {
    let r = (2.5 * scale) as f32;
    let m = (6.0 * scale) as f32;
    let (cx, cy) = (m, p.height() as f32 - m);
    let Some(circle) = PathBuilder::from_circle(cx, cy, r) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(Color::from_rgba8(255, 255, 255, 230));
    if let Some(halo) = PathBuilder::from_circle(cx, cy, r + scale as f32) {
        p.fill_path(
            &halo,
            &paint,
            resvg::tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    paint.set_color(Color::from_rgba8(20, 20, 20, 255));
    p.fill_path(
        &circle,
        &paint,
        resvg::tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
}

// Tests du dessin : ils vérifient les tailles physiques produites et
// quelques pixels témoins (fond, flèches du Clip, présence de texte). Le
// module n'est compilé que pour `cargo test` (`#[cfg(test)]`).
#[cfg(test)]
mod tests {
    use super::*;

    /// Couleur (sans alpha) d'un pixel ; `unwrap` fait échouer le test si
    /// les coordonnées sortent de l'image.
    fn pixel(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let c = p.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue())
    }

    /// Les zones cliquables du Clip et les flèches dessinées coïncident :
    /// les points testés comme `Next` / `Previous` sont bien peints de la
    /// couleur des flèches.
    #[test]
    fn clip_corners() {
        assert_eq!(clip_part(60.0, 4.0, 64.0), ClipPart::Next);
        assert_eq!(clip_part(4.0, 60.0, 64.0), ClipPart::Previous);
        assert_eq!(clip_part(32.0, 32.0, 64.0), ClipPart::Body);
        assert_eq!(clip_part(4.0, 4.0, 64.0), ClipPart::Body);
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let p = tile(
            &theme,
            &mut text,
            1.0,
            TileContent::Clip {
                number: 2,
                name: "Web",
            },
        );
        let w = theme.widget_black;
        assert_eq!(pixel(&p, 60, 4), (w.0, w.1, w.2));
        assert_eq!(pixel(&p, 4, 60), (w.0, w.1, w.2));
    }

    /// La taille physique de la barre de titre suit exactement
    /// `to_physical`, y compris aux échelles fractionnaires.
    #[test]
    fn titlebar_sizes_follow_scale() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        for scale in [1.0, 1.5, 2.0, 3.0] {
            let p = titlebar(
                &theme,
                &mut text,
                400.0,
                scale,
                "foot",
                TitlebarState::default(),
            );
            assert_eq!(p.width(), to_physical(400.0, scale));
            assert_eq!(p.height(), to_physical(theme.title_height, scale));
        }
    }

    #[test]
    fn focused_titlebar_is_dark() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let p = titlebar(
            &theme,
            &mut text,
            400.0,
            2.0,
            "",
            TitlebarState { focused: true },
        );
        // Milieu de la zone de titre, sans texte : fond noir.
        assert_eq!(pixel(&p, 400, 22), (0, 0, 0));
        let p = titlebar(
            &theme,
            &mut text,
            400.0,
            2.0,
            "",
            TitlebarState { focused: false },
        );
        assert_eq!(pixel(&p, 400, 22), (170, 170, 170));
    }

    /// Le titre est réellement peint : des pixels clairs apparaissent au
    /// milieu d'une barre active, dont le fond est noir. Détecte une
    /// régression du rendu de texte (police introuvable, mauvaise
    /// position…).
    #[test]
    fn title_text_is_drawn() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let p = titlebar(
            &theme,
            &mut text,
            400.0,
            1.0,
            "Terminal",
            TitlebarState { focused: true },
        );
        let row = 11;
        let lit = (100..300).filter(|&x| pixel(&p, x, row).0 > 128).count();
        assert!(lit > 0, "aucun pixel de texte au milieu de la barre");
    }

    #[test]
    fn tile_sizes_follow_scale() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let p = tile(&theme, &mut text, 2.0, TileContent::Label("Ff"));
        assert_eq!((p.width(), p.height()), (128, 128));
        let p = resizebar(&theme, 300.0, 1.5);
        assert_eq!((p.width(), p.height()), (450, 12));
    }
}
