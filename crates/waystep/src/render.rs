// SPDX-License-Identifier: GPL-3.0-or-later
//! Construction de la liste des éléments à rendre pour une sortie, de l'avant
//! vers l'arrière : dock, appicons, puis chaque fenêtre avec son cadre.
//!
//! # Rôle dans l'ensemble
//!
//! Ce module ne dessine rien lui-même à l'écran. À chaque trame, les backends
//! (`winit.rs` pour la fenêtre de test, `udev.rs` pour le TTY/DRM,
//! `screencopy.rs` pour les captures d'écran) appellent [`output_elements`]
//! (et [`cursor_elements`] quand le curseur est composé par logiciel). Ils
//! reçoivent une liste d'« éléments de rendu » qu'ils confient au moteur de
//! rendu de Smithay. Après l'affichage, ils appellent [`post_render`] pour
//! prévenir les clients que la trame est partie.
//!
//! Rappel Wayland : le compositeur (ici Waystep) est le seul programme qui
//! dessine à l'écran. Chaque application (le « client ») dessine dans ses
//! propres tampons, attachés à des « surfaces », puis les confie au
//! compositeur, qui les assemble. Une « sortie » (`Output`) est un écran.
//!
//! # Les éléments de rendu Smithay
//!
//! Smithay ne dessine pas une scène retenue d'une trame à l'autre : on lui
//! donne, à chaque trame, une liste plate d'éléments, **du premier plan vers
//! l'arrière-plan**. Chaque élément sait où il se trouve (en pixels
//! physiques), quelle texture il affiche et quelle zone a changé depuis la
//! trame précédente (les « dégâts », *damage*). Le traqueur de dégâts de
//! Smithay compare les listes successives et ne redessine que ce qui a
//! changé ; c'est pour cela que l'ordre de la liste compte (l'élément de
//! tête masque ceux qui suivent) et que les éléments doivent garder une
//! identité stable d'une trame à l'autre.
//!
//! Trois sortes d'éléments servent ici, réunies dans l'énumération
//! [`WaystepElement`] :
//! - `Surface` : le contenu d'une surface de client (fenêtre, layer-shell,
//!   dock-app, curseur, écran de verrouillage) ;
//! - `Memory` : un tampon en mémoire dessiné par Waystep (tuiles, barres de
//!   titre, menus, bulles d'aide) ;
//! - `Solid` : un rectangle de couleur unie (aperçu d'ancrage).
//!
//! # Les caches de pixmaps
//!
//! Le décor de Waystep est dessiné sur le processeur avec tiny-skia (crate
//! `waystep_render`), dans un `Pixmap` (image RGBA). Redessiner une barre de
//! titre ou une tuile à chaque trame serait coûteux, et produirait un
//! nouveau tampon à chaque fois, donc des dégâts permanents. On garde donc
//! le résultat dans un [`Cached`] : le tampon téléversé, accompagné de la
//! « clé » qui l'a produit (taille, titre, focus, scale, état lancé ou
//! caché…). À chaque trame, on recalcule la clé ; si elle est identique, on
//! réutilise le tampon tel quel, sinon on redessine. Un tampon réutilisé
//! garde son identité, et Smithay sait qu'il n'y a rien à redessiner.
//!
//! # Les échelles HiDPI
//!
//! Wayland distingue deux systèmes de coordonnées, que Smithay encode dans
//! les types (`Point<i32, Logical>` et `Point<i32, Physical>`) pour
//! empêcher de les mélanger par erreur :
//! - les coordonnées **logiques**, celles de la disposition (le dock fait
//!   le même nombre d'unités logiques quelle que soit la densité de
//!   l'écran) ;
//! - les coordonnées **physiques**, en pixels réels de l'écran.
//!
//! Le « scale » d'une sortie (1.0, 1.5, 2.0…) fait passer de l'un à l'autre.
//! Le décor est dessiné directement à la résolution physique (le scale est
//! passé aux fonctions de `waystep_render`), ce qui le garde net sur un
//! écran 4K ; c'est aussi pourquoi le scale fait partie de chaque clé de
//! cache. Les positions, elles, sont calculées en logique puis converties
//! en physique au dernier moment, relativement au coin de la sortie.
//! Enfin, [`send_preferred_scale`] et ses variantes indiquent aux clients
//! le scale de l'écran où ils s'affichent, pour qu'ils fournissent des
//! tampons à la bonne résolution.
//!
//! # Notions Rust repérables ici
//!
//! Génériques contraints (`R: Renderer + ImportAll`), macros déclaratives
//! (`render_elements!`), `Option` chaîné (`and_then`, `map`, `is_none_or`),
//! `let … else`, fermetures passées en paramètre (`impl Fn`), `OnceLock`
//! pour une valeur globale calculée une seule fois, et un module de tests.

use smithay::wayland::shell::wlr_layer::Layer;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::SolidColorRenderElement,
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                AsRenderElements, Kind,
            },
            ImportAll, ImportMem, Renderer,
        },
    },
    output::Output,
    render_elements,
    utils::{Logical, Physical, Point, Rectangle, Scale, Size, Transform},
};
use waystep_render::{icon, Pixmap, TileContent, TitlebarState};

use crate::{
    shell::{title_and_app_id, toplevel_surface, window_data, Cached, DecoKey},
    Waystep,
};

/// Couleur du fond d'écran (en attendant les fonds configurables).
pub const CLEAR_COLOR: [f32; 4] = [0.33, 0.35, 0.43, 1.0];

// `render_elements!` est une macro de Smithay : elle génère l'énumération
// `WaystepElement<R>` (une variante par sorte d'élément) et l'implémentation
// du trait `RenderElement` qui délègue à la variante concernée. Ainsi une
// seule liste `Vec<WaystepElement<R>>` peut mêler surfaces, tampons mémoire
// et rectangles unis. Une macro Rust (reconnaissable au `!`) produit du code
// à la compilation ; elle évite ici d'écrire des dizaines de lignes répétitives.
//
// `R` est un paramètre générique : le moteur de rendu (OpenGL ES dans les
// faits). La clause `where R: ImportAll + ImportMem` exige que ce moteur sache
// importer les tampons des clients et des tampons en mémoire. Un trait est
// l'équivalent d'une interface ; un générique contraint par des traits est
// résolu à la compilation, sans coût à l'exécution.
render_elements! {
    pub WaystepElement<R> where R: ImportAll + ImportMem;
    Surface = WaylandSurfaceRenderElement<R>,
    Memory = MemoryRenderBufferRenderElement<R>,
    Solid = SolidColorRenderElement,
}

