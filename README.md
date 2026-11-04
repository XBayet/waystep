# Waystep

Compositeur Wayland en Rust dans l'esprit de Window Maker : dock, clip, appicons,
thèmes NeXTSTEP, net de 1× à 3× (4K), avec XWayland et les dock-apps wm*.

**État : jalon M0 (squelette).** Waystep tourne imbriqué dans une session
existante (backend winit). Rien de ce qui fait Window Maker (décorations, dock)
n'est encore là : c'est le jalon M1.

## Ce que fait M0

- Compositeur Wayland imbriqué (Smithay 0.7, rendu GLES), `xdg-shell`, popups.
- Placement des nouvelles fenêtres en cascade, focus à l'ouverture.
- Déplacement par **Alt + glisser**, déplacement et redimensionnement demandés par le client.
- Configuration KDL avec raccourcis : `terminal`, `spawn`, `close`, `quit`.

## Compiler

Arch Linux :

```sh
sudo pacman -S --needed rust wayland libxkbcommon libinput mesa seatd systemd-libs
cargo build --release
```

Debian / Ubuntu : `libwayland-dev libxkbcommon-dev libudev-dev libinput-dev libgbm-dev libseat-dev libegl-dev libgles-dev`.

## Lancer

Depuis une session X11 ou Wayland existante :

```sh
./target/release/waystep               # ouvre le terminal configuré (foot par défaut)
./target/release/waystep -c weston-terminal
./target/release/waystep --check-config
```

Les clients lancés depuis Waystep s'y affichent (`WAYLAND_DISPLAY` est positionné).

## Configuration

`~/.config/waystep/waystep.kdl` (ou `$XDG_CONFIG_HOME/waystep/waystep.kdl`).
Sans fichier, la configuration par défaut [`default.kdl`](crates/waystep-config/src/default.kdl) s'applique.

```kdl
terminal "foot"
autostart "waybar"

binds {
    "Super+Return" { terminal; }
    "Super+Q" { close; }
    "Super+Shift+E" { quit; }
    "Super+D" { spawn "fuzzel"; }
}
```

Modificateurs : `Super`, `Ctrl`, `Alt`, `Shift`. Touches : noms de keysyms XKB.

> En mode imbriqué, la session hôte peut intercepter certains raccourcis `Super`.
> Si un raccourci ne réagit pas, essayez une combinaison `Ctrl+Alt`.

## Tests

```sh
cargo test
scripts/smoke.sh    # test de bout en bout sous Xvfb (Xvfb, xdotool, foot, ImageMagick)
```

## Structure

| Crate | Rôle |
| --- | --- |
| `waystep` | Le compositeur |
| `waystep-config` | Lecture et validation de la configuration KDL |

## Licence

GPL-3.0-or-later. Le compositeur dérive de l'exemple `smallvil` de Smithay (MIT) : voir [NOTICE](NOTICE).
