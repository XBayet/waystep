# Waystep

Compositeur Wayland en Rust dans l'esprit de Window Maker : dock, appicons,
barres de titre NeXTSTEP, net de 1× à 3× (4K), dock-apps natives HiDPI.

**État : jalon M1.** Utilisable en mode imbriqué ; le mode TTY (plein écran,
sans autre session) est écrit mais **pas encore testé sur du vrai matériel**.
Pas encore d'XWayland ni de dock-apps wm* historiques (jalon M2).

## Fonctionnalités

| Domaine | Ce qui marche |
| --- | --- |
| Fenêtres | Barre de titre Window Maker (miniaturiser, titre, fermer), barre de redimensionnement à poignées, placement en cascade, focus à l'ouverture |
| Souris | Glisser la barre de titre, **double-clic = enrouler (shade)**, Alt + glisser n'importe où, redimensionner par les poignées |
| Dock | Colonne au bord droit, tuile d'en-tête, lanceurs (double-clic), icônes du thème freedesktop |
| Appicons | Fenêtres miniaturisées en bas à gauche, double-clic pour restaurer |
| Dock-apps | Protocole `waystep-dockapp-v1`, SDK `waystep-dockapp`, horloge `waystep-clock` |
| HiDPI | Scale par sortie (entier ou fractionnaire), scale automatique selon la densité en TTY |
| Backends | `winit` (imbriqué, testé), `tty` (DRM/KMS + libinput + libseat, non testé sur matériel) |

Les applications qui gèrent `xdg-decoration` (foot, Qt, Firefox…) reçoivent
les décorations Waystep ; les autres (GTK) gardent les leurs.

## Compiler

Arch Linux :

```sh
sudo pacman -S --needed rust wayland libxkbcommon libinput mesa seatd systemd-libs
cargo build --release
```

Debian / Ubuntu : `libwayland-dev libxkbcommon-dev libudev-dev libinput-dev libgbm-dev libseat-dev libegl-dev libgles-dev`.

Les binaires produits : `target/release/waystep` (compositeur) et
`target/release/waystep-clock` (dock-app). Waystep cherche ses dock-apps
d'abord à côté de son exécutable, puis dans le `PATH`.

## Lancer

**Imbriqué**, dans une session X11 ou Wayland existante (le plus sûr pour essayer) :

```sh
./target/release/waystep
```

**Plein écran**, depuis une console texte (Ctrl+Alt+F3, connecté) :

```sh
./target/release/waystep --backend tty
```

Requis : `XDG_RUNTIME_DIR` (session logind) et l'accès au siège (logind ou
`seatd`, utilisateur dans le groupe `seat` avec seatd). Ctrl+Alt+F1…F12 change
de console ; `Super+Shift+E` quitte. Variables utiles : `WAYSTEP_DRM_DEVICE`
(GPU à utiliser), `XCURSOR_THEME`, `XCURSOR_SIZE`, `RUST_LOG=waystep=debug`.

Autres options : `--check-config`, `-c <programme>`, `--config <fichier>`.

## Configuration

`~/.config/waystep/waystep.kdl`. Sans fichier, la configuration par défaut
[`default.kdl`](crates/waystep-config/src/default.kdl) s'applique.

```kdl
terminal "foot"
autostart "waybar"

binds {
    "Super+Return" { terminal; }
    "Super+Q" { close; }
    "Super+Shift+E" { quit; }
    "Super+D" { spawn "fuzzel"; }
}

dock {
    launcher "foot" icon="utilities-terminal"
    launcher "firefox"
    dockapp "waystep-clock"
}

// Scale par sortie ; "winit" = la fenêtre en mode imbriqué.
output "DP-1" { scale 1.5; }
output "winit" { scale 2.0; }
```

En mode imbriqué, la session hôte peut capter certains raccourcis `Super` :
utilisez alors des combinaisons `Ctrl+Alt`.

## Écrire une dock-app

```rust
use std::time::Duration;
use waystep_dockapp::{tiny_skia::{Color, Pixmap}, DockApp};

struct Gris;
impl DockApp for Gris {
    fn app_id(&self) -> String { "gris".into() }
    fn draw(&mut self, canvas: &mut Pixmap, _scale: f64) {
        canvas.fill(Color::from_rgba8(90, 90, 90, 255));
    }
    fn interval(&self) -> Option<Duration> { Some(Duration::from_secs(5)) }
}
fn main() { waystep_dockapp::run(Gris).unwrap(); }
```

Le pixmap est fourni à la résolution physique (128×128 à 2×) : dessinez en
vectoriel avec `scale`, rien n'est agrandi après coup. Le protocole est sous
licence MIT ([`protocols/waystep-dockapp-v1.xml`](protocols/waystep-dockapp-v1.xml)).

## Tests

```sh
cargo test --workspace
scripts/smoke.sh    # 30 vérifications de bout en bout sous Xvfb, scale 1 et 2
```

Dépendances du test fumée : Xvfb, xdotool, foot, ImageMagick.

## Structure

| Crate | Rôle | Licence |
| --- | --- | --- |
| `waystep` | Le compositeur | GPL-3.0-or-later |
| `waystep-config` | Configuration KDL | GPL-3.0-or-later |
| `waystep-render` | Dessin des cadres, tuiles, icônes (tiny-skia, cosmic-text, resvg) | GPL-3.0-or-later |
| `waystep-protocols` | Liaisons du protocole `waystep-dockapp-v1` | MIT |
| `waystep-dockapp` | SDK des dock-apps | GPL-3.0-or-later |
| `dockapps/clock` | Dock-app horloge | GPL-3.0-or-later |

## Licence

GPL-3.0-or-later, sauf `waystep-protocols` (MIT). Le compositeur dérive de
l'exemple `smallvil` et du backend `udev` d'anvil (Smithay, MIT) : voir [NOTICE](NOTICE).