/// Téléverse un pixmap tiny-skia (RGBA prémultiplié) dans un tampon mémoire.
///
/// Le tampon est créé avec un scale de tampon de 1 : ses pixels sont pris
/// tels quels, la correspondance avec la taille logique étant donnée plus
/// tard par [`element`]. La clé est vide (`()`) ; [`cached`] y met la vraie.
///
/// `&Pixmap` est un emprunt en lecture seule : la fonction lit le pixmap sans
/// en prendre possession, l'appelant le garde. En Rust, chaque valeur a un
/// seul propriétaire ; `&` prête un accès en lecture, `&mut` un accès exclusif
/// en écriture, et le compilateur vérifie qu'aucun emprunt ne survit à la valeur.
fn to_buffer(p: &Pixmap) -> Cached<()> {
    Cached {
        key: (),
        // ABGR8888 (DRM, petit-boutiste) = octets R, G, B, A : l'ordre de tiny-skia.
        buffer: MemoryRenderBuffer::from_slice(
            p.data(),
            Fourcc::Abgr8888,
            (p.width() as i32, p.height() as i32),
            1,
            Transform::Normal,
            None,
        ),
        size: (p.width(), p.height()),
    }
}

/// Entrée de cache complète : le pixmap téléversé et la clé qui l'a produit.
///
/// `K` est générique : chaque cache choisit sa clé (un simple `f64` de scale,
/// un tuple `(scale, état)`, une structure [`DecoKey`]…).
fn cached<K>(key: K, p: &Pixmap) -> Cached<K> {
    let c = to_buffer(p);
    Cached {
        key,
        buffer: c.buffer,
        size: c.size,
    }
}

/// Élément pour un tampon dont la taille logique est `logical` et dont les
/// pixels sont déjà à la résolution physique de la sortie.
///
/// C'est le point de passage commun de tout le décor dessiné par Waystep.
/// `at` est la position logique dans l'espace global (toutes sorties
/// confondues) ; on la rend relative au coin de la sortie (`output_loc`),
/// puis on la convertit en pixels physiques avec le scale. On indique à
/// Smithay toute la surface du tampon comme source (`src`) et la taille
/// logique comme destination : comme le pixmap a été dessiné à `logical ×
/// scale` pixels, aucun étirement n'a lieu et le rendu reste net.
///
/// Renvoie `None` (avec un avertissement dans le journal) si l'import du
/// tampon échoue : l'élément est alors simplement omis de la trame.
/// `Option<T>` est le type Rust d'une valeur facultative (`Some(v)` ou
/// `None`) ; il remplace les pointeurs nuls et oblige l'appelant à traiter
/// l'absence. Les appelants font `elements.extend(element(…))`, ce qui
/// n'ajoute rien quand c'est `None`.
fn element<R, K>(
    renderer: &mut R,
    cache: &Cached<K>,
    at: Point<i32, Logical>,
    output_loc: Point<i32, Logical>,
    logical: (i32, i32),
    scale: f64,
) -> Option<WaystepElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    // L'arrondi se fait sur la position physique finale, pour que deux
    // éléments jointifs en logique restent jointifs en pixels.
    let loc: Point<i32, Physical> = (at - output_loc).to_physical_precise_round(scale);
    // `from_buffer` renvoie un `Result` (succès `Ok` ou erreur `Err`) : on
    // journalise l'erreur avec `map_err`, puis `.ok()` convertit en `Option`
    // et `.map(...)` emballe l'élément dans la variante `Memory`.
    MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        loc.to_f64(),
        &cache.buffer,
        None,
        Some(Rectangle::from_size(
            (cache.size.0 as f64, cache.size.1 as f64).into(),
        )),
        Some(logical.into()),
        Kind::Unspecified,
    )
    .map_err(|err| tracing::warn!(?err, "élément mémoire impossible"))
    .ok()
    .map(WaystepElement::Memory)
}

/// Met à jour l'entrée du cache correspondant à ce scale (`same_scale`) si sa
/// clé a changé, ou la crée ; renvoie son indice.
///
/// Sert aux caches des décorations de fenêtre, qui gardent une entrée par
/// scale : une fenêtre à cheval sur deux écrans de densités différentes est
/// rendue deux fois par trame, une fois par sortie, et ne doit pas
/// redessiner sa barre de titre à chaque passage. `same_scale` dit quelle
/// entrée correspond au scale courant ; la clé complète dit si elle est encore
/// valable.
///
/// `draw` est une fermeture (une fonction anonyme qui capture des variables
/// de son contexte), de type `impl FnOnce() -> Pixmap` : elle n'est appelée
/// que si un dessin est nécessaire, ce qui évite de dessiner pour rien.
/// `FnOnce` signifie qu'elle peut n'être appelée qu'une fois ; `Fn` (pour
/// `same_scale`) qu'elle peut l'être autant qu'on veut sans rien modifier.
/// La contrainte `K: PartialEq + Clone` exige que la clé soit comparable
/// (`!=`) et copiable (`clone()`).
fn upsert<K: PartialEq + Clone>(
    cache: &mut Vec<Cached<K>>,
    same_scale: impl Fn(&K) -> bool,
    key: &K,
    draw: impl FnOnce() -> Pixmap,
) -> usize {
    // `match` examine les deux cas possibles d'une `Option` : une entrée pour
    // ce scale existe déjà (on la redessine seulement si la clé a changé), ou
    // non (on l'ajoute en fin de liste). Le compilateur refuse un `match` qui
    // oublierait un cas.
    match cache.iter().position(|c| same_scale(&c.key)) {
        Some(i) => {
            if cache[i].key != *key {
                cache[i] = cached(key.clone(), &draw());
            }
            i
        }
        None => {
            cache.push(cached(key.clone(), &draw()));
            cache.len() - 1
        }
    }
}

