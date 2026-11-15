# Waystep

Compositeur Wayland en Rust dans l'esprit de Window Maker : dock, appicons,
barres de titre NeXTSTEP, net de 1× à 3× (4K), dock-apps natives HiDPI.

**État : jalon M2.** Utilisable en mode imbriqué ; le mode TTY (plein écran,
sans autre session) est écrit mais **pas encore testé sur du vrai matériel**.

## Fonctionnalités

| Domaine | Ce qui marche |
| --- | --- |
| Fenêtres | Barre de titre Window Maker (miniaturiser, titre, fermer), barre de redimensionnement à poignées, placement intelligent hors du dock (ou cascade, centré), maximisation dans la zone utile, **ancrage aux bords (edge tiling)** : une fenêtre lâchée contre le bord gauche ou droit prend la moitié de l'écran, dans un coin le quart, en haut tout l'écran (aperçu pendant le glisser, bords « tuilés » signalés au client, taille d'origine rendue dès qu'on la redéplace ; aussi au clavier `snap "left"`… et dans le menu de fenêtre « Ancrer » ; désactivable : `edge-snapping #false`), plein écran par-dessus le dock, menus des applications (popup grabs), focus à l'ouverture ; **attraction des bords** (une fenêtre déplacée se colle aux bords de l'écran et des autres fenêtres, `edge-resistance`) et **changement de bureau en poussant une fenêtre au bord** (`edge-workspace-delay`) ; menu de fenêtre « Options » : toujours au-dessus, toujours en dessous, sur tous les bureaux |
| Focus | Au clic ou **au survol** (`focus-mode "sloppy"`, premier plan différé `raise-delay`), **Alt-Tab** : sélecteur de fenêtres (icônes et titre, Alt+Maj+Tab en arrière, Échap annule) ; **coins actifs** (`hot-corners`) ; **bulles d'aide** au survol des icônes et des titres tronqués |
| Menus | **Clic droit sur le bureau : menu racine** (configurable, sous-menus, applications installées par catégorie d'après les fichiers `.desktop`), **clic du milieu : liste des fenêtres**, clic droit sur une barre de titre : menu de fenêtre (maximiser, plein écran, miniaturiser, enrouler, fermer, tuer) ; souris ou clavier (flèches, Entrée, Échap) ; un menu plus haut que l'écran défile (flèches survolées, molette, clavier) |
| Bureaux | Bureaux virtuels nommés, Clip (sous le logo du dock : numéro et nom du bureau, coins fléchés vers les bureaux voisins, clic droit : menu des bureaux ; **icônes retenues par bureau**, à sa gauche — y glisser une appicon ou une tuile —, double-clic pour les replier, option « Attirer les icônes » des applications ouvertes sur le bureau), raccourcis `workspace N` / `move-to-workspace N` / `workspace-next` / `workspace-previous`, « Déplacer vers » dans le menu de fenêtre, liste des fenêtres de tous les bureaux |
| Souris | Glisser la barre de titre, **double-clic = enrouler (shade)**, Alt + glisser n'importe où, redimensionner par les poignées |
| Dock | Colonne au bord droit (nouvelle colonne quand l'écran est plein), tuile d'en-tête, lanceurs (double-clic), icônes du thème freedesktop et des fichiers `.desktop` ; **interactif** : glisser une appicon sur le dock (ou « Garder dans le dock » du menu de fenêtre) ancre l'application, glisser une tuile la déplace, hors du dock la retire, clic droit : Lancer / Cacher / Retirer ; témoin « lancée » ; **tiroirs** (clic droit → « Nouveau tiroir », clic pour ouvrir la rangée de ses lanceurs, y glisser des icônes) ; contenu, Clip et bureau courant retenus dans `state.kdl` |
| Window Maker | **`waystep import-wmaker`** reprend `~/GNUstep/Defaults` (placement, focus, attraction des bords, bureaux liés, raccourcis, menu racine, dock, Clip, noms des bureaux), automatiquement au premier lancement s'il n'y a pas encore de configuration ; les fichiers de Window Maker ne sont jamais modifiés |
| Sécurité | `wp-security-context-v1` : les applications isolées (Flatpak) ne voient ni le verrouillage, ni les captures d'écran, ni le réglage des écrans, ni layer-shell, ni les barres des tâches, ni les dock-apps ; les programmes non isolés sont de confiance (même modèle que niri) |
| Appicons | **Une par application lancée sans tuile** (double-clic : au premier plan ; clic droit : Lancer, Cacher / Montrer, Cacher les autres, Garder dans le dock, Fermer les fenêtres ; à glisser sur le dock, le Clip ou un tiroir), puis les fenêtres miniaturisées, en bas à gauche, double-clic pour restaurer ; le bouton « réduire » des applications GTK y mène aussi |
| Layer-shell | `wlr-layer-shell` : barres (waybar) dont la zone exclusive réduit la zone utile et décale le dock, fonds d'écran (swaybg), notifications, lanceurs (fuzzel, wofi) avec clavier exclusif, menus des barres |
| Session | Verrouillage `ext-session-lock` (swaylock) : rien d'autre n'est affiché ni ne reçoit d'entrées, raccourcis inactifs, l'écran reste masqué si le verrouilleur meurt ; inactivité `ext-idle-notify` (swayidle) ; inhibition de la veille `idle-inhibit` ; captures `wlr-screencopy` (grim, y compris une zone ; refusées pendant le verrouillage) ; barres des tâches `wlr-foreign-toplevel-management` (waybar : activer, fermer, miniaturiser, maximiser, plein écran) et `ext-foreign-toplevel-list` ; réglage des écrans `wlr-output-management` (wlr-randr, kanshi : résolution propre à chaque écran, rotation paysage/portrait, échelle, position ; extinction d'un écran pas encore prise en charge) et mêmes réglages dans la configuration |
| XWayland | Applications X11 gérées comme les autres (cadre, placement, focus clavier, maximisation, plein écran, bureaux, barres des tâches), menus X11 ; **dock-apps Window Maker d'origine** (wmclock…) rangées dans le dock comme les natives |
| Préférences | **`waystep-prefs`** (l'équivalent de WPrefs.app, menu racine → Préférences) : écrans (résolution, orientation paysage/portrait, échelle, position — appliqués avec retour automatique sans confirmation sous 15 s), clavier (dispositions et variantes XKB, disposition secondaire, Compose, répétition), langue de Waystep et locale des applications (LANG, LC_*), imprimantes (CUPS : liste, imprimante par défaut, ouverture de l'outil du système), placement, bureaux, dock, terminal, thème d'icônes, thème d'apparence (métal brossé d'Enlightenment DR16), XWayland. Tout est enregistré dans `waystep.kdl` (commentaires conservés) et appliqué à chaud ; aussi en ligne de commande (`waystep-prefs set keyboard.layout fr`) |
| Dock-apps | Protocole `waystep-dockapp-v1`, SDK `waystep-dockapp`, trente-quatre dock-apps livrées (voir plus bas) |
| Dock-apps | Protocole `waystep-dockapp-v1`, SDK `waystep-dockapp`, trente et une dock-apps livrées (voir plus bas) |
| Dock-apps | Protocole `waystep-dockapp-v1`, SDK `waystep-dockapp`, vingt-huit dock-apps livrées (voir plus bas) |
| Thèmes | NeXT (défaut), métal brossé (Enlightenment DR16), et aux couleurs de **Fedora, Debian, Ubuntu, Linux Mint, Manjaro, Arch Linux** (palettes inspirées de leurs sites et chartes ; la tuile d'en-tête du dock montre le logo de la distribution **tel qu'installé sur le système** — aucun logo n'est livré avec Waystep —, sinon celui de Waystep). Choix dans le menu racine → Réglages → Thèmes ou dans `waystep-prefs`, **appliqué aussitôt**, sans redémarrer la session |
| Préférences | **`waystep-prefs`** (l'équivalent de WPrefs.app, menu racine → Réglages → Préférences) : écrans (résolution, orientation paysage/portrait, échelle, position — appliqués avec retour automatique sans confirmation sous 15 s), clavier (dispositions et variantes XKB, disposition secondaire, Compose, répétition), langue de Waystep et locale des applications (LANG, LC_*), imprimantes (CUPS : liste, imprimante par défaut, ouverture de l'outil du système), placement, bureaux, dock, terminal, thème d'icônes, thème d'apparence, XWayland. Tout est enregistré dans `waystep.kdl` (commentaires conservés) et appliqué à chaud ; aussi en ligne de commande (`waystep-prefs set keyboard.layout fr`) |
| Dock-apps | Protocole `waystep-dockapp-v1`, SDK `waystep-dockapp`, dix-neuf dock-apps livrées (voir plus bas) |
| Clavier | Disposition XKB et répétition configurables |
| HiDPI | Scale par sortie (entier ou fractionnaire), scale automatique selon la densité en TTY |
| Backends | `winit` (imbriqué, testé), `tty` (DRM/KMS + libinput + libseat, non testé sur matériel) |

Les applications qui gèrent `xdg-decoration` (foot, Qt, Firefox…) reçoivent
les décorations Waystep ; les autres (GTK) gardent les leurs.

## Compiler

Arch Linux :

```sh
sudo pacman -S --needed rust wayland libxkbcommon libinput mesa seatd systemd-libs gtk4 libadwaita
cargo build --release
```

Debian / Ubuntu : `libwayland-dev libxkbcommon-dev libudev-dev libinput-dev libgbm-dev libseat-dev libegl-dev libgles-dev libgtk-4-dev libadwaita-1-dev`.
Facultatif à l'exécution : `xwayland` (applications X11), `cups` (imprimantes).

Les binaires produits : `target/release/waystep` (compositeur), l'outil de
préférences `target/release/waystep-prefs` et les dock-apps
`target/release/waystep-*`. Waystep cherche ses dock-apps d'abord à
côté de son exécutable, puis dans le `PATH`.

## Préférences

`waystep-prefs` ouvre la fenêtre des préférences (aussi dans le menu racine).
En ligne de commande :

```sh
waystep-prefs list outputs              # écrans, modes, rotation
waystep-prefs set output.HDMI-A-1.transform 90
waystep-prefs set keyboard.layout fr,us
waystep-prefs set locale.lang fr_FR.UTF-8
waystep msg reload                      # relire waystep.kdl après une modification à la main
```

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

keyboard {
    layout "fr"
    variant "oss"
    repeat-delay 600
    repeat-rate 25
}
icon-theme "Papirus"
theme "arch"                // next, brushed-metal, fedora, debian, ubuntu, mint, manjaro, arch
placement "smart"   // ou "cascade", "center"
workspaces "Principal" "Web" "Code"   // ou un nombre : workspaces 4

binds {
    "Super+Return" { terminal; }
    "Super+Q" { close; }
    "Super+Shift+E" { quit; }
    "Super+Up" { maximize; }      // bascule
    "Super+F" { fullscreen; }     // bascule
    "Super+M" { miniaturize; }
    "Super+2" { workspace 2; }
    "Super+Shift+2" { move-to-workspace 2; }
    "Super+Right" { workspace-next; }
    "Super+B" { spawn "firefox"; }
    "Alt+Tab" { focus-next; }          // sélecteur, tant qu'Alt est tenu
    "Alt+Shift+Tab" { focus-previous; }
    "Super+T" { keep-on-top; }         // aussi keep-at-bottom, omnipresent
}

focus-mode "sloppy"        // "click" par défaut
raise-delay 300            // ms ; 0 : le survol ne fait pas passer devant
edge-resistance 10         // pt ; 0 : pas d'attraction
edge-workspace-delay 300   // ms contre le bord gauche/droit ; 0 (défaut) : jamais
balloons #true
clip-attract #false
hot-corners {
    delay 250
    top-left { focus-next; }
    bottom-right { spawn "swaylock"; }
}

// Menu racine : item, submenu, applications (fichiers .desktop), windows.
menu "Waystep" {
    item "Terminal" { terminal; }
    item "Navigateur" { spawn "firefox"; }
    applications
    windows
    workspaces
    submenu "Session" {
        item "Quitter Waystep" { quit; }
    }
}

dock {
    launcher "foot" icon="utilities-terminal"
    launcher "firefox"
    dockapp "waystep-clock"
    dockapp "waystep-cpu"
    dockapp "waystep-disk" "/" "/home"
}

// Par sortie : échelle, résolution, rotation, position ; "winit" = la fenêtre
// en mode imbriqué. Ici un écran paysage et un écran portrait côte à côte.
output "DP-1" { mode "2560x1440@144"; scale 1.25; position x=0 y=0; }
output "HDMI-A-1" { mode "1920x1080"; transform "90"; position x=2048 y=0; }
```

Le bloc `dock` de `waystep.kdl` ne sert qu'à remplir le dock la première
fois : ensuite, c'est `state.kdl` (à côté de `waystep.kdl`, écrit par Waystep
et par la page Dock de `waystep-prefs`) qui fait foi, comme le `WMState` de
Window Maker. Un lanceur peut préciser `app-id="…"` (app_id Wayland ou classe
X11) pour le témoin « lancée ».

```sh
waystep import-wmaker --dry-run   # affiche ce qui serait écrit
waystep import-wmaker             # écrit waystep.kdl (ancien gardé en .avant-import) et state.kdl
```

Sans bloc `keyboard`, la disposition vient de `XKB_DEFAULT_LAYOUT` et
`XKB_DEFAULT_VARIANT`, sinon c'est « us ». En mode imbriqué, la session hôte
peut capter certains raccourcis `Super` : utilisez alors des combinaisons `Ctrl+Alt`.

## Dock-apps livrées

Réécritures en Rust, dessinées en vectoriel, des dock-apps les plus utiles de
[dockapps.net](https://www.dockapps.net/). Chacune occupe une tuile, dans
l'ordre des lignes `dockapp` de la configuration. Libellés en français,
anglais, allemand, italien, espagnol ou portugais selon la locale.

| Dock-app | Affiche | Clic | Inspirée de |
| --- | --- | --- | --- |
| `waystep-clock [--analog]` | Heure et date | Chiffres ↔ aiguilles | wmclock, wmtime |
| `waystep-binclock [--horizontal]` | Heure en binaire | Colonnes par chiffre ↔ rangées en binaire pur | wmbinclock |
| `waystep-date [--month]` | Éphéméride | Jour ↔ grille du mois | wmcalendar, hvclock |
| `waystep-cpu` | Occupation du processeur, historique | Historique ↔ une jauge par cœur | wmcpuload, wmcore |
| `waystep-mem` | Mémoire et swap | | wmmemload |
| `waystep-load` | Charge moyenne 1, 5, 15 min | | wmmon |
| `waystep-disk [montages…]` | Occupation et espace libre | Point de montage suivant | wmfsm |
| `waystep-net [interface]` | Débits descendant et montant | Interface suivante | wmnet, wmnd |
| `waystep-battery` | Niveau et état de la batterie | | wmbattery |
| `waystep-temp` | Température du processeur | | wmgtemp |
| `waystep-moon` | Phase de la Lune (éclairement, âge) | Éclairement ↔ âge de la lunaison | wmMoonClock |
| `waystep-sun [--lat D] [--lon D]` | Lever et coucher du Soleil sur un arc de ciel | | wmsun |
| `waystep-mixer` | Volume audio | Sourdine ; +5 % (droite), −5 % (milieu) | wmix |
| `waystep-weather [--lat D] [--lon D] [--city N]` | Météo du jour (open-meteo) | Rafraîchit les relevés | wmforecast |
| `waystep-sysmon` | Uptime, mémoire, swap, interruptions, charge | | wmsysmon |
| `waystep-top` | Trois processus les plus gourmands | Tri CPU ↔ mémoire | wmtop |
| `waystep-timer [--minutes N] [--seconds N]` | Chronomètre ou compte à rebours | Démarrer/pause (gauche), remise à zéro (droite) | wmtimer |
| `waystep-mail [--mbox F] [--maildir D]` | Messages non lus (mbox ou Maildir) | Relève la boîte | wmbiff |
| `waystep-cpufreq` | Fréquence du processeur (actuelle, min, max) | | wmcpufreq |
| `waystep-tz [--zone "Nom=décalage"]…` | Heure de plusieurs fuseaux (UTC, New York, Tokyo par défaut) | | wmtz |
| `waystep-puzzle` | Taquin 4×4 mélangé, compteur vert une fois résolu | Glisse la tuile cliquée | wmpuzzle |
| `waystep-calc` | Calculatrice à quatre opérations | Touches du pavé ; afficheur = remise à zéro | wmcalc |
| `waystep-fire` | Feu animé | | wmfire |
| `waystep-fishtime` | Horloge analogique entourée de poissons | | wmfishtime |
| `waystep-fortune [--file F]` | Fortune tirée d'un fichier classique | Fortune suivante | wmfortune |
| `waystep-bubble` | Mémoire et swap en bouteille, bulles d'activité, canard en surface | | bubblemon |
| `waystep-wave [interface]` | Qualité du signal Wi-Fi (graphe et jauge) | Interface suivante | wmWave |
| `waystep-life` | Jeu de la vie animé | Soupe aléatoire (gauche), pause (droite) | wmlife |
| `waystep-matrix` | Pluie numérique de glyphes qui tombent | Relance les colonnes | wmMatrix |
| `waystep-gauge [--file F] [--min N] [--max N]` | Jauge à aiguille d'une valeur lue dans un fichier | | wmGauge |
| `waystep-netmon [--host H:P]…` | Disponibilité d'hôtes (lumières verte/rouge) | Relance la vérification | wmnetmon |
| `waystep-calclock` | Grand cadran analogique bordé, date en dessous | | wmCalClock |
| `waystep-smpmon` | Une jauge par cœur, mémoire et swap | | wmSMPmon |
| `waystep-globe` | Globe stylisé, frontière jour/nuit animée | | wmglobe |
| `waystep-mounts` | Volumes montés (occupation) et partitions à monter, dock déroulant | Déroule/replie et sélectionne (gauche), monte/démonte (droite) | wmmount |
| `waystep-volumes [--volume nom=chemin]…` | Gestionnaire de volumes : dock déplié au double clic, taux de remplissage, volumes réseau personnalisés (`--add`, `--remove`, `--list`) | Double clic : déplie/replie ; droite : monte/démonte | wmmount |

La grille du mois de `waystep-date` est conçue pour le HiDPI : à 1× elle
reste lisible mais petite. `waystep-battery` et `waystep-temp` n'ont été
vérifiées que sur des données de test (pas de batterie ni de sonde sur la
machine de développement).

Aperçu de toutes les dock-apps : `cargo run -p waystep-dockapps --example gallery -- .`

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
vectoriel avec `scale`, rien n'est agrandi après coup. Le module
`waystep_dockapp::widgets` fournit l'écran LCD, le texte, les jauges et les
graphes d'historique en points, alignés sur les pixels ; `tick()` est appelé à
chaque intervalle pour relever les mesures et dire s'il faut redessiner. Le protocole est sous
licence MIT ([`protocols/waystep-dockapp-v1.xml`](protocols/waystep-dockapp-v1.xml)).

## Tests

```sh
cargo test --workspace
scripts/smoke.sh    # 44 vérifications de bout en bout sous Xvfb, scale 1 et 2
scripts/features.sh # 239 vérifications : menus, placement, layer-shell, bureaux, session… (client de test, swayidle, grim, wlrctl, wlr-randr)
```

Dépendances du test fumée : Xvfb, xdotool, foot, ImageMagick ; en plus pour features.sh : tesseract-ocr (repérage des libellés de waystep-prefs).

## Structure

| Crate | Rôle | Licence |
| --- | --- | --- |
| `waystep` | Le compositeur | GPL-3.0-or-later |
| `waystep-config` | Configuration KDL | GPL-3.0-or-later |
| `waystep-render` | Dessin des cadres, tuiles, icônes (tiny-skia, cosmic-text, resvg) | GPL-3.0-or-later |
| `waystep-protocols` | Liaisons du protocole `waystep-dockapp-v1` | MIT |
| `waystep-dockapp` | SDK des dock-apps et widgets communs | GPL-3.0-or-later |
| `waystep-dockapps` (`dockapps/`) | Les trente-six dock-apps livrées | GPL-3.0-or-later |

## Limites connues

- Le Clip est intégré au dock (sous le logo) au lieu d'être une tuile isolée en
  haut à gauche comme dans Window Maker : ses icônes s'alignent à gauche du
  dock, de même que celles d'un tiroir ouvert (un seul à la fois).
- Changement de bureau au bord : si l'ancrage aux bords est actif, lâcher la
  fenêtre contre le bord l'ancre aussi sur le nouveau bureau.
- Import Window Maker : les actions des coins actifs (commandes) ne sont pas
  reprises.
- Import Window Maker : ni thèmes (`.themed`, styles), ni ancien format de menu
  (préprocesseur cpp), ni entrées de menu à saisie (`%a`, `%s`) ; le rapport
  d'import liste ce qui n'est pas repris.
- Applications X11 : rendues à l'échelle 1 puis agrandies sur un écran HiDPI
  (floues) ; presse-papiers non partagé entre X11 et Wayland.
- Dock-apps X11 : la forme (SHAPE) n'est pas appliquée, le fond de la fenêtre
  masque la tuile ; une fenêtre-icône fille de la fenêtre principale n'a pas
  de surface propre sous XWayland, c'est la fenêtre principale qui est
  affichée (identique pour les dock-apps wmgeneral).
- Le backend `tty` n'a jamais tourné sur du vrai matériel.

## Licence

GPL-3.0-or-later, sauf `waystep-protocols` (MIT). Le compositeur dérive de
l'exemple `smallvil` et du backend `udev` d'anvil (Smithay, MIT) : voir [NOTICE](NOTICE).