/// Rendu d'une tuile (avec cache par scale).
///
/// Produit le pixmap d'une tuile carrée (côté logique `theme.tile_size`) au
/// scale demandé, selon ce qu'elle représente ([`TileSource`]). Cette
/// fonction dessine toujours ; ce sont les appelants qui gardent le résultat
/// en cache et ne l'appellent que si la clé a changé.
///
/// L'icône occupe les trois quarts de la tuile ; sa taille en pixels
/// physiques est calculée ici pour que le chargeur d'icônes choisisse la
/// meilleure résolution disponible (ou rastérise le SVG à la bonne taille).
fn tile_pixmap(state: &mut Waystep, content: TileSource, scale: f64) -> Pixmap {
    let icon_px = (state.theme.tile_size * 0.75 * scale).round() as u32;
    // On emprunte séparément trois champs de `state` : le thème et les
    // icônes en lecture, le moteur de texte en écriture (il garde un cache
    // de glyphes). Rust autorise ces emprunts simultanés car ils portent sur
    // des champs distincts ; emprunter `state` entier en écriture
    // l'interdirait.
    let theme = &state.theme;
    let text = &mut state.text;
    let icons = &state.icons;
    match content {
        // Tuile principale du dock : logo de la distribution s'il est
        // installé, sinon le logo dessiné par Waystep.
        TileSource::Logo => match distro_logo(theme, icons, icon_px) {
            Some(i) => waystep_render::tile(theme, text, scale, TileContent::Icon(&i)),
            None => waystep_render::tile(theme, text, scale, TileContent::Logo),
        },
        // Le Clip affiche le numéro et le nom du bureau courant (nom traduit
        // par `i18n` s'il s'agit d'un nom par défaut).
        TileSource::Clip => {
            let index = state.current_workspace;
            let name = state
                .workspaces
                .get(index)
                .map(|w| crate::i18n::workspace_name(&w.name))
                .unwrap_or_default();
            waystep_render::tile(
                theme,
                text,
                scale,
                TileContent::Clip {
                    number: index + 1,
                    name: &name,
                },
            )
        }
        TileSource::App {
            icon: name,
            fallback,
        } => {
            // Nom d'icône explicite d'abord, puis recherche par application
            // (fichier .desktop, variantes du nom).
            let loaded = name
                .as_deref()
                .and_then(|n| icons.load(n, icon_px))
                .or_else(|| icons.load_for_app(&fallback, icon_px));
            // Sans icône trouvée, la tuile montre les initiales du nom.
            match loaded {
                Some(i) => waystep_render::tile(theme, text, scale, TileContent::Icon(&i)),
                None => {
                    let label = icon::initials(&fallback);
                    waystep_render::tile(theme, text, scale, TileContent::Label(&label))
                }
            }
        }
    }
}

/// Logo de la distribution du thème, tel qu'installé sur le système : ses
/// noms d'icône connus, puis — si c'est la distribution qui tourne — le
/// `LOGO=` d'os-release et `distributor-logo`. Aucun logo n'est livré avec
/// Waystep.
///
/// Renvoie `None` si le thème n'est pas lié à une distribution ou si aucune
/// icône candidate n'est installée.
fn distro_logo(theme: &waystep_render::Theme, icons: &icon::IconFinder, px: u32) -> Option<Pixmap> {
    // L'opérateur `?` appliqué à une `Option` renvoie immédiatement `None`
    // depuis la fonction si la valeur est absente ; sinon il en extrait le
    // contenu. Il remplace un `if … == null return`.
    let id = theme.distro_id?;
    let os = os_release();
    let running = os.0.as_deref() == Some(id);
    // Itérateurs chaînés : on construit, sans liste intermédiaire, la suite
    // des noms candidats (ceux du thème, puis, seulement si le thème
    // correspond à la distribution installée, le `LOGO=` d'os-release et
    // `distributor-logo`). `bool::then_some` donne `Some(x)` si vrai, `None`
    // sinon ; `chain` sur une `Option` ajoute zéro ou un élément.
    // `find_map` s'arrête au premier nom dont l'icône se charge.
    theme
        .logo_icons
        .iter()
        .copied()
        .chain(running.then_some(os.1.as_deref()).flatten())
        .chain(running.then_some("distributor-logo"))
        .find_map(|name| icons.load(name, px))
}

/// (`ID`, `LOGO`) de `/etc/os-release` (ou `/usr/lib/os-release`), lus une fois.
///
/// La tuile du logo est redessinée à chaque changement de scale ; inutile de
/// relire le fichier à chaque fois. `OnceLock` est une cellule globale
/// initialisée au premier accès (par la fermeture passée à `get_or_init`),
/// puis lue sans coût. La durée de vie `'static` du résultat dit que la
/// référence reste valable jusqu'à la fin du programme, ce qui est vrai
/// pour une variable `static`.
fn os_release() -> &'static (Option<String>, Option<String>) {
    static OS: std::sync::OnceLock<(Option<String>, Option<String>)> = std::sync::OnceLock::new();
    OS.get_or_init(|| {
        let text = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        parse_os_release(&text)
    })
}

/// Extrait `ID` et `LOGO` du texte d'un fichier os-release (format
/// `CLÉ=valeur`, valeur éventuellement entre guillemets simples ou doubles).
/// Séparée de [`os_release`] pour pouvoir être testée sans fichier.
fn parse_os_release(text: &str) -> (Option<String>, Option<String>) {
    // La fermeture `get` cherche la première ligne `key=…` ; `strip_prefix`
    // renvoie `None` si la ligne ne commence pas par le préfixe, et `?` passe
    // alors à la ligne suivante. Le double `strip_prefix` évite qu'`ID`
    // corresponde à `ID_LIKE`. Une valeur vide compte comme absente.
    let get = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix('=')?;
            let v = v.trim().trim_matches('"').trim_matches('\'');
            (!v.is_empty()).then(|| v.to_owned())
        })
    };
    (get("ID"), get("LOGO"))
}

/// Tuile d'un lanceur (un tiroir sans icône montre ses initiales).
///
/// Le nom de repli sert à chercher une icône par application, puis à
/// former les initiales : premier mot de la commande, sinon nom du tiroir.
fn launcher_source(l: &waystep_config::Launcher) -> TileSource {
    TileSource::App {
        icon: l.icon.clone(),
        fallback: l
            .command
            .first()
            .cloned()
            .or_else(|| l.drawer.as_ref().map(|d| d.name.clone()))
            .unwrap_or_default(),
    }
}

/// Clé de cache d'une icône de rangée : (identité, lancée, cachée).
///
/// Contrairement aux autres caches, rangés dans l'objet qu'ils dessinent,
/// celui des rangées (Clip, tiroirs) est une table partagée indexée par
/// cette clé (voir `rows::RowCache`) : deux éléments identiques partagent
/// le même tampon, et un élément qui change d'état (lancé, caché) obtient
/// une autre entrée. L'identité d'un lanceur combine son icône, sa commande
/// et son tiroir ; une application attirée est préfixée par `@`.
fn row_key(state: &Waystep, item: &crate::rows::RowItem) -> (String, bool, bool) {
    let id = item.window_id().to_lowercase();
    let ident = match item {
        crate::rows::RowItem::Launcher(l) => format!(
            "{}|{}|{}",
            l.icon.as_deref().unwrap_or_default(),
            l.command.join(" "),
            l.drawer
                .as_ref()
                .map(|d| d.name.as_str())
                .unwrap_or_default()
        ),
        crate::rows::RowItem::Attracted(id) => format!("@{id}"),
    };
    let running = !id.is_empty() && !state.app_windows(&id).is_empty();
    (ident, running, running && state.is_hidden(&id))
}

/// Ce qu'une tuile représente, donc comment [`tile_pixmap`] la dessine.
///
/// Une `enum` Rust est un type somme : une valeur est exactement l'une des
/// variantes, et chaque variante peut porter ses propres données (ici
/// `App` porte un nom d'icône facultatif et un nom de repli).
enum TileSource {
    /// Tuile principale du dock (logo).
    Logo,
    /// Tuile du Clip (bureau courant).
    Clip,
    /// Application : `icon` est un nom d'icône explicite (configuration),
    /// `fallback` l'identifiant ou la commande servant à chercher une icône
    /// ou, à défaut, à former des initiales.
    App {
        icon: Option<String>,
        fallback: String,
    },
}

/// Liste complète des éléments à rendre pour `output`, du premier plan vers
/// l'arrière-plan (le curseur exclu, voir [`cursor_elements`]).
///
/// Appelée à chaque trame par les backends et par la capture d'écran.
/// Elle prend `state` en `&mut` car elle met à jour les caches de pixmaps au
/// passage : le dessin est paresseux, fait au moment où un élément est
/// demandé et seulement si sa clé a changé.
///
/// Ordre produit (de l'avant vers l'arrière) :
/// 1. bulle d'aide, sélecteur Alt-Tab, menus, tuile en cours de glisser,
///    aperçu d'ancrage ;
/// 2. surfaces layer-shell `Overlay`, fenêtres au-dessus du dock (jusqu'à
///    la plus haute fenêtre plein écran), puis `Top` ;
/// 3. sur la sortie principale seulement : dock, dock-apps, rangées
///    ouvertes, appicons des applications, appicons des miniatures ;
/// 4. autres fenêtres, puis layer-shell `Bottom` et `Background`.
///
/// Session verrouillée : seule la surface de verrouillage est rendue.
///
/// `R::TextureId: Send + Clone + 'static` est une contrainte exigée par
/// Smithay sur le type de texture du moteur : transférable entre threads,
/// copiable, et sans référence empruntée à durée limitée.
pub fn output_elements<R>(
    state: &mut Waystep,
    renderer: &mut R,
    output: &Output,
) -> Vec<WaystepElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    // Étape 0 : paramètres de la sortie. La première sortie de l'espace est
    // la sortie « principale », la seule qui porte le dock et les appicons.
    // `let … else` : si la sortie n'a pas (ou plus) de place dans l'espace,
    // on sort immédiatement avec une liste vide ; sinon `out_geo` reçoit la
    // géométrie.
    let scale = output.current_scale().fractional_scale();
    let Some(out_geo) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let output_loc = out_geo.loc;
    let primary = state.space.outputs().next() == Some(output);
    let tile = state.theme.tile_size.round() as i32;
    let mut elements = Vec::new();

    // Applications lancées sans tuile : leur rangée d'appicons.
    if primary {
        state.refresh_app_icons();
    }

    // Session verrouillée : seulement la surface de verrouillage (ou rien).
    // Le protocole ext-session-lock exige qu'aucun autre contenu ne soit
    // visible ; sans surface de verrouillage, l'écran reste à la couleur de
    // fond. `render_elements_from_surface_tree` parcourt la surface et ses
    // sous-surfaces et produit un élément par tampon.
    if state.is_locked() {
        if let Some(lock) = state.lock_surface_for(output) {
            elements.extend(
                render_elements_from_surface_tree(
                    renderer,
                    lock.wl_surface(),
                    (0, 0),
                    Scale::from(scale),
                    1.0,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(WaystepElement::Surface),
            );
        }
        return elements;
    }

    // Bulle d'aide, devant tout.
    // Son cache a pour clé le seul scale : le texte, lui, ne change pas sans
    // que `hover` remplace toute la bulle (et donc vide son cache). Le texte
    // est cloné avant de dessiner, car on ne peut pas garder un emprunt sur
    // `state.hover` tout en empruntant `state.text` en écriture.
    let balloon_rect = state.hover.balloon.as_ref().map(|b| {
        Rectangle::<i32, Logical>::new(
            b.at,
            (b.width, waystep_render::BALLOON_HEIGHT as i32).into(),
        )
    });
    if let Some(rect) = balloon_rect.filter(|r| r.overlaps(out_geo)) {
        let stale = state
            .hover
            .balloon
            .as_ref()
            .is_some_and(|b| b.cache.as_ref().is_none_or(|c| c.key != scale));
        if stale {
            let label = state
                .hover
                .balloon
                .as_ref()
                .map(|b| b.text.clone())
                .unwrap_or_default();
            let p = waystep_render::balloon(
                &state.theme,
                &mut state.text,
                scale,
                rect.size.w as f64,
                &label,
            );
            if let Some(b) = state.hover.balloon.as_mut() {
                b.cache = Some(cached(scale, &p));
            }
        }
        if let Some(c) = state.hover.balloon.as_ref().and_then(|b| b.cache.as_ref()) {
            elements.extend(element(
                renderer,
                c,
                rect.loc,
                output_loc,
                (rect.size.w, rect.size.h),
                scale,
            ));
        }
    }

    // Sélecteur de fenêtres (Alt-Tab), devant tout.
    // Il n'apparaît que sur la sortie où il a été ouvert. Sa clé est
    // (fenêtre sélectionnée, scale) : changer de sélection redessine le
    // panneau entier, tuiles comprises. `range` est la tranche de fenêtres
    // visibles quand elles ne tiennent pas toutes sur une ligne.
    if state.switcher.as_ref().and_then(|s| s.output.as_ref()) == Some(output) {
        if let Some((rect, range)) = state.switcher_layout() {
            let index = state.switcher.as_ref().map_or(0, |s| s.index);
            let key = (index, scale);
            let stale = state
                .switcher
                .as_ref()
                .is_none_or(|s| s.cache.as_ref().is_none_or(|c| c.key != key));
            if stale {
                let windows: Vec<smithay::desktop::Window> = state
                    .switcher
                    .as_ref()
                    .map(|s| s.windows[range.clone()].to_vec())
                    .unwrap_or_default();
                let tiles: Vec<Pixmap> = windows
                    .iter()
                    .map(|w| {
                        let (title, app_id) = title_and_app_id(w);
                        let source = TileSource::App {
                            icon: None,
                            fallback: if app_id.is_empty() { title } else { app_id },
                        };
                        tile_pixmap(state, source, scale)
                    })
                    .collect();
                let title = state.switcher_title();
                let p = waystep_render::switch_panel(
                    &state.theme,
                    &mut state.text,
                    scale,
                    &tiles,
                    index - range.start,
                    &title,
                );
                if let Some(s) = state.switcher.as_mut() {
                    s.cache = Some(cached(key, &p));
                }
            }
            if let Some(c) = state.switcher.as_ref().and_then(|s| s.cache.as_ref()) {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (rect.size.w, rect.size.h),
                    scale,
                ));
            }
        }
    }

    // Menus de Waystep, devant tout le reste (le plus profond d'abord).
    // `state.menus` est la pile des menus ouverts (racine puis sous-menus) ;
    // on la parcourt à l'envers pour mettre le dernier sous-menu au premier
    // plan. La boucle est faite par indice plutôt que par itérateur, parce
    // que le corps a besoin de `state` en écriture (moteur de texte, cache
    // du menu) en même temps qu'il lit le menu.
    for i in (0..state.menus.len()).rev() {
        let rect = state.menus[i].rect;
        if !rect.overlaps(out_geo) {
            continue;
        }
        let key = (state.menus[i].highlighted, state.menus[i].scroll, scale);
        if state.menus[i].cache.as_ref().is_none_or(|c| c.key != key) {
            let view = state.menus[i].view();
            let p = waystep_render::menu(
                &state.theme,
                &mut state.text,
                scale,
                rect.size.w as f64,
                &view,
            );
            state.menus[i].cache = Some(cached(key, &p));
        }
        if let Some(c) = state.menus[i].cache.as_ref() {
            elements.extend(element(
                renderer,
                c,
                rect.loc,
                output_loc,
                (rect.size.w, rect.size.h),
                scale,
            ));
        }
    }

    // Tuile ou appicon qu'on fait glisser vers le dock, devant tout.
    // Le glisser ne redessine rien : il réutilise le tampon déjà en cache
    // de l'objet d'origine, simplement placé à la position du pointeur
    // (`drag.at`). `if let` exécute le bloc seulement si l'`Option` contient
    // une valeur, en la nommant au passage.
    if let Some(drag) = state.dock_drag.clone() {
        let dragged = match &drag.source {
            crate::dock::DragSource::Tile(i) => state
                .dock
                .get(*i)
                .and_then(|t| t.cache.as_ref())
                .and_then(|c| element(renderer, c, drag.at, output_loc, (tile, tile), scale)),
            crate::dock::DragSource::Row(row, k) => state
                .row_items(*row)
                .get(*k)
                .map(|item| row_key(state, item))
                .and_then(|key| state.row_cache.get(&key))
                .and_then(|c| element(renderer, c, drag.at, output_loc, (tile, tile), scale)),
            crate::dock::DragSource::AppIcon(w) => state
                .miniaturized
                .iter()
                .find(|m| &m.window == w)
                .and_then(|m| m.cache.as_ref())
                .and_then(|c| element(renderer, c, drag.at, output_loc, (tile, tile), scale)),
        };
        elements.extend(dragged);
    }

    // Aperçu d'ancrage, devant les fenêtres.
    // Le rectangle montrant où une fenêtre sera ancrée est fait de
    // plusieurs aplats de couleur (`parts`), rendus en éléments unis : pas de
    // texture à téléverser.
    if state.snap_preview.rect.is_some_and(|r| r.overlaps(out_geo)) {
        for (buffer, at) in state.snap_preview.parts() {
            let loc: Point<i32, Physical> = (at - output_loc).to_physical_precise_round(scale);
            elements.push(WaystepElement::Solid(SolidColorRenderElement::from_buffer(
                buffer,
                loc,
                scale,
                1.0,
                Kind::Unspecified,
            )));
        }
    }

    // De l'avant vers l'arrière : les fenêtres au-dessus du dock (plein écran),
    // le dock et les appicons, puis les autres fenêtres.
    // `space.elements()` va du bas vers le haut de la pile ; `rev()` l'inverse.
    // Les fenêtres sont clonées dans un `Vec` (un `Window` Smithay est un
    // pointeur partagé, le clone est léger) pour libérer l'emprunt de
    // `state.space` pendant qu'on modifie les caches de `state`. Les
    // surfaces layer-shell (barres, fonds d'écran fournis par des clients)
    // s'intercalent selon leur niveau : `Overlay` et `Top` au-dessus,
    // `Bottom` et `Background` en dessous des fenêtres.
    let focused = state.focused_window().and_then(|w| toplevel_surface(&w));
    let windows: Vec<_> = state.space.elements().rev().cloned().collect();
    let (above, below) = windows.split_at(state.windows_above_dock());
    layer_elements(
        state,
        renderer,
        output,
        Layer::Overlay,
        scale,
        &mut elements,
    );
    for window in above {
        window_elements(
            state,
            renderer,
            window,
            out_geo,
            scale,
            focused.as_ref(),
            &mut elements,
        );
    }

    layer_elements(state, renderer, output, Layer::Top, scale, &mut elements);

    if primary {
        // Dock.
        // La clé de chaque tuile est (scale, `shown`), où `shown` vaut le
        // numéro du bureau courant pour le Clip, et 1 ou 0 (lancée ou non)
        // pour un lanceur. Le `match` avec garde (`_ if …`) teste d'abord le
        // cas du Clip avant de regarder le lanceur. `bool as usize` donne 0
        // ou 1.
        let running = state.running_ids();
        for i in 0..state.dock.len() {
            let shown = match &state.dock[i].launcher {
                _ if state.dock[i].clip => state.current_workspace,
                // Témoin « lancée » : une fenêtre de l'application existe.
                Some(l) => running.contains(&l.window_id().to_lowercase()) as usize,
                None => 0,
            };
            let key = (scale, shown);
            let stale = state.dock[i].cache.as_ref().is_none_or(|c| c.key != key);
            if stale {
                let source = match &state.dock[i].launcher {
                    None if state.dock[i].clip => TileSource::Clip,
                    None => TileSource::Logo,
                    Some(l) => launcher_source(l),
                };
                let mut p = tile_pixmap(state, source, scale);
                if state.dock[i].launcher.is_some() && shown == 1 {
                    waystep_render::running_mark(&mut p, scale);
                }
                state.dock[i].cache = Some(cached(key, &p));
            }
            if let (Some(rect), Some(c)) = (state.dock_tile_rect(i), state.dock[i].cache.as_ref()) {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }

        // Dock-apps : la surface du client par-dessus une tuile vide.
        // Une dock-app est un petit client (horloge, moniteur…) affiché dans
        // une case du dock, après les tuiles de lanceurs. Une seule tuile
        // vide, en cache par scale, sert de fond à toutes. Comme la liste va
        // de l'avant vers l'arrière, la surface du client est ajoutée avant
        // la tuile vide qu'elle recouvre.
        if !state.dockapps.is_empty() && state.empty_tile.as_ref().is_none_or(|c| c.key != scale) {
            let p = waystep_render::tile(&state.theme, &mut state.text, scale, TileContent::Empty);
            state.empty_tile = Some(cached(scale, &p));
        }
        for j in 0..state.dockapps.len() {
            let Some(rect) = state.dock_tile_rect(state.dock.len() + j) else {
                continue;
            };
            let loc: Point<i32, Physical> =
                (rect.loc - output_loc).to_physical_precise_round(scale);
            let Some(surface) = state.dockapps[j].surface() else {
                continue;
            };
            elements.extend(
                render_elements_from_surface_tree(
                    renderer,
                    &surface,
                    loc,
                    Scale::from(scale),
                    1.0,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(WaystepElement::Surface),
            );
            if let Some(c) = state.empty_tile.as_ref() {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }

        // Rangées ouvertes à gauche du dock (Clip, tiroir).
        // Le cache est la table partagée `row_cache` ; la clé décrit l'icône
        // (voir `row_key`), la valeur stockée garde le scale qui l'a
        // produite. Les marques « lancée » (`key.1`) et l'atténuation
        // « cachée » (`key.2`) sont appliquées au pixmap avant mise en cache.
        for row in state.open_rows() {
            let items = state.row_items(row);
            for (k, item) in items.iter().enumerate() {
                let Some(rect) = state.row_rect(row, k) else {
                    continue;
                };
                let key = row_key(state, item);
                let stale = state.row_cache.get(&key).is_none_or(|c| c.key != scale);
                if stale {
                    let source = match item {
                        crate::rows::RowItem::Launcher(l) => launcher_source(l),
                        crate::rows::RowItem::Attracted(id) => TileSource::App {
                            icon: None,
                            fallback: id.clone(),
                        },
                    };
                    let mut p = tile_pixmap(state, source, scale);
                    if key.1 {
                        waystep_render::running_mark(&mut p, scale);
                    }
                    if key.2 {
                        waystep_render::dim(&mut p);
                    }
                    state.row_cache.insert(key.clone(), cached(scale, &p));
                }
                if let Some(c) = state.row_cache.get(&key) {
                    elements.extend(element(
                        renderer,
                        c,
                        rect.loc,
                        output_loc,
                        (tile, tile),
                        scale,
                    ));
                }
            }
        }

        // Appicons des applications lancées sans tuile.
        // Clé (scale, cachée) : une application cachée a son appicon atténuée.
        for j in 0..state.app_icons.len() {
            let id = state.app_icons[j].id.clone();
            let hidden = state.is_hidden(&id);
            let key = (scale, hidden);
            if state.app_icons[j]
                .cache
                .as_ref()
                .is_none_or(|c| c.key != key)
            {
                let mut p = tile_pixmap(
                    state,
                    TileSource::App {
                        icon: None,
                        fallback: id.clone(),
                    },
                    scale,
                );
                if hidden {
                    waystep_render::dim(&mut p);
                }
                state.app_icons[j].cache = Some(cached(key, &p));
            }
            if let (Some(rect), Some(c)) =
                (state.app_icon_rect(j), state.app_icons[j].cache.as_ref())
            {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }

        // Appicons des fenêtres miniaturisées.
        // Clé : le seul scale. L'icône est cherchée d'après l'app_id de la
        // fenêtre, ou son titre si elle n'en a pas.
        for i in 0..state.miniaturized.len() {
            let stale = state.miniaturized[i]
                .cache
                .as_ref()
                .is_none_or(|c| c.key != scale);
            if stale {
                let (title, app_id) = title_and_app_id(&state.miniaturized[i].window);
                let source = TileSource::App {
                    icon: None,
                    fallback: if app_id.is_empty() { title } else { app_id },
                };
                let p = tile_pixmap(state, source, scale);
                state.miniaturized[i].cache = Some(cached(scale, &p));
            }
            if let (Some(rect), Some(c)) =
                (state.appicon_rect(i), state.miniaturized[i].cache.as_ref())
            {
                elements.extend(element(
                    renderer,
                    c,
                    rect.loc,
                    output_loc,
                    (tile, tile),
                    scale,
                ));
            }
        }
    }

    // Arrière-plan : fenêtres ordinaires, puis surfaces layer-shell du bas.
    // Le fond uni (`CLEAR_COLOR`) est appliqué par le backend sous le tout.
    for window in below {
        window_elements(
            state,
            renderer,
            window,
            out_geo,
            scale,
            focused.as_ref(),
            &mut elements,
        );
    }
    layer_elements(state, renderer, output, Layer::Bottom, scale, &mut elements);
    layer_elements(
        state,
        renderer,
        output,
        Layer::Background,
        scale,
        &mut elements,
    );
    elements
}

/// Éléments des surfaces layer-shell d'un niveau, de l'avant vers l'arrière.
///
/// Le protocole wlr-layer-shell permet à un client (barre de tâches, fond
/// d'écran, notification) de placer une surface sur un des quatre niveaux
/// fixes d'une sortie, hors de la pile des fenêtres. `layers_on` donne les
/// surfaces déjà placées ; on convertit leur position en pixels physiques
/// relatifs à la sortie et Smithay produit les éléments (sous-surfaces et
/// popups comprises) grâce au trait `AsRenderElements`.
fn layer_elements<R>(
    state: &Waystep,
    renderer: &mut R,
    output: &Output,
    level: Layer,
    scale: f64,
    elements: &mut Vec<WaystepElement<R>>,
) where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    let Some(out_geo) = state.space.output_geometry(output) else {
        return;
    };
    for placed in state.layers_on(output, level) {
        let loc: Point<i32, Physical> =
            (placed.geometry.loc - out_geo.loc).to_physical_precise_round(scale);
        elements.extend(placed.layer.render_elements::<WaystepElement<R>>(
            renderer,
            loc,
            Scale::from(scale),
            1.0,
        ));
    }
}

/// Éléments d'une fenêtre (cadre compris), ajoutés à `elements`.
///
/// Le cadre (barre de titre en haut, barre de redimensionnement en bas)
/// n'est dessiné que pour les fenêtres à décorations côté serveur (SSD) ;
/// les autres dessinent leurs propres décorations. Une fenêtre enroulée
/// (*shaded*) ne montre que sa barre de titre. Comme pour toute la liste,
/// les éléments du cadre précèdent le contenu de la fenêtre.
///
/// `elements` est passé en `&mut Vec<…>` : la fonction ajoute à la liste
/// de l'appelant au lieu d'en renvoyer une nouvelle, ce qui évite des
/// allocations à chaque fenêtre.
fn window_elements<R>(
    state: &mut Waystep,
    renderer: &mut R,
    window: &smithay::desktop::Window,
    out_geo: Rectangle<i32, Logical>,
    scale: f64,
    focused: Option<&smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
    elements: &mut Vec<WaystepElement<R>>,
) where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    let output_loc = out_geo.loc;
    let Some(loc) = state.space.element_location(window) else {
        return;
    };
    // `window_data` renvoie les données Waystep de la fenêtre, partagées via
    // un `RefCell` : `borrow()` les lit, `borrow_mut()` les modifie. Le
    // `RefCell` vérifie ces emprunts à l'exécution (et non à la compilation),
    // ce qui permet de modifier des données accessibles depuis plusieurs
    // endroits ; un double emprunt en écriture provoquerait un arrêt.
    let shaded = window_data(window).borrow().shaded;
    let ssd = state.decorated(window);

    // Une fenêtre entièrement hors de cette sortie n'y est pas rendue.
    // La zone testée est l'union du cadre (barres comprises) et de la boîte
    // englobante de la fenêtre (popups et ombres comprises).
    let size = window.geometry().size;
    let (th, rh) = state.decoration_heights(window);
    let framed = Rectangle::new(
        (loc.x, loc.y - th).into(),
        (size.w, size.h + th + rh).into(),
    );
    let visible = state
        .space
        .element_bbox(window)
        .map_or(framed, |b| b.merge(framed));
    if !visible.overlaps(out_geo) {
        return;
    }

    // Cadre côté serveur. La barre de titre dépend de la largeur, du titre,
    // du focus et du scale (voir `DecoKey`) ; la barre de redimensionnement,
    // seulement de la largeur et du scale. Chacune a un cache par scale,
    // mis à jour par `upsert`. Le `&mut *data` transforme la garde du
    // `RefCell` en simple référence, pour pouvoir emprunter ses deux caches
    // séparément.
    if ssd {
        if let Some(frame) = state.frame(window) {
            let (title, _) = title_and_app_id(window);
            let key = DecoKey {
                width: frame.title.size.w,
                title,
                focused: focused.is_some() && toplevel_surface(window).as_ref() == focused,
                scale,
            };
            let mut data = window_data(window).borrow_mut();
            let data = &mut *data;
            let ti = upsert(
                &mut data.title_cache,
                |k| k.scale == scale,
                &key,
                || {
                    waystep_render::titlebar(
                        &state.theme,
                        &mut state.text,
                        key.width as f64,
                        scale,
                        &key.title,
                        TitlebarState {
                            focused: key.focused,
                        },
                    )
                },
            );
            elements.extend(element(
                renderer,
                &data.title_cache[ti],
                frame.title.loc,
                output_loc,
                (frame.title.size.w, frame.title.size.h),
                scale,
            ));
            if !shaded {
                let rkey = (frame.resize.size.w, scale);
                let ri = upsert(
                    &mut data.resize_cache,
                    |k| k.1 == scale,
                    &rkey,
                    || waystep_render::resizebar(&state.theme, rkey.0 as f64, scale),
                );
                elements.extend(element(
                    renderer,
                    &data.resize_cache[ri],
                    frame.resize.loc,
                    output_loc,
                    (frame.resize.size.w, frame.resize.size.h),
                    scale,
                ));
            }
        }
    }

    // Contenu de la fenêtre. La géométrie d'une fenêtre peut ne pas
    // commencer au coin de son tampon (ombres dessinées par le client) :
    // on retranche `geometry().loc` pour que la partie utile tombe à la
    // position `loc` de l'espace.
    if !shaded {
        let render_loc: Point<i32, Physical> =
            (loc - window.geometry().loc - output_loc).to_physical_precise_round(scale);
        elements.extend(window.render_elements::<WaystepElement<R>>(
            renderer,
            render_loc,
            Scale::from(scale),
            1.0,
        ));
    }
}

/// Indique à une arborescence de surfaces le scale préféré de la sortie
/// (`wp-fractional-scale-v1` et `wl_surface.preferred_buffer_scale`).
///
/// Deux protocoles coexistent : le scale fractionnaire (1.5, 1.25…) pour
/// les clients qui le gèrent, et le scale entier du cœur de Wayland pour
/// les autres, qui dessinent alors à l'entier supérieur et laissent le
/// compositeur réduire. On envoie les deux à chaque surface de l'arbre
/// (surface principale et sous-surfaces).
pub fn send_preferred_scale(
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    scale: smithay::output::Scale,
    transform: Transform,
) {
    use smithay::wayland::{
        compositor::{send_surface_state, with_surface_tree_downward, TraversalAction},
        fractional_scale::with_fractional_scale,
    };
    let fractional = scale.fractional_scale();
    let integer = scale.integer_scale();
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |surface, states, _| {
            with_fractional_scale(states, |fs| fs.set_preferred_scale(fractional));
            send_surface_state(surface, states, integer, transform);
        },
        |_, _, _| true,
    );
}

/// Comme [`send_preferred_scale`], pour une fenêtre et toutes ses popups.
///
/// `Window::with_surfaces` parcourt déjà toutes les surfaces liées à la
/// fenêtre ; il suffit d'appliquer les deux réglages à chacune.
pub fn send_window_preferred_scale(
    window: &smithay::desktop::Window,
    scale: smithay::output::Scale,
    transform: Transform,
) {
    use smithay::wayland::{
        compositor::send_surface_state, fractional_scale::with_fractional_scale,
    };
    let fractional = scale.fractional_scale();
    let integer = scale.integer_scale();
    window.with_surfaces(|surface, states| {
        with_fractional_scale(states, |fs| fs.set_preferred_scale(fractional));
        send_surface_state(surface, states, integer, transform);
    });
}

/// Éléments du curseur (à placer devant tout le reste) pour le backend TTY.
///
/// En TTY/DRM, Waystep pilote directement la carte graphique et doit donc
/// dessiner lui-même le pointeur (sous winit, c'est le système hôte qui
/// s'en charge). Aussi utilisée par la capture d'écran quand le client
/// demande le curseur. Liste vide si le pointeur n'est pas sur cette sortie
/// ou si le curseur est caché.
///
/// Trois états possibles, fixés par les clients : caché ; une surface
/// fournie par le client (avec son point chaud, *hotspot*, c'est-à-dire le
/// pixel qui « pointe ») ; ou un curseur nommé (« default », « text »…) pris
/// dans le thème de curseurs. Le type `Kind::Cursor` permet au backend de le
/// placer sur un plan matériel dédié quand c'est possible.
pub fn cursor_elements<R>(
    state: &mut Waystep,
    renderer: &mut R,
    output: &Output,
) -> Vec<WaystepElement<R>>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Send + Clone + 'static,
{
    use smithay::input::pointer::{CursorImageAttributes, CursorImageStatus};
    use smithay::utils::IsAlive;

    let Some(out_geo) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let Some(pointer) = state.seat.get_pointer() else {
        return Vec::new();
    };
    let pos = pointer.current_location();
    if !out_geo.to_f64().contains(pos) {
        return Vec::new();
    }
    let scale = output.current_scale().fractional_scale();
    let local = pos - out_geo.loc.to_f64();

    // Un client qui fournissait la surface du curseur a pu se fermer : on
    // revient alors au curseur nommé par défaut.
    if let CursorImageStatus::Surface(surface) = &state.cursor_status {
        if !surface.alive() {
            state.cursor_status = CursorImageStatus::default_named();
        }
    }
    match state.cursor_status.clone() {
        CursorImageStatus::Hidden => Vec::new(),
        // Curseur fourni par le client : le point chaud est rangé dans les
        // données de la surface, derrière un `Mutex` (verrou d'exclusion
        // mutuelle). `lock().unwrap()` prend le verrou et arrête le programme
        // si un autre thread a paniqué en le tenant.
        CursorImageStatus::Surface(surface) => {
            let hotspot = smithay::wayland::compositor::with_states(&surface, |states| {
                states
                    .data_map
                    .get::<std::sync::Mutex<CursorImageAttributes>>()
                    .map(|a| a.lock().unwrap().hotspot)
                    .unwrap_or_default()
            });
            let loc: Point<i32, Physical> =
                (local - hotspot.to_f64()).to_physical(scale).to_i32_round();
            render_elements_from_surface_tree(
                renderer,
                &surface,
                loc,
                Scale::from(scale),
                1.0,
                Kind::Cursor,
            )
            .into_iter()
            .map(WaystepElement::Surface)
            .collect()
        }
        // Curseur nommé : l'image est chargée (et mise en cache par
        // `cursor.rs`) à la taille physique voulue ; son point chaud est en
        // pixels physiques. La taille logique est déduite en divisant par
        // le scale, pour que Smithay ne l'étire pas.
        CursorImageStatus::Named(icon) => {
            let size_px = (crate::cursor::logical_size() as f64 * scale).round() as u32;
            let img = state.cursors.get(icon.name(), size_px);
            let loc: Point<f64, Physical> = local.to_physical(scale)
                - Point::<f64, Physical>::from((img.hotspot.0 as f64, img.hotspot.1 as f64));
            let logical = Size::<i32, Logical>::from((
                (img.size.0 as f64 / scale).round() as i32,
                (img.size.1 as f64 / scale).round() as i32,
            ));
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                loc.to_i32_round::<i32>().to_f64(),
                &img.buffer,
                None,
                Some(Rectangle::from_size(
                    (img.size.0 as f64, img.size.1 as f64).into(),
                )),
                Some(logical),
                Kind::Cursor,
            )
            .ok()
            .map(WaystepElement::Memory)
            .into_iter()
            .collect()
        }
    }
}

/// Après le rendu d'une sortie : frame callbacks et scale préféré pour les
/// fenêtres et les dock-apps qu'elle affiche.
///
/// Un client Wayland qui anime son contenu demande un « frame callback » :
/// une notification « c'est le moment de dessiner la trame suivante ».
/// Le compositeur l'envoie après avoir affiché la trame, ce qui cale le
/// rythme des clients sur celui de l'écran et évite qu'une application
/// cachée dessine pour rien. On en profite pour envoyer le scale préféré,
/// au cas où la sortie de la surface ou son scale aient changé.
///
/// Seules les surfaces visibles sur cette sortie sont notifiées : surface
/// de verrouillage si la session est verrouillée, sinon dock-apps (sortie
/// principale), surfaces layer-shell et fenêtres qui chevauchent la sortie.
/// La fermeture `|_, _| Some(output.clone())` dit à Smithay que la sortie
/// principale de chaque surface est celle-ci.
pub fn post_render(state: &mut Waystep, output: &Output) {
    let scale = output.current_scale();
    let transform = output.current_transform();
    let now = state.start_time.elapsed();
    let primary = state.space.outputs().next() == Some(output);
    if state.is_locked() {
        if let Some(lock) = state.lock_surface_for(output) {
            send_preferred_scale(lock.wl_surface(), scale, transform);
            smithay::desktop::utils::send_frames_surface_tree(
                lock.wl_surface(),
                output,
                now,
                Some(std::time::Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
        // Les écrans ne montrent plus rien d'autre : le client peut le savoir.
        state.confirm_lock(output);
        return;
    }
    if primary {
        for surface in state.dockapps.iter().filter_map(|d| d.surface()) {
            send_preferred_scale(&surface, scale, transform);
            smithay::desktop::utils::send_frames_surface_tree(
                &surface,
                output,
                now,
                Some(std::time::Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
    }
    for level in [Layer::Overlay, Layer::Top, Layer::Bottom, Layer::Background] {
        for placed in state.layers_on(output, level) {
            placed.layer.with_surfaces(|surface, states| {
                use smithay::wayland::{
                    compositor::send_surface_state, fractional_scale::with_fractional_scale,
                };
                with_fractional_scale(states, |fs| {
                    fs.set_preferred_scale(scale.fractional_scale())
                });
                send_surface_state(surface, states, scale.integer_scale(), transform);
            });
            placed
                .layer
                .send_frame(output, now, Some(std::time::Duration::ZERO), |_, _| {
                    Some(output.clone())
                });
        }
    }
    let out_geo = state.space.output_geometry(output);
    for window in state.space.elements() {
        let on_output = match (state.space.element_geometry(window), out_geo) {
            (Some(w), Some(o)) => w.overlaps(o),
            _ => false,
        };
        if !on_output {
            continue;
        }
        send_window_preferred_scale(window, scale, transform);
        window.send_frame(output, now, Some(std::time::Duration::ZERO), |_, _| {
            Some(output.clone())
        });
    }
}

// Tests unitaires. `#[cfg(test)]` ne compile ce module que pour
// `cargo test` ; `use super::*` importe tout le module parent, y compris
// ses fonctions privées. Chaque fonction marquée `#[test]` est exécutée par
// le lanceur de tests, et échoue si un `assert_eq!` n'est pas vérifié.
#[cfg(test)]
mod tests {
    use super::*;

    /// Lecture d'os-release : guillemets doubles ou simples retirés, `ID`
    /// non confondu avec `ID_LIKE`, et `LOGO` absent donné comme `None`.
    #[test]
    fn os_release_fields() {
        let (id, logo) =
            parse_os_release("NAME=\"Arch Linux\"\nID=arch\nID_LIKE=\nLOGO=archlinux-logo\n");
        assert_eq!(id.as_deref(), Some("arch"));
        assert_eq!(logo.as_deref(), Some("archlinux-logo"));
        let (id, logo) = parse_os_release("ID='linuxmint'\nID_LIKE=\"ubuntu debian\"\n");
        assert_eq!(id.as_deref(), Some("linuxmint"));
        assert_eq!(logo, None);
    }

    /// Les noms de thèmes connus de la configuration (`waystep_config`) et
    /// ceux que sait dessiner `waystep_render` sont les mêmes, dans le même
    /// ordre : les deux crates ne peuvent pas diverger sans que ce test
    /// échoue.
    #[test]
    fn themes_match_the_configuration() {
        let names: Vec<&str> = waystep_config::THEMES.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, waystep_render::Theme::NAMES);
    }
}
