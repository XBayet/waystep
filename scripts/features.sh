#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# End-to-end tests of the window-management features, driven by the
# test client (waystep-testclient), which logs what the compositor sends
# it. Same dependencies as smoke.sh.
# Usage: scripts/features.sh [path/to/waystep]   (logs in $OUT, default ./smoke-out)
#
# Landmarks (host window 1280×800 at 0,0, scale 1): the first window opens
# in cascade with its content at (48,70), the second at (80,102).
#
# Test method. Waystep is launched in nested mode: its winit backend opens
# it as a 1280×800 window inside a virtual X server (Xvfb), set up by
# lib.sh. There is no real screen or input device:
# - the user's gestures are simulated by xdotool (keys, clicks, drags),
#   which the X server forwards to Waystep's window;
# - applications are instances of the test client: each one paints its
#   surface with a solid color (--color) and writes every Wayland event it
#   receives to $OUT/client-NAME.log (configure with size and states,
#   keyboard focus, keys, clicks, menus).
#   `expect_line` waits for a line, `expect_no_line` checks it is absent;
# - the screen is checked through screenshots (`shot`, an image of the whole
#   X screen) and by reading specific pixels (`pixel`, `check`, `expect_fg`,
#   `expect_bg`): since each client has its own color, the color of a point
#   tells which window or element is there;
# - when a position depends on the font or the layout (GTK preferences
#   window, imported menu), labels are located by OCR (`find_word`,
#   tesseract) and buttons by their color (ImageMagick);
# - some internal effects are read from Waystep's log
#   ($OUT/waystep-NAME.log, debug level) or from state.kdl.
# Ecosystem protocols are tested with their usual tools when they are
# installed (swayidle, grim, wlrctl, wlr-randr, Xwayland, xeyes); otherwise
# the section prints "skip" and is skipped.
#
# Each section starts its own Waystep (`start`) with a configuration
# written on the fly, and stops it with Ctrl+Alt+Q (`stop`). The option
# `-c true` replaces the terminal launched at startup with the command
# `true`: the desktop starts empty. Failures (FAIL) set `fail` to 1, which
# becomes the script's exit code.
set -u

. "$(dirname "$0")/lib.sh"

# Minimal configuration shared by several sections: cascade placement,
# only the Ctrl+Alt+Q shortcut (used by `stop`).
cat > "$OUT/features.kdl" <<'EOF'
terminal "foot"
placement "cascade"
binds {
    "Ctrl+Alt+Q" { quit; }
}
EOF

# Colors expected in the screenshots, in `pixel`'s format. LCD_RED is the
# test client's red 0xd04040 (menus, launcher, lock); GREEN and BLUE match
# the colors 3a7d44 and 3060c8 passed through --color.
LCD_RED="srgb(208,64,64)"
GREEN="srgb(58,125,68)"
BLUE="srgb(48,96,200)"

# --- Client menus (xdg popups with grab) ------------------------------------
# With --popup, the test client opens a 120×80 menu at the clicked point on
# left click. The grab is checked: keyboard routed to the menu, closing on a
# click elsewhere (desktop, dock, another window), a click inside the menu
# forwarded without closing it. $BG is the color of the default plain
# background.
echo "== Menus (popup grabs)"
start "$OUT/features.kdl" -c true
BG="srgb(84,89,110)"
client menu window --popup --color 3a7d44
expect_line "fenêtre de test configurée" menu "^configure "
sleep 1

# Opening: click at (100,100), inside the window; the menu extends down
# and to the right of the click, hence the red at (150,150).
click 100 100
expect_line "un clic ouvre le menu" menu "^popup-configure"
shot 30-menu-ouvert
check "le menu est affiché au point cliqué" "$LCD_RED" "$(pixel 30-menu-ouvert 150 150)"
expect_line "le clavier passe au menu" menu "^keyboard-enter popup"
xdotool key --clearmodifiers x
expect_line "les touches vont au menu" menu "^key x"

# Click on the desktop: the menu closes and the green window shows again.
click 900 600
expect_line "un clic sur le bureau ferme le menu" menu "^popup-done"
shot 31-menu-ferme
check "le menu a disparu" "$GREEN" "$(pixel 31-menu-ferme 150 150)"

# Log emptied before reopening the menu, so that lines from the first
# pass are not mistaken for the expected answer (same practice below).
: >"$OUT/client-menu.log"
click 100 100
expect_line "le menu se rouvre" menu "^popup-configure"
click 150 150
expect_line "un clic dans le menu lui parvient" menu "^popup-click"
expect_no_line "… sans le fermer" menu "^popup-done"

# Click on the dock (logo tile): the menu closes too.
click 1248 32
expect_line "un clic sur le dock ferme le menu" menu "^popup-done"

# Second window, moved aside with Alt+drag, then a menu on the first one.
client other window --color 3060c8
expect_line "deuxième fenêtre configurée" other "^configure "
sleep 1
# B opens in cascade on top of A; Alt+drag shifts it by +620,+300, so
# that (900,600) falls on B and (100,100) on A.
xdotool keydown alt; drag 200 200 820 500; xdotool keyup alt
: >"$OUT/client-menu.log"
: >"$OUT/client-other.log"
click 100 100
expect_line "menu rouvert pour le test multi-fenêtres" menu "^popup-configure"
click 900 600
expect_line "un clic sur une autre fenêtre ferme le menu" menu "^popup-done"
expect_line "… et donne le focus à cette fenêtre" other "^keyboard-enter main"
stop

# --- Placement, maximize, fullscreen, edge snapping --------------------------
# layout.kdl has no `placement`: smart placement by default (first free
# spot). Each state is checked twice: by the line
# `configure W H maximized=… fullscreen=… tiled=…` the client receives, and
# by the screenshot pixels (blue window where expected, dock not covered).
echo "== Placement, maximisation, plein écran"
cat > "$OUT/layout.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+M" { maximize; }
    "Ctrl+Alt+F" { fullscreen; }
    "Ctrl+Alt+Right" { snap "right"; }
    "Ctrl+Alt+R" { restore; }
}
EOF
# Usable area: 1280 − one dock column (64) = 1216 × 800; title 22, bottom bar 8.
# not_blue: "bleu" if the pixel has B's color, "autre" otherwise; used to
# check that a point is not covered by B.
not_blue() { [ "$(pixel "$1" "$2" "$3")" = "$BLUE" ] && echo bleu || echo autre; }
start "$OUT/layout.kdl" -c true
client a window --color 3a7d44
expect_line "fenêtre A configurée" a "^configure "
sleep 1
client b window --color 3060c8
expect_line "fenêtre B configurée" b "^configure "
sleep 1
shot 40-placement
check "placement intelligent : A dans le coin de la zone utile" "$GREEN" "$(pixel 40-placement 10 40)"
check "placement intelligent : B à droite de A, sans chevauchement" "$BLUE" "$(pixel 40-placement 310 40)"

# Ctrl+Alt+M toggles maximization of the focused window (B, the last one
# opened): 1216×770, i.e. the usable area minus the title bar (22) and the
# bottom bar (8).
xdotool key --clearmodifiers ctrl+alt+m
expect_line "maximiser : la zone utile moins le cadre" b "^configure 1216 770 maximized=true"
sleep 1
shot 41-maximise
check "maximiser : la fenêtre couvre la zone utile" "$BLUE" "$(pixel 41-maximise 5 30)"
check "maximiser : … jusqu'au bas de la zone" "$BLUE" "$(pixel 41-maximise 1210 790)"
check "maximiser : le dock n'est pas recouvert" autre "$(not_blue 41-maximise 1248 32)"

xdotool key --clearmodifiers ctrl+alt+m
expect_line "restaurer : taille d'origine" b "^configure 300 200 maximized=false"
sleep 1
shot 42-restaure
check "restaurer : A de nouveau visible" "$GREEN" "$(pixel 42-restaure 10 40)"
check "restaurer : B à sa place" "$BLUE" "$(pixel 42-restaure 310 40)"

# Fullscreen: the whole output (1280×800), undecorated and above the
# dock; a click where the dock is then goes to the window.
xdotool key --clearmodifiers ctrl+alt+f
expect_line "plein écran : toute la sortie" b "^configure 1280 800 maximized=false fullscreen=true"
sleep 1
shot 43-plein-ecran
check "plein écran : pas de barre de titre" "$BLUE" "$(pixel 43-plein-ecran 5 5)"
check "plein écran : le dock est recouvert" "$BLUE" "$(pixel 43-plein-ecran 1248 32)"
: >"$OUT/client-b.log"
click 1248 32
expect_line "plein écran : un clic sur l'ancien dock va à la fenêtre" b "^click "

xdotool key --clearmodifiers ctrl+alt+f
expect_line "sortir du plein écran" b "^configure 300 200 maximized=false fullscreen=false"
sleep 1
shot 44-fenetre
check "le dock réapparaît au premier plan" autre "$(not_blue 44-fenetre 1248 32)"
check "B revient à sa place" "$BLUE" "$(pixel 44-fenetre 310 40)"

# Edge snapping: B (title at y 0–22, x 300–600) dragged against the left
# edge takes the left half of the usable area (608 × 800, frame included).
: >"$OUT/client-b.log"
drag 450 11 0 400
expect_line "bord gauche : moitié gauche, bords tuilés" b "^configure 608 770 maximized=false .* tiled=L-TB"
sleep 1
shot 45-ancree-gauche
# (y 700: the bottom left is occupied by the application's appicon.)
check "… la fenêtre couvre la moitié gauche" "$BLUE" "$(pixel 45-ancree-gauche 5 700)"
check "… et pas au-delà" autre "$(not_blue 45-ancree-gauche 700 400)"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+Right
expect_line "raccourci snap right : moitié droite" b "^configure 608 770 maximized=false .* tiled=-RTB"
sleep 1
shot 46-ancree-droite
check "… la fenêtre couvre la moitié droite" "$BLUE" "$(pixel 46-ancree-droite 1210 790)"
check "… le dock n'est pas recouvert" autre "$(not_blue 46-ancree-droite 1248 32)"
# Grabbed at 48 % of its width: the window (300 px) gets its size back
# under the pointer, content at (556,311) after the move.
: >"$OUT/client-b.log"
drag 900 11 700 300
expect_line "déplacer une fenêtre ancrée : taille libre rendue" b "^configure 300 200 maximized=false .* tiled=----"
sleep 1
shot 47-detachee
check "… sous le pointeur" "$BLUE" "$(pixel 47-detachee 700 400)"
: >"$OUT/client-b.log"
# Drag to the top-right corner: a quarter of the usable area (608×370,
# frame subtracted). Ctrl+Alt+R then restores the free size and the
# previous position.
drag 700 300 1279 5
expect_line "coin haut droit : quart d'écran" b "^configure 608 370 maximized=false .* tiled=-RT-"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+r
expect_line "restore : taille libre" b "^configure 300 200 maximized=false .* tiled=----"
sleep 1
shot 48-restauree
check "… à sa place d'avant l'ancrage" "$BLUE" "$(pixel 48-restauree 700 400)"
: >"$OUT/client-b.log"
# Dragging against the top edge maximizes the window; Ctrl+Alt+M restores it.
drag 700 300 600 0
expect_line "bord haut : maximisée" b "^configure 1216 770 maximized=true"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+m
expect_line "… et restaurée" b "^configure 300 200 maximized=false"
sleep 1

# States requested by the client before it is first shown (--maximize,
# --fullscreen): the first configure must already apply them.
client c window --maximize --color d04040
expect_line "maximisée dès l'ouverture" c "^configure 1216 770 maximized=true"
client d window --fullscreen --color d04040
expect_line "plein écran dès l'ouverture" d "^configure 1280 800 maximized=false fullscreen=true"
stop

# --- wlr-layer-shell ---------------------------------------------------------
# Desktop surfaces provided by clients (panels, wallpapers, launchers),
# stacked by layer (background, bottom, then the windows, top, overlay) and
# anchored to edges. A panel's exclusive zone shrinks the usable area: the
# dock moves down, windows are placed and maximized below it; only
# fullscreen covers it.
echo "== wlr-layer-shell"
# Exclusive top panel 30 high at the top, wallpaper on the background layer.
YELLOW="srgb(192,192,64)"
WALL="srgb(80,48,96)"
# neither: "autre" if the pixel has neither of the two given colors,
# otherwise the color found (shown in the failure message).
neither() { local p; p=$(pixel "$1" "$2" "$3"); [ "$p" != "$4" ] && [ "$p" != "$5" ] && echo autre || echo "$p"; }
start "$OUT/layout.kdl" -c true
client wall layer --layer background --anchor top,bottom,left,right --color 503060
expect_line "fond d'écran : toute la sortie" wall "^layer-configure 1280 800"
client bar layer --layer top --anchor top,left,right --size 0x30 --exclusive 30 --color c0c040 --popup
expect_line "barre : toute la largeur" bar "^layer-configure 1280 30"
sleep 1
shot 50-layers
check "la barre est affichée en haut" "$YELLOW" "$(pixel 50-layers 600 10)"
check "le fond d'écran remplace le fond uni" "$WALL" "$(pixel 50-layers 900 600)"
check "la barre passe devant l'ancienne place du dock" "$YELLOW" "$(pixel 50-layers 1248 10)"
check "le dock descend sous la barre" autre "$(neither 50-layers 1248 62 "$YELLOW" "$WALL")"

# Ordinary window with the panel in place: placement, maximize and
# fullscreen take the exclusive zone into account.
client w window --color 3060c8
expect_line "fenêtre configurée" w "^configure "
sleep 1
shot 51-fenetre-sous-barre
check "placement sous la barre (contenu en y 52)" "$BLUE" "$(pixel 51-fenetre-sous-barre 10 60)"
check "… barre de titre en y 30–52" autre "$(neither 51-fenetre-sous-barre 10 40 "$BLUE" "$YELLOW")"
xdotool key --clearmodifiers ctrl+alt+m
expect_line "maximiser : zone utile moins la barre exclusive" w "^configure 1216 740 maximized=true"
xdotool key --clearmodifiers ctrl+alt+f
expect_line "plein écran malgré la barre" w "^configure 1280 800 maximized=false fullscreen=true"
sleep 1
shot 52-plein-ecran
check "le plein écran recouvre la barre top" "$BLUE" "$(pixel 52-plein-ecran 600 10)"
xdotool key --clearmodifiers ctrl+alt+f
expect_line "sortie du plein écran : de nouveau maximisée" w "^configure 1216 740 maximized=true fullscreen=false"
sleep 1
# The panel was launched with --popup: its menus behave like a window's
# (popup attached to the layer-shell surface).
click 600 10
expect_line "un clic sur la barre lui parvient" bar "^click "
expect_line "… et y ouvre un menu" bar "^popup-configure"
sleep 1
shot 52b-menu-barre
check "le menu de la barre s'affiche sous le clic, par-dessus la fenêtre" "$LCD_RED" "$(pixel 52b-menu-barre 650 50)"
click 300 600
expect_line "un clic ailleurs ferme le menu de la barre" bar "^popup-done"

# Overlay launcher with exclusive keyboard: with no anchor it is centered;
# it keeps the keyboard even when a window is clicked, until it goes away
# (process killed).
: >"$OUT/client-w.log"
client launcher layer --layer overlay --size 400x200 --keyboard exclusive --color d04040
expect_line "lanceur configuré à sa taille" launcher "^layer-configure 400 200"
expect_line "le lanceur prend le clavier" launcher "^keyboard-enter main"
expect_line "… que la fenêtre perd" w "^keyboard-leave"
sleep 1
shot 53-lanceur
check "lanceur centré, au-dessus de tout" "$LCD_RED" "$(pixel 53-lanceur 640 400)"
xdotool key --clearmodifiers x
expect_line "les touches vont au lanceur" launcher "^key x"
click 100 600
expect_no_line "un clic sur la fenêtre ne lui rend pas le clavier" w "^keyboard-enter"
kill "$CLIENT_launcher"
expect_line "lanceur fermé : la fenêtre retrouve le clavier" w "^keyboard-enter main"
stop

# --- Waystep menus -----------------------------------------------------------
# Menus drawn by Waystep itself: root menu (right click on the desktop),
# Applications submenu built from .desktop files, window menu (right click
# on the title bar), window list (middle click), keyboard navigation.
# XDG_DATA_HOME and XDG_DATA_DIRS point to a test folder: the Applications
# menu contains only one known entry, which launches the test client.
echo "== Menus de Waystep"
# Applications: only those of the test folder.
APPS="$OUT/apps"
mkdir -p "$APPS/applications"
TC=$(realpath "$TESTCLIENT")
cat > "$APPS/applications/waystep-test.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Appli de test
Exec=sh -c "exec $TC window --title \\\\"Appli de test\\\\" --color 3a7d44 >>$OUT/client-app.log 2>&1" %U
Categories=Utility;
EOF
: >"$OUT/client-app.log"
cat > "$OUT/menu.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+Q" { quit; }
}
EOF
# Menu colors: gray entries, white highlighted entry, black titles.
WIDGET="srgb(174,170,174)"
WHITE="srgb(255,255,255)"
XDG_DATA_HOME="$APPS" XDG_DATA_DIRS="$APPS" start "$OUT/menu.kdl" -c true

# Root menu (minimum width 120): title centered under the pointer at
# (600,400) → x 540–660, title y 389–411, entries 20 high: Terminal (421),
# Applications (441), Windows (461), Workspaces (481), Settings (501),
# Session (521).
xdotool mousemove 600 400 click 3; sleep 1
shot 60-menu-racine
check "clic droit sur le bureau : menu racine (titre)" "srgb(0,0,0)" "$(pixel 60-menu-racine 600 395)"
check "… entrées grises" "$WIDGET" "$(pixel 60-menu-racine 630 421)"
xdotool mousemove 630 441; sleep 1
shot 61-sous-menu
check "survol : entrée en évidence" "$WHITE" "$(pixel 61-sous-menu 630 441)"
check "survol : sous-menu Applications ouvert à droite" "srgb(0,0,0)" "$(pixel 61-sous-menu 775 412)"
# Applications → Accessories (Utility category of the .desktop) → "Appli de
# test": the click launches the test client, which writes to client-app.log.
xdotool mousemove 700 441; sleep 1
shot 62-categorie
check "catégorie Accessoires : ses applications" "srgb(0,0,0)" "$(pixel 62-categorie 895 412)"
xdotool mousemove 800 441; sleep 0.5
click 800 441
expect_line "clic sur une application : elle est lancée" app "^configure "
shot 63-menu-ferme
check "le menu se ferme" "$BG" "$(pixel 63-menu-ferme 600 395)"

# Window menu: the window (300×200) is at (0,22), title y 0–22; the menu,
# kept on screen, has its title at y 0–22. Entries: Maximize (32),
# Fullscreen (52), Miniaturize (72), Shade (92), Move to (112), Snap (132),
# Options (152), Keep in dock (172), Move/resize (192), Close (212), Kill
# application (232).
xdotool mousemove 150 11 click 3; sleep 1
click 150 32
expect_line "menu de fenêtre : Maximiser" app "^configure 1216 770 maximized=true"
xdotool mousemove 150 11 click 3; sleep 1
click 150 32
expect_line "menu de fenêtre : Restaurer" app "^configure 300 200 maximized=false"
sleep 1
xdotool mousemove 150 11 click 3; sleep 1
click 150 72
shot 64-miniaturisee
check "menu de fenêtre : Miniaturiser" "$BG" "$(pixel 64-miniaturisee 10 40)"

# Window list (middle click): one entry, the miniaturized window.
xdotool mousemove 600 400 click 2; sleep 1
shot 65-liste
check "clic du milieu : liste des fenêtres" "$WIDGET" "$(pixel 65-liste 690 421)"
click 600 421
shot 66-restauree
check "liste des fenêtres : la fenêtre est restaurée" "$GREEN" "$(pixel 66-restauree 10 40)"

# A click outside the menu closes it without reaching the window.
: >"$OUT/client-app.log"
xdotool mousemove 600 400 click 3; sleep 1
click 100 100
expect_no_line "un clic hors du menu ne va pas à la fenêtre" app "^click "
shot 67-ferme-par-clic
check "… mais ferme le menu" "$BG" "$(pixel 67-ferme-par-clic 600 395)"

# Keyboard: ↓ ↓ → opens Applications, Escape closes everything.
xdotool mousemove 600 400 click 3; sleep 1
xdotool mousemove 900 700; sleep 0.5
xdotool key Down Down Right; sleep 1
shot 68-clavier
check "clavier : ↓ ↓ → ouvre le sous-menu" "srgb(0,0,0)" "$(pixel 68-clavier 775 412)"
check "… sa première entrée en évidence" "$WHITE" "$(pixel 68-clavier 750 441)"
xdotool key Escape; sleep 1
shot 69-echap
check "Échap ferme les menus" "$BG" "$(pixel 69-echap 775 412)"
expect_no_line "les touches du menu ne vont pas à la fenêtre" app "^key "

# "Kill application" (last entry) cuts the client's connection: the client
# notices it through a protocol error.
xdotool mousemove 150 11 click 3; sleep 1
click 150 232
expect_line "menu de fenêtre : Tuer l'application" app "^protocol-error"
sleep 1
shot 69b-tuee
check "… et sa fenêtre disparaît" "$BG" "$(pixel 69b-tuee 10 40)"

# Session → Quit Waystep.
xdotool mousemove 600 400 click 3; sleep 1
xdotool mousemove 630 521; sleep 1
click 700 521
sleep 2
if kill -0 "$WS" 2>/dev/null; then ko "Session → Quitter Waystep"; kill "$WS"; else ok "Session → Quitter Waystep"; fi
WS=""

# --- Workspaces and Clip -----------------------------------------------------
# Three named workspaces. The workspace is switched by shortcut, by the Clip
# arrows (tile under the dock logo), by the window list and by the
# workspaces menu; windows of a hidden workspace are hidden and
# deactivated. A window is also sent to another workspace, by shortcut and
# through the window menu.
echo "== Bureaux virtuels et Clip"
cat > "$OUT/ws.kdl" <<'EOF'
terminal "foot"
workspaces "Un" "Deux" "Trois"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+1" { workspace 1; }
    "Ctrl+Alt+2" { workspace 2; }
    "Ctrl+Alt+Shift+3" { move-to-workspace 3; }
}
EOF
# Clip: dock tile 1, (1216,64)–(1280,128); "next" arrow at the top right,
# "previous" at the bottom left. Its color follows the theme (black for the
# default NeXT theme).
ARROW="srgb(0,0,0)"
start "$OUT/ws.kdl" -c true
shot 70-clip
check "Clip : flèche vers le bureau suivant" "$ARROW" "$(pixel 70-clip 1274 68)"
check "Clip : flèche vers le bureau précédent" "$ARROW" "$(pixel 70-clip 1220 124)"
# A on workspace 1; when switching to workspace 2, A is hidden and
# deactivated, and B opens at the free spot (the same corner as A).
client a window --color 3a7d44
expect_line "fenêtre A sur le bureau 1" a "^configure "
sleep 1
: >"$OUT/client-a.log"
xdotool key --clearmodifiers ctrl+alt+2
expect_line "bureau 2 : A n'est plus active" a "activated=false"
shot 71-bureau2
check "bureau 2 : A n'est plus affichée" "$BG" "$(pixel 71-bureau2 10 40)"
client b window --color 3060c8
expect_line "fenêtre B sur le bureau 2" b "^configure "
sleep 1
shot 72-b
check "B prend la place libre du bureau 2" "$BLUE" "$(pixel 72-b 10 40)"
: >"$OUT/client-a.log"
xdotool key --clearmodifiers ctrl+alt+1
expect_line "retour au bureau 1 : A retrouve le clavier" a "^keyboard-enter main"
shot 73-bureau1
check "bureau 1 : A de nouveau affichée, B cachée" "$GREEN" "$(pixel 73-bureau1 10 40)"
# Clip arrows: next (workspace 2, B visible), then previous (workspace 1,
# A visible).
click 1274 68
shot 74-clip-suivant
check "flèche du Clip : bureau suivant" "$BLUE" "$(pixel 74-clip-suivant 10 40)"
click 1220 124
shot 75-clip-precedent
check "flèche du Clip : bureau précédent" "$GREEN" "$(pixel 75-clip-precedent 10 40)"

# Ctrl+Alt+Shift+3 sends A (focused) to workspace 3: it disappears from
# workspace 1.
xdotool key --clearmodifiers ctrl+alt+shift+3
sleep 1
shot 76-deplacee
check "envoyer A sur le bureau 3" "$BG" "$(pixel 76-deplacee 10 40)"
# Window list: B (Deux) at 421, A (Trois) at 441.
: >"$OUT/client-a.log"
xdotool mousemove 600 400 click 2; sleep 1
click 600 441
expect_line "liste des fenêtres : A, sur un autre bureau, reprend le clavier" a "^keyboard-enter main"
shot 77-liste
check "… on passe sur son bureau" "$GREEN" "$(pixel 77-liste 10 40)"

# Right click on the Clip: workspaces menu (kept on screen, x 1160–1280,
# title y 85–107): Un (117), Deux (137), • Trois (157).
xdotool mousemove 1248 96 click 3; sleep 1
click 1200 117
shot 78-menu-bureaux
check "menu des bureaux : bureau 1 (vide)" "$BG" "$(pixel 78-menu-bureaux 10 40)"

# Window menu by keyboard: ↓×5 = Move to, → then Enter = "Un".
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
xdotool mousemove 150 11 click 3; sleep 1
xdotool mousemove 600 700; sleep 0.5
xdotool key Down Down Down Down Down Right Return; sleep 1
shot 79-deplacer-vers
check "menu de fenêtre → Déplacer vers → Un" "$BG" "$(pixel 79-deplacer-vers 10 40)"
xdotool key --clearmodifiers ctrl+alt+1; sleep 1
shot 79b-arrivee
check "… B est sur le bureau 1" "$BLUE" "$(pixel 79b-arrivee 10 40)"
stop

# --- Lock (ext-session-lock) and idle (ext-idle-notify) ---------------------
# The test client in `lock` mode plays the role of a lock screen (like
# swaylock). While locked, only its surface is shown and it receives all
# input; Waystep's shortcuts are inactive.
echo "== Verrouillage et inactivité"
start "$OUT/features.kdl" -c true
client a window --color 3a7d44
expect_line "fenêtre de test configurée" a "^configure "
sleep 1
: >"$OUT/client-a.log"
client lk lock --color d04040
expect_line "verrouillage confirmé (locked)" lk "^locked"
expect_line "surface de verrouillage à la taille de l'écran" lk "^lock-configure 1280 800"
expect_line "… qui reçoit le clavier" lk "^keyboard-enter main"
sleep 1
shot 80-verrouille
check "seule la surface de verrouillage est affichée" "$LCD_RED" "$(pixel 80-verrouille 100 100)"
check "… dock compris" "$LCD_RED" "$(pixel 80-verrouille 1248 32)"
xdotool key --clearmodifiers x
expect_line "les touches vont au verrouillage" lk "^key x"
expect_no_line "… et pas à la fenêtre" a "^key "
click 10 40
expect_line "les clics aussi" lk "^click "
xdotool key --clearmodifiers ctrl+alt+q; sleep 2
check "les raccourcis sont inactifs (Ctrl+Alt+Q ne quitte pas)" vivant "$(kill -0 "$WS" 2>/dev/null && echo vivant || echo mort)"
xdotool key --clearmodifiers u
expect_line "déverrouillage" lk "^unlocked"
expect_line "la fenêtre retrouve le clavier" a "^keyboard-enter main"
sleep 1
shot 81-deverrouille
check "le bureau réapparaît" "$GREEN" "$(pixel 81-deverrouille 100 100)"

# Lock client killed without unlocking: the session stays locked, screen
# hidden (plain background, no windows), and a new client can take over
# the lock and then unlock.
client lk2 lock --color d04040
expect_line "second verrouillage" lk2 "^lock-configure"
sleep 1
kill -9 "$CLIENT_lk2"; sleep 1
shot 82-client-mort
check "client de verrouillage tué : l'écran reste masqué" "$BG" "$(pixel 82-client-mort 100 100)"
client lk3 lock --color d04040
expect_line "un nouveau client peut reprendre le verrouillage" lk3 "^locked"
expect_line "… et recevoir le clavier" lk3 "^keyboard-enter main"
xdotool key --clearmodifiers u
expect_line "… puis déverrouiller" lk3 "^unlocked"
sleep 1
shot 83-repris
check "le bureau réapparaît après reprise" "$GREEN" "$(pixel 83-repris 100 100)"

# swayidle (if installed) subscribes to idle notifications: "idle" after
# 2 s without input, "resume" on the first mouse motion.
if command -v swayidle >/dev/null; then
    : >"$OUT/swayidle.log"
    WAYLAND_DISPLAY=$(socket) swayidle -w timeout 2 "echo idle >>$OUT/swayidle.log" \
        resume "echo resume >>$OUT/swayidle.log" >/dev/null 2>&1 &
    SWAYIDLE=$!
    sleep 4
    check "swayidle : inactivité signalée" idle "$(head -1 "$OUT/swayidle.log")"
    xdotool mousemove 300 300 mousemove 310 310; sleep 1
    check "swayidle : reprise à la première entrée" resume "$(sed -n 2p "$OUT/swayidle.log")"
    kill "$SWAYIDLE" 2>/dev/null
else
    echo "skip swayidle absent"
fi
stop

# --- Screenshots (wlr-screencopy) with grim ---------------------------------
# grim's capture is compared with the X server's capture cropped to
# Waystep's window: no pixel may differ by more than 2 %. Then capture of
# a region (-g) and refusal of any capture while locked, so that a locked
# screen cannot be read.
echo "== Captures d'écran (wlr-screencopy)"
if command -v grim >/dev/null; then
    start "$OUT/features.kdl" -c true
    client a window --color 3a7d44
    expect_line "fenêtre de test configurée" a "^configure "
    sleep 1
    shot 90-ecran
    convert "$OUT/90-ecran.png" -crop 1280x800+0+0 +repage "$OUT/90-ecran-sortie.png"
    if WAYLAND_DISPLAY=$(socket) grim "$OUT/90-grim.png" 2>"$OUT/grim.log"; then
        ok "grim : capture de la sortie"
        diff=$(compare -metric AE -fuzz 2% "$OUT/90-ecran-sortie.png" "$OUT/90-grim.png" null: 2>&1)
        check "grim : identique à l'écran" 0 "${diff%% *}"
    else
        ko "grim : capture de la sortie ($(cat "$OUT/grim.log"))"
    fi
    if WAYLAND_DISPLAY=$(socket) grim -g "60,80 100x50" "$OUT/91-grim-zone.png" 2>>"$OUT/grim.log"; then
        check "grim -g : taille de la zone" "100x50" "$(identify -format %wx%h "$OUT/91-grim-zone.png")"
        check "grim -g : contenu de la zone" "$GREEN" "$(convert "$OUT/91-grim-zone.png" -format "%[pixel:p{10,10}]" info:)"
    else
        ko "grim -g : capture d'une zone ($(cat "$OUT/grim.log"))"
    fi
    client lk lock --color d04040
    expect_line "session verrouillée" lk "^locked"
    if WAYLAND_DISPLAY=$(socket) grim "$OUT/92-grim-verrou.png" 2>/dev/null; then
        ko "aucune capture pendant le verrouillage"
    else
        ok "aucune capture pendant le verrouillage"
    fi
    xdotool key --clearmodifiers u
    expect_line "déverrouillage" lk "^unlocked"
    stop
else
    echo "skip grim absent"
fi

# --- Taskbars (wlr-foreign-toplevel-management) with wlrctl -----------------
# An external client lists the windows and acts on them: activate,
# miniaturize, maximize, close (including a miniaturized window). Each
# action is checked through the target client's log or on screen.
echo "== Barres des tâches (wlr-foreign-toplevel-management)"
if command -v wlrctl >/dev/null; then
    start "$OUT/features.kdl" -c true
    client a window --title alpha --color 3a7d44
    expect_line "fenêtre alpha" a "^configure "
    sleep 1
    client b window --title beta --color 3060c8
    expect_line "fenêtre beta" b "^configure "
    sleep 1
    W="env WAYLAND_DISPLAY=$(socket) wlrctl toplevel"
    check "liste des fenêtres" 2 "$($W list 2>/dev/null | grep -cE ': (alpha|beta)$')"
    : >"$OUT/client-a.log"
    $W focus title:alpha
    expect_line "activer : alpha reçoit le clavier" a "^keyboard-enter main"
    # beta alone at (370,290): alpha (48,70)–(348,270), beta (80,102)–(380,302).
    $W minimize title:beta; sleep 1
    shot 95-minimise
    check "miniaturiser : beta disparaît" "$BG" "$(pixel 95-minimise 370 290)"
    expect_fg "… et devient une appicon" 95-minimise 32 768
    $W maximize title:alpha
    expect_line "maximiser alpha" a "^configure 1216 770 maximized=true"
    $W close title:beta
    expect_line "fermer beta (miniaturisée)" b "^close"
    stop
else
    echo "skip wlrctl absent"
fi

# --- Output configuration (wlr-output-management) with wlr-randr -------------
# The nested output is called "winit". The scale is changed (checked through
# what wlr-randr reports and on screen: dock tile at 128 px), a mode that is
# not offered is checked to be refused, then the scale goes back to 1.
echo "== Réglage des écrans (wlr-output-management)"
if command -v wlr-randr >/dev/null; then
    start "$OUT/features.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    check "wlr-randr : la sortie est listée" 1 "$($R 2>/dev/null | grep -c '^winit')"
    if $R --output winit --scale 2 2>/dev/null; then ok "wlr-randr --scale 2 accepté"; else ko "wlr-randr --scale 2 accepté"; fi
    sleep 2
    check "… l'échelle est annoncée" "Scale: 2.000000" "$($R | grep -o 'Scale: [0-9.]*')"
    shot 96-scale2
    expect_fg "… et appliquée (tuile du dock à 128 px)" 96-scale2 1180 60
    if $R --output winit --mode 800x600 2>/dev/null; then ko "mode que l'écran ne propose pas : refusé"; else ok "mode que l'écran ne propose pas : refusé"; fi
    $R --output winit --scale 1 2>/dev/null
    sleep 1
    check "retour à l'échelle 1" "Scale: 1.000000" "$($R | grep -o 'Scale: [0-9.]*')"
    stop
else
    echo "skip wlr-randr absent"
fi

# --- XWayland and Window Maker dock-apps ------------------------------------
# Waystep launches XWayland for X11 applications; the X display number is
# read from its log, after stripping ANSI color codes. Checked: an X11
# dock-app (wmclock) placed in its tile, an X11 window (xeyes) decorated by
# Waystep and closed with its button, and keyboard input forwarded to the
# focused X11 application (xev). `terminal "true"`: no terminal at
# startup.
echo "== XWayland et dock-apps Window Maker"
if command -v Xwayland >/dev/null && command -v xeyes >/dev/null; then
    cat > "$OUT/x11.kdl" <<'K'
terminal "true"
placement "cascade"
binds {
    "Ctrl+Alt+Q" { quit; }
}
dock {
    dockapp "wmclock"
}
K
    start "$OUT/x11.kdl"
    XLOG="$OUT/waystep-x11.log"
    XDISP=$(sed 's/\x1b\[[0-9;]*m//g' "$XLOG" | grep -o "XWayland prêt display_number=[0-9]*" | grep -o "[0-9]*$")
    check "XWayland démarré" 1 "$([ -n "$XDISP" ] && echo 1 || echo 0)"
    if command -v wmclock >/dev/null; then
        check "dock-app X11 (wmclock) rangée selon la configuration" 1 \
            "$(sed 's/\x1b\[[0-9;]*m//g' "$XLOG" | grep -c 'dock-app X11 connectée app_id=WMClock slot=0')"
        shot 97-wmclock
        check "… affichée dans sa tuile (sous le Clip)" "srgb(0,0,0)" "$(pixel 97-wmclock 1218 188)"
    else
        echo "skip wmclock absent"
    fi
    # xeyes opens in cascade (content at 48,70); its width W, read with
    # xwininfo, locates the title bar and its buttons.
    DISPLAY=":$XDISP" xeyes >/dev/null 2>&1 &
    XEYES=$!
    sleep 3
    W=$(DISPLAY=":$XDISP" xwininfo -name xeyes 2>/dev/null | awk '/Width:/ {print $2}')
    shot 98-xeyes
    # Focused title is black; aim at the right end of the text, between title and buttons.
    check "fenêtre X11 décorée par Waystep (titre focalisé noir)" "srgb(0,0,0)" "$(pixel 98-xeyes $((48 + W - 30)) 52)"
    expect_fg "… avec son contenu" 98-xeyes 90 100
    if command -v wlrctl >/dev/null; then
        check "… et listée pour les barres des tâches" 1 \
            "$(env WAYLAND_DISPLAY=$(socket) wlrctl toplevel list 2>/dev/null | grep -c 'XEyes')"
    fi
    # Close button: right edge of the title bar.
    click $((48 + W - 11)) 59
    sleep 1
    check "bouton fermer : xeyes se termine" mort "$(kill -0 $XEYES 2>/dev/null && echo vivant || echo mort)"
    # xev prints the keyboard events it receives: a then b must show up
    # (uniq merges the press and release lines of the same key).
    if command -v xev >/dev/null; then
        DISPLAY=":$XDISP" xev -event keyboard >"$OUT/xev.log" 2>&1 &
        XEV=$!
        sleep 3
        xdotool key --clearmodifiers a b; sleep 1
        check "le clavier atteint l'application X11 qui a le focus" "a b" \
            "$(grep -o 'keysym 0x6[12], [ab]' "$OUT/xev.log" | awk '{print $3}' | uniq | xargs)"
        kill $XEV 2>/dev/null
    fi
    # Clipboard bridge between Wayland and X11 clients. An X client may
    # only read the selection while an X11 window has the keyboard focus
    # (xev provides one); with a Wayland window focused, the read fails.
    if command -v xclip >/dev/null && command -v wl-copy >/dev/null && command -v xev >/dev/null; then
        DISPLAY=":$XDISP" xev -event keyboard >/dev/null 2>&1 &
        XEV=$!
        sleep 3
        echo bonjour-wl | WAYLAND_DISPLAY=$(socket) timeout 5 wl-copy
        sleep 1
        check "presse-papiers : copié côté Wayland, collé côté X11" bonjour-wl \
            "$(DISPLAY=":$XDISP" timeout 5 xclip -o -selection clipboard 2>/dev/null)"
        echo bonjour-x | DISPLAY=":$XDISP" timeout 5 xclip -selection clipboard
        sleep 1
        check "presse-papiers : copié côté X11, collé côté Wayland" bonjour-x \
            "$(WAYLAND_DISPLAY=$(socket) timeout 5 wl-paste -n 2>/dev/null)"
        echo bonjour-primaire | DISPLAY=":$XDISP" timeout 5 xclip -selection primary
        sleep 1
        check "sélection primaire : X11 → Wayland" bonjour-primaire \
            "$(WAYLAND_DISPLAY=$(socket) timeout 5 wl-paste -p -n 2>/dev/null)"
        kill $XEV 2>/dev/null
        client clipwl window
        wait_line clipwl "^keyboard-enter" 5 >/dev/null
        echo secret | WAYLAND_DISPLAY=$(socket) timeout 5 wl-copy
        sleep 1
        check "… copié côté Wayland, une fenêtre Wayland au premier plan" secret \
            "$(WAYLAND_DISPLAY=$(socket) timeout 5 wl-paste -n 2>/dev/null)"
        check "… une application X11 en arrière-plan ne lit pas le presse-papiers" "" \
            "$(DISPLAY=":$XDISP" timeout 5 xclip -o -selection clipboard 2>/dev/null)"
    fi
    stop
else
    echo "skip Xwayland ou xeyes absent"
fi

# --- Menus taller than the screen (scrolling) --------------------------------
# A 60-entry menu, written by a loop into long.kdl, does not fit in 800 px:
# it is truncated with scroll arrows. Each entry writes its number to
# menu-choix.log, which proves which entry was really activated after
# scrolling (hovering the arrow, mouse wheel).
echo "== Menus plus hauts que l'écran (défilement)"
{
    echo 'terminal "foot"'
    echo 'binds { "Ctrl+Alt+Q" { quit; }; }'
    echo 'menu "Long" {'
    for i in $(seq 0 59); do
        echo "    item \"Entrée $i\" { spawn \"sh\" \"-c\" \"echo $i >>$OUT/menu-choix.log\"; }"
    done
    echo '}'
} > "$OUT/long.kdl"
: >"$OUT/menu-choix.log"
start "$OUT/long.kdl" -c true
# 60 entries, 800 px screen: 38 rows (title 22 + 38 × 20 = 782); the menu,
# moved up to fit on screen, has its title at y 18–40: row r is centered
# at y = 50 + 20 r, bottom arrow on row 37 (y 790).
xdotool mousemove 600 400 click 3; sleep 1
shot 99-menu-long
check "menu tronqué à l'écran : flèche du bas" "srgb(0,0,0)" "$(pixel 99-menu-long 600 790)"
check "… pas de flèche du haut au départ" "$WIDGET" "$(pixel 99-menu-long 600 50)"
xdotool mousemove 600 790; sleep 3
xdotool mousemove 600 400; sleep 0.5
shot 99b-menu-bas
check "survol de la flèche : défilement jusqu'en bas (flèche du haut)" "srgb(0,0,0)" "$(pixel 99b-menu-bas 600 50)"
check "… plus de flèche du bas" "$WIDGET" "$(pixel 99b-menu-bas 650 790)"
# After scrolling all the way, row 1 (y 70), under the top arrow, shows
# entry 23: entries 23 to 59 fill rows 1 to 37.
click 600 70
sleep 1
check "l'entrée cliquée est celle affichée (23)" 23 "$(tail -1 "$OUT/menu-choix.log")"
xdotool mousemove 600 400 click 3; sleep 1
# (Under Xvfb, winit sometimes receives two events per wheel notch: the
# round trip is checked rather than an exact number of entries.)
for i in $(seq 1 5); do xdotool click 5; done; sleep 0.5
shot 99c-molette
check "molette vers le bas : le menu défile (flèche du haut)" "srgb(0,0,0)" "$(pixel 99c-molette 600 50)"
# 12 notches up, more than the 5 scrolled down: back to the top, row 0
# (y 50) shows entry 0 again.
for i in $(seq 1 12); do xdotool click 4; done; sleep 0.5
click 600 50
sleep 1
check "molette vers le haut : retour à la première entrée" 0 "$(tail -1 "$OUT/menu-choix.log")"
stop

# --- Outputs: rotation (portrait) and resolution -----------------------------
# Output rotation through wlr-randr, then through the configuration
# (output { transform }). Rotated by 90°, the output has a logical space of
# 800×1280; this is checked through the dock position, the mouse input (the
# menu must open under the pointer) and the size of a grim capture.
# Then a resolution change (custom mode 1024×768): to the right of the
# output, the host window stays black.
echo "== Écrans : rotation (portrait) et résolution"
if command -v wlr-randr >/dev/null; then
    start "$OUT/features.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    if $R --output winit --transform 90 2>/dev/null; then ok "rotation de 90° acceptée"; else ko "rotation de 90° acceptée"; fi
    sleep 2
    check "… annoncée" "Transform: 90" "$($R | grep -o 'Transform: [0-9a-z-]*')"
    shot 100-portrait
    # Logical space 800×1280 shown rotated: the logical top is on the right
    # of the window, the dock logo (logical top-right corner) at the bottom
    # right.
    expect_fg "portrait : logo du dock en bas à droite de la fenêtre" 100-portrait 1248 768
    expect_bg "portrait : plus de dock en haut à droite" 100-portrait 1248 32
    xdotool mousemove 300 300 click 3; sleep 1
    shot 101-portrait-menu
    check "portrait : le menu s'ouvre sous le pointeur (entrée souris tournée)" "srgb(0,0,0)" "$(pixel 101-portrait-menu 300 345)"
    xdotool key Escape; sleep 0.5
    if command -v grim >/dev/null; then
        WAYLAND_DISPLAY=$(socket) grim "$OUT/102-grim-portrait.png" 2>/dev/null
        check "grim : capture en portrait" "800x1280" "$(identify -format %wx%h "$OUT/102-grim-portrait.png" 2>/dev/null)"
    fi
    if $R --output winit --custom-mode 1024x768 2>/dev/null; then ok "résolution 1024×768 acceptée"; else ko "résolution 1024×768 acceptée"; fi
    sleep 2
    check "… appliquée" 1 "$($R | grep -c '1024x768 px.*current')"
    shot 103-1024
    check "… la sortie fait 1024 de large" "srgb(0,0,0)" "$(pixel 103-1024 1100 400)"
    $R --output winit --transform normal --custom-mode 1280x800 2>/dev/null
    sleep 2
    shot 104-retour
    expect_fg "retour en paysage : dock en haut à droite" 104-retour 1248 32
    stop

    # 270° rotation written in the configuration, added by sed after the
    # `placement` line.
    sed 's/^placement "cascade"$/placement "cascade"\noutput "winit" { transform "270"; }/' "$OUT/features.kdl" > "$OUT/portrait.kdl"
    start "$OUT/portrait.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    check "rotation dans la configuration (output { transform })" "Transform: 270" "$($R | grep -o 'Transform: [0-9a-z-]*')"
    shot 105-portrait-270
    # 270°: the logical top is on the left, the dock logo at the top left.
    expect_fg "270° : logo du dock en haut à gauche de la fenêtre" 105-portrait-270 32 32
    stop
else
    echo "skip wlr-randr absent"
fi

# --- Preferences (waystep-prefs) ---------------------------------------------
# waystep-prefs has two faces: a command line (`set`, `list`) and a GTK4
# interface. Both talk to Waystep through its command channel (Unix socket
# waystep-wayland-N.sock in XDG_RUNTIME_DIR) and write to the configuration
# file.
echo "== Préférences (waystep-prefs)"
PREFS="$(dirname "$BIN")/waystep-prefs"
if [ -x "$PREFS" ]; then
    cp "$OUT/features.kdl" "$OUT/prefs.kdl"
    start "$OUT/prefs.kdl" -c true
    P="env WAYLAND_DISPLAY=$(socket) $PREFS"
    client a window --color 3a7d44
    expect_line "fenêtre de test" a "^configure "
    sleep 1

    # Command line: saves to the file and applies right away.
    # Command channel: silent or slow peers do not freeze Waystep.
    SOCK="$XDG_RUNTIME_DIR/waystep-$(socket).sock"
    # Six peers connect, send an incomplete message (no line ending) and
    # stay silent for 4 s; `waystep msg version` must answer anyway, in less
    # than 0.5 s.
    MUTES=""
    for _ in 1 2 3 4 5 6; do
        python3 -c 'import socket,sys,time; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.send(b"rel"); time.sleep(4)' "$SOCK" &
        MUTES="$MUTES $!"
    done
    sleep 0.5
    T0=$(date +%s%N)
    VERSION=$(WAYLAND_DISPLAY=$(socket) "$BIN" msg version 2>&1)
    T1=$(date +%s%N)
    check "canal de commande : réponse malgré six pairs muets" ok "$(echo "$VERSION" | grep -q . && echo ok || echo "$VERSION")"
    check "… sans attente (moins de 0,5 s)" ok "$([ $(( (T1 - T0) / 1000000 )) -lt 500 ] && echo ok || echo "$(( (T1 - T0) / 1000000 )) ms")"
    kill $MUTES 2>/dev/null
    # `set`: each setting is written to prefs.kdl then applied without a
    # restart; an invalid value is refused (non-zero exit code).
    $P set keyboard.layout fr >/dev/null
    check "set keyboard.layout : écrit dans la configuration" 1 "$(grep -c 'layout fr' "$OUT/prefs.kdl")"
    : >"$OUT/client-a.log"
    xdotool key --clearmodifiers q
    expect_line "… et appliqué à chaud (q en AZERTY donne a)" a "^key a"
    $P set keyboard.layout us >/dev/null
    $P set workspaces Alpha Beta >/dev/null
    check "set workspaces" 1 "$(grep -c 'workspaces Alpha Beta' "$OUT/prefs.kdl")"
    $P set output.winit.transform 270 >/dev/null
    check "set output.<nom>.transform : rotation appliquée" "rotation 270" "$($P list outputs | head -1 | cut -f4)"
    $P set output.winit.transform normal >/dev/null
    check "les commentaires du fichier sont gardés" 1 "$(grep -c '^binds' "$OUT/prefs.kdl")"
    if $P set placement partout 2>/dev/null; then ko "valeur invalide refusée"; else ok "valeur invalide refusée"; fi

    # Interface: the only open window, placed like the first one of the cascade.
    kill "$CLIENT_a" 2>/dev/null; sleep 1
    WAYLAND_DISPLAY=$(socket) GSK_RENDERER=cairo \
        "$PREFS" >"$OUT/prefs-gui.log" 2>&1 &
    PREFS_PID=$!
    sleep 8
    shot 110-prefs
    check "la fenêtre des préférences s'ouvre" vivant "$(kill -0 $PREFS_PID 2>/dev/null && echo vivant || echo mort)"
    # Outputs: the layout varies (font, decorations); labels are located by
    # OCR and the "Appliquer" (Apply) button by its accent color.
    ACCENT="srgb(53,132,228)"
    BTN=$(convert "$OUT/110-prefs.png" -fill black +opaque "$ACCENT" -fill white -opaque "$ACCENT" \
        -trim -format "%w %h %X %Y" info: 2>/dev/null | tr -d '+')
    read -r BW BH BX BY <<<"$BTN"
    read -r OX OY <<<"$(find_word "$OUT/110-prefs.png" Orientation)"
    echo "     (Appliquer ${BW}x${BH} en ${BX},${BY} ; Orientation en ${OX:-?},${OY:-?})"
    # rotate_portrait: opens the Orientation list, picks Portrait (both located
    # by OCR), moves the pointer away, then clicks the center of the Apply
    # button.
    rotate_portrait() {
        click "${OX:-0}" "${OY:-0}"; sleep 1
        shot 111-prefs-orientation
        read -r PX PY <<<"$(find_word "$OUT/111-prefs-orientation.png" Portrait)"
        click "${PX:-0}" "${PY:-0}"; sleep 1
        xdotool mousemove 700 600; sleep 0.3
        click $((BX + BW / 2)) $((BY + BH / 2)); sleep 2
    }
    # Without an answer to the confirmation prompt, the rotation is reverted
    # after 15 s (16 s wait); Tab then Enter picks "Garder" (Keep), and the
    # rotation is then kept and saved.
    rotate_portrait
    check "écrans : orientation appliquée tout de suite" "rotation 90" "$($P list outputs | head -1 | cut -f4)"
    sleep 16
    check "… et rétablie faute de confirmation" "rotation normal" "$($P list outputs | head -1 | cut -f4)"
    rotate_portrait
    xdotool key Tab Return; sleep 2
    check "« Garder » : orientation conservée" "rotation 90" "$($P list outputs | head -1 | cut -f4)"
    check "… et enregistrée" 1 "$(grep -c 'transform "90"' "$OUT/prefs.kdl")"
    check "l'application n'a pas planté" vivant "$(kill -0 $PREFS_PID 2>/dev/null && echo vivant || echo mort)"
    kill $PREFS_PID 2>/dev/null
    stop
else
    echo "skip waystep-prefs absent"
fi

# --- Interactive dock and state.kdl -----------------------------------------
# Dock changes with the mouse (keep an appicon in the dock, reorder,
# remove a tile) and their persistence: Waystep writes them to state.kdl,
# next to the configuration, which on restart takes precedence over the
# dock block of dock.kdl (KEEP_STATE=1 prevents `start` from deleting it).
echo "== Dock interactif et state.kdl"
cat >"$OUT/dock.kdl" <<'EOF'
terminal "foot"
workspaces "Un" "Deux"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+N" { miniaturize; }
    "Ctrl+Alt+2" { workspace 2; }
}
dock {
    launcher "foot"
}
EOF
STATE="$OUT/state.kdl"
# Launcher programs from state.kdl, in order, without path.
launchers() {
    grep '^ *launcher ' "$STATE" 2>/dev/null | awk '{print $2}' | tr -d '"' | sed 's#.*/##' | tr '\n' ' ' | sed 's/ $//'
}
start "$OUT/dock.kdl" -c true
# Dock tiles (x 1216–1280): logo 0–64, Clip 64–128, foot 128–192.
client a window --color 3060c8
wait_line a "^configure" 5 >/dev/null; sleep 1
# Ctrl+Alt+N miniaturizes the window: its appicon appears at the bottom
# left, then it is dragged onto the dock.
xdotool key --clearmodifiers ctrl+alt+n; sleep 1.5
shot 120-appicon
expect_fg "dock : appicon de la fenêtre miniaturisée" 120-appicon 32 768
# Appicon dropped under foot (lower half of the foot tile): docked 3rd.
drag 32 768 1248 180
check "appicon glissée sur le dock : ancrée dans state.kdl" 1 "$(grep -c 'launcher .*waystep-testclient.*app-id=.\?waystep-testclient' "$STATE" 2>/dev/null)"
check "… après foot" "foot waystep-testclient" "$(launchers)"
sleep 1
shot 121-ancree
expect_fg "… une tuile de plus dans le dock" 121-ancree 1248 224
check "… avec le témoin « lancée »" "srgb(20,20,20)" "$(pixel 121-ancree 1222 250)"
check "foot n'a pas de témoin (pas lancé)" autre "$( [ "$(pixel 121-ancree 1222 186)" = "srgb(20,20,20)" ] && echo témoin || echo autre)"
# Reorder: foot dropped under the test client's tile.
drag 1248 160 1248 245
check "glisser une tuile : ordre changé" "waystep-testclient foot" "$(launchers)"
# Current workspace remembered.
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
check "bureau courant retenu" 1 "$(grep -c '^workspace 1' "$STATE")"
stop
# Restart: the dock and workspace from state.kdl take precedence over waystep.kdl.
KEEP_STATE=1 start "$OUT/dock.kdl" -c true
shot 122-redemarre
expect_fg "redémarrage : deux lanceurs, d'après state.kdl" 122-redemarre 1248 224
check "redémarrage : bureau « Deux » rétabli" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-dock.log" | grep -c 'bureau index=1 name=Deux')"
# Desktop icons: right click on foot → "Poser sur le bureau" (last entry,
# after "Retirer du dock"; foot is the 4th tile since the reorder), then
# move, double-click launch, persistence.
xdotool mousemove 1248 224 click 3; sleep 1
click 1190 325
check "menu de tuile : Poser sur le bureau (state.kdl)" 1 "$(grep -c '^ *icon "\?foot\b' "$STATE" 2>/dev/null)"
check "… la tuile reste dans le dock" "waystep-testclient foot" "$(launchers)"
icon_xy() { grep '^ *icon "\?foot\b' "$STATE" | sed -n 's/.* x=\(-\?[0-9]*\) y=\(-\?[0-9]*\).*/\1 \2/p'; }
read -r IX IY <<<"$(icon_xy)"
shot 123a-icone-bureau
expect_fg "icône de bureau affichée" 123a-icone-bureau $((IX+32)) $((IY+32))
drag $((IX+32)) $((IY+32)) 400 300
read -r JX JY <<<"$(icon_xy)"
check "icône de bureau déplacée (state.kdl)" oui "$( [ "$JX $JY" != "$IX $IY" ] && [ $((JX+32-400)) -le 2 ] && [ $((400-JX-32)) -le 2 ] && echo oui || echo "non ($IX,$IY → $JX,$JY)")"
shot 123b-icone-deplacee
expect_fg "… dessinée à sa nouvelle place" 123b-icone-deplacee 400 300
FOOTS=$(pgrep -cx foot)
dclick 400 300; sleep 1
check "double-clic sur l'icône de bureau : lance foot" $((FOOTS+1)) "$(pgrep -cx foot)"
pkill -nx foot
# Persistence across a restart, at the same place.
stop
KEEP_STATE=1 start "$OUT/dock.kdl" -c true
shot 123c-icone-redemarre
expect_fg "redémarrage : icône de bureau rétablie" 123c-icone-redemarre 400 300
check "… à la même place dans state.kdl" "$JX $JY" "$(icon_xy)"
# Tile dropped outside the dock: removed.
drag 1248 160 600 400
check "tuile lâchée hors du dock : retirée" "foot" "$(launchers)"
# Right click → "Retirer du dock" (Remove from dock, 4th entry, after Launch,
# New drawer and Settings…; "Poser sur le bureau" comes after it).
xdotool mousemove 1248 160 click 3; sleep 1
shot 124-menu-tuile
click 1190 241
check "menu de tuile : Retirer du dock" "" "$(launchers)"
# Window: "Garder dans le dock" (Keep in dock) from the window menu.
client b window --color 3060c8
wait_line b "^configure" 5 >/dev/null; sleep 1
shot 125-fenetre
# Position of B: in the screenshot (dock excluded), B's blue is isolated;
# -trim gives the top-left corner of the content, so the title bar is
# 11 px above it.
read -r WX WY <<<"$(convert "$OUT/125-fenetre.png" -crop 1216x800+0+0 -fill black +opaque "$BLUE" -fill white -opaque "$BLUE" -trim -format "%X %Y" info: | tr -d '+')"
xdotool mousemove $((WX + 60)) $((WY - 11)) click 3; sleep 1
shot 126-menu-fenetre
# "Garder dans le dock": 8th entry (20 px each below the title).
click $((WX + 60)) $((WY - 11 + 161))
check "menu de fenêtre : Garder dans le dock" 1 "$(grep -c 'waystep-testclient' "$STATE")"
stop

# --- Settings panel of a dock icon (waystep-prefs --launcher N) --------------------
# The panel of the first launcher ("foot") opens in its own window; the
# "Commande" field is replaced, then Return ("Enregistrer"): the
# launcher changes in state.kdl and the session redraws the dock.
echo "== Réglages d'une icône du dock"
PREFS="$(dirname "$BIN")/waystep-prefs"
if [ -x "$PREFS" ]; then
    cat >"$OUT/launcher.kdl" <<'KDL'
terminal "foot"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
}
dock {
    launcher "foot"
}
KDL
    rm -f "$OUT/state.kdl"
    start "$OUT/launcher.kdl" -c true
    WAYLAND_DISPLAY=$(socket) GSK_RENDERER=cairo "$PREFS" --launcher 0 >"$OUT/launcher-gui.log" 2>&1 &
    LPID=$!
    sleep 6
    shot 200-reglages-icone
    check "le panneau de réglages s'ouvre" vivant "$(kill -0 $LPID 2>/dev/null && echo vivant || echo mort)"
    # The "Commande" field has the focus, its text selected: typing replaces
    # it, Return saves (default button).
    xdotool type --delay 30 'foot -e "htop -d 5"'
    sleep 0.5
    xdotool key Return; sleep 2
    check "« Enregistrer » : commande changée dans state.kdl" 1 \
        "$(grep -c 'launcher foot -e "htop -d 5"' "$OUT/state.kdl" 2>/dev/null)"
    check "… et le panneau se ferme" mort "$(kill -0 $LPID 2>/dev/null && echo vivant || echo mort)"
    kill $LPID 2>/dev/null
    stop
else
    echo "skip waystep-prefs absent"
fi

# --- Partial maximization -----------------------------------------------------
# maximize-vertical / maximize-horizontal (Window Maker's "Maximize
# vertically / horizontally"), bound to keys here. The usable area is
# 1216×800 points (dock on the right); a decorated window loses 22 (title)
# + 8 (resizebar) of height: full height = 770.
echo "== Maximisation verticale et horizontale"
cat >"$OUT/max.kdl" <<'KDL'
terminal "foot"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
    "Super+V" { maximize-vertical; }
    "Super+H" { maximize-horizontal; }
}
KDL
start "$OUT/max.kdl" -c true
client mx window --color 3a7d44
wait_line mx "^keyboard-enter" 5 >/dev/null; sleep 1
# (log emptied first: each step must produce its own configure)
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+v
expect_line "maximize-vertical : toute la hauteur, même largeur" mx "^configure 300 770 maximized=false"
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+h
expect_line "… puis horizontal : maximisée sur les deux axes" mx "^configure 1216 770 maximized=true"
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+h
expect_line "… à nouveau : taille libre retrouvée" mx "^configure 300 200 maximized=false"
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+h
expect_line "maximize-horizontal : toute la largeur, même hauteur" mx "^configure 1216 200 maximized=false"
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+h
expect_line "… à nouveau : restaurée" mx "^configure 300 200 maximized=false"
stop

# --- Keyboard move/resize -----------------------------------------------------
# move-resize (Super+R here): arrows move by 10 points, Ctrl+arrows resize,
# Return keeps, Escape puts the window back. Cascade placement: content at
# (48,70), title y 48–70, so (60,59) is on the title bar until the window
# moves 30 points to the right.
echo "== Déplacement et redimensionnement au clavier"
cat >"$OUT/kmove.kdl" <<'KDL'
terminal "foot"
placement "cascade"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
    "Super+R" { move-resize; }
}
KDL
start "$OUT/kmove.kdl" -c true
client km window --color 3a7d44
wait_line km "^keyboard-enter" 5 >/dev/null; sleep 1
xdotool mousemove 900 700
xdotool key --clearmodifiers super+r; sleep 0.3
: >"$OUT/client-km.log"
xdotool key Right Right Right; sleep 0.3
xdotool key ctrl+Down ctrl+Down ctrl+Down ctrl+Down ctrl+Down; sleep 0.5
expect_no_line "les flèches ne vont pas à l'application" km "^key "
expect_line "Ctrl+flèches : redimensionnée (300 × 250)" km "^configure 300 250"
xdotool key Return; sleep 0.5
shot 190-deplacee
check "flèches : déplacée de 30 points" "$BG" "$(pixel 190-deplacee 60 59)"
check "… son contenu aussi (bord droit passé de 348 à 378)" "$GREEN" "$(pixel 190-deplacee 365 100)"
# Escape: back where it was.
xdotool key --clearmodifiers super+r; sleep 0.3
xdotool key Down Down Down Down Down; sleep 0.5
shot 191-descendue
check "… descendue de 50 points (contenu à partir de y 120)" "$BG" "$(pixel 191-descendue 200 95)"
xdotool key Escape; sleep 0.5
shot 192-annule
check "Échap : la fenêtre revient à sa place" "$GREEN" "$(pixel 192-annule 200 95)"
: >"$OUT/client-km.log"
xdotool key a; sleep 0.5
expect_line "… et le clavier retourne à l'application" km "^key "
stop

# --- Workspaces on the fly ------------------------------------------------------
# Clip menu (right click on the Clip, tile 1 of the dock): the workspaces,
# "Replier", "Attirer", then "Nouveau bureau", "Supprimer le dernier
# bureau", "Renommer le bureau…". Driven by keyboard (first ↓ = first
# entry). Each change is written to the `workspaces` line of the file.
echo "== Bureaux à la volée (menu du Clip)"
cat >"$OUT/wsedit.kdl" <<'KDL'
terminal "foot"
balloons #false
workspaces "Un" "Deux"
binds {
    "Ctrl+Alt+Q" { quit; }
}
KDL
start "$OUT/wsedit.kdl" -c true
clip_menu() { # number of ↓
    xdotool mousemove 1248 96 click 3; sleep 0.8
    xdotool mousemove 900 700; sleep 0.3
    for _ in $(seq 1 "$1"); do xdotool key Down; done
    sleep 0.2
    xdotool key Return; sleep 1
}
clip_menu 5
check "« Nouveau bureau » : un troisième bureau, retenu" 1 \
    "$(grep -cE '^workspaces Un Deux "?Bureau 3"?$' "$OUT/wsedit.kdl")"
check "… et affiché" 1 \
    "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-wsedit.log" | grep -c 'bureau index=2')"
clip_menu 8
xdotool key BackSpace BackSpace BackSpace BackSpace BackSpace BackSpace BackSpace BackSpace
xdotool type --delay 50 "Atelier"
xdotool key Return; sleep 1
check "« Renommer le bureau… » : nom tapé au clavier, retenu" 1 \
    "$(grep -cE '^workspaces Un Deux "?Atelier"?$' "$OUT/wsedit.kdl")"
clip_menu 7
check "« Supprimer le dernier bureau »" 1 "$(grep -cE '^workspaces Un Deux$' "$OUT/wsedit.kdl")"
stop

# --- Application attributes (app blocks) -------------------------------------
# `app "waystep-testclient" { … }` applies to the test client's windows when
# they appear. With cascade placement, a decorated window has its content at
# (48,70) and its title at y 48–70; without a titlebar, the content starts
# at (48,48), so the pixel (60,59) shows the window's own color.
echo "== Attributs des applications"
cat >"$OUT/attrs.kdl" <<'KDL'
terminal "foot"
placement "cascade"
balloons #false
workspaces "Un" "Deux"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+2" { workspace 2; }
}
app "waystep-testclient" {
    no-titlebar
}
KDL
start "$OUT/attrs.kdl" -c true
client at1 window --color 3a7d44
wait_line at1 "^configure" 5 >/dev/null; sleep 1
shot 180-sans-titre
check "no-titlebar : pas de barre de titre" "$GREEN" "$(pixel 180-sans-titre 60 59)"
stop
# workspace 2: the window opens on the second workspace, without focus.
sed -i 's/    no-titlebar/    workspace 2/' "$OUT/attrs.kdl"
start "$OUT/attrs.kdl" -c true
client at2 window --color 3a7d44
wait_line at2 "^configure" 5 >/dev/null; sleep 1
shot 181-autre-bureau
check "workspace 2 : la fenêtre n'est pas sur le bureau courant" "$BG" "$(pixel 181-autre-bureau 100 150)"
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
shot 182-bureau-2
check "… mais sur le bureau 2" "$GREEN" "$(pixel 182-bureau-2 100 150)"
stop
# Window menu → Options: "Always on top", then "Remember for this
# application" writes the app block. Options is the 7th entry of the window
# menu; in its submenu, "Remember" is the 6th.
sed -i '/^app /,/^}/d' "$OUT/attrs.kdl"
start "$OUT/attrs.kdl" -c true
client at3 window --color 3a7d44
wait_line at3 "^keyboard-enter" 5 >/dev/null; sleep 1
xdotool mousemove 150 59 click 3; sleep 0.8
xdotool mousemove 900 700; sleep 0.3
xdotool key Down Down Down Down Down Down Down Right; sleep 0.4
xdotool key Return; sleep 0.8
xdotool mousemove 150 59 click 3; sleep 0.8
xdotool mousemove 900 700; sleep 0.3
xdotool key Down Down Down Down Down Down Down Right; sleep 0.4
xdotool key Down Down Down Down Down Return; sleep 1
check "« Retenir pour cette application » écrit le bloc app" 1 \
    "$(sed -n '/^app "\?waystep-testclient/,/^}/p' "$OUT/attrs.kdl" | grep -c 'keep-on-top')"
stop

# --- Themes ------------------------------------------------------------------
# Each of the 8 built-in themes is picked from the root menu, by keyboard.
# We check that it is written to the configuration and, for three of them,
# the color of the active title bar. `balloons #false` turns off the help
# balloons, which could cover the measured points.
echo "== Thèmes : choix dans le menu, appliqué aussitôt"
cat >"$OUT/themes.kdl" <<'KDL'
terminal "foot"
placement "cascade"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
}
dock {
    launcher "foot"
}
KDL
start "$OUT/themes.kdl" -c true
client th window --color 3a7d44
wait_line th "^keyboard-enter" 5 >/dev/null; sleep 1
# Root menu by keyboard: Settings (5th) → Themes (1st) → n-th theme.
pick_theme() {
    xdotool mousemove 900 400 click 3; sleep 0.8
    xdotool key Down Down Down Down Down Right; sleep 0.4
    xdotool key Right; sleep 0.4
    for _ in $(seq 2 "$1"); do xdotool key Down; done
    sleep 0.3
    xdotool key Return; sleep 1
}
# n: rank of the theme in the Themes submenu, in loop order; screenshots
# 161 to 168 are used for the color checks.
n=0
for t in next brushed-metal fedora debian ubuntu mint manjaro arch; do
    n=$((n + 1))
    pick_theme $n
    shot "16$n-theme-$t"
    check "thème $t : retenu dans la configuration" 1 "$(grep -cE "^theme \"?$t\"?$" "$OUT/themes.kdl")"
done
# Active title bar (content at 48,70: title y 48–70) in the theme's colors.
check "Ubuntu : barre de titre aubergine" "srgb(94,39,80)" "$(pixel 165-theme-ubuntu 80 59)"
check "Arch : barre de titre bleu Arch" "srgb(23,147,209)" "$(pixel 168-theme-arch 80 59)"
check "NeXT : barre de titre noire" "srgb(0,0,0)" "$(pixel 161-theme-next 80 59)"
# The theme checked in the menu follows the choice.
xdotool mousemove 900 400 click 3; sleep 0.8
xdotool key Down Down Down Down Down Right; sleep 0.4
xdotool key Right; sleep 0.6
shot 169-menu-themes
xdotool key Escape; sleep 0.5
stop

# --- Focus: Alt-Tab, hover, hot corners, application appicons ---------------
# "sloppy" focus mode (the hovered window takes focus and keeps it when the
# pointer moves over the desktop), Alt-Tab switcher, application appicon
# menu (Hide), bottom-left hot corner that switches to the next workspace
# after 200 ms. The workspace switch is read from Waystep's log.
echo "== Focus : Alt-Tab, survol, coins actifs, appicons d'application"
cat >"$OUT/focus.kdl" <<'KDL'
terminal "foot"
placement "cascade"
workspaces "Un" "Deux"
balloons #false
focus-mode "sloppy"
hot-corners {
    delay 200
    bottom-left { workspace-next; }
}
binds {
    "Ctrl+Alt+Q" { quit; }
    "Alt+Tab" { focus-next; }
}
KDL
start "$OUT/focus.kdl" -c true
client fa window --color 3a7d44
wait_line fa "^configure" 5 >/dev/null; sleep 1
client fb window --color 3060c8
wait_line fb "^keyboard-enter" 5 >/dev/null; sleep 1
# Pointer outside the windows, then Alt-Tab: the previous window gets focus back.
xdotool mousemove 900 600; sleep 0.5
: >"$OUT/client-fa.log"
xdotool keydown alt key Tab; sleep 0.8
shot 150-selecteur
expect_fg "Alt-Tab : sélecteur affiché au centre" 150-selecteur 608 400
xdotool keyup alt; sleep 1
expect_line "relâcher Alt : la fenêtre choisie prend le focus" fa "^keyboard-enter"
# Focus on hover: B (content 80–380 × 102–302, A raised on top up to 348,270) hovered.
: >"$OUT/client-fb.log"
xdotool mousemove 370 290; sleep 1
expect_line "survol : la fenêtre sous le pointeur prend le focus" fb "^keyboard-enter"
# Application appicon (a single application: waystep-testclient).
xdotool mousemove 32 700; sleep 0.3
xdotool mousemove 32 768 click 3; sleep 1
shot 151-menu-appli
# Menu kept on screen (y 678–800): Lancer/Launch (710), Cacher/Hide (730).
click 32 728
shot 152-cachee
check "« Cacher » : les fenêtres de l'application disparaissent" "$BG" "$(pixel 152-cachee 370 290)"
dclick 32 768
shot 153-montree
check "double-clic sur l'appicon : l'application revient" "$BLUE" "$(pixel 153-montree 370 290)"
# Bottom-left hot corner: next workspace.
xdotool mousemove 0 799; sleep 1
check "coin actif : bureau suivant" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-focus.log" | grep -c 'bureau index=1 name=Deux')"
xdotool mousemove 600 400; sleep 0.5
stop

# --- Clip and drawers --------------------------------------------------------
# The Clip keeps icons specific to each workspace; a double-click collapses
# them. A drawer is a dock tile that opens as a row of icons to the left.
# Each change is checked on screen and in state.kdl (`clip` block,
# `drawer` node).
echo "== Clip et tiroirs"
cat >"$OUT/rows.kdl" <<'KDL'
terminal "foot"
workspaces "Un" "Deux"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+1" { workspace 1; }
    "Ctrl+Alt+2" { workspace 2; }
}
dock {
    launcher "foot"
}
KDL
STATE="$OUT/state.kdl"
start "$OUT/rows.kdl" -c true
client r window --color 3060c8
wait_line r "^configure" 5 >/dev/null; sleep 1
shot 130-appli
expect_fg "appicon d'application lancée sans tuile" 130-appli 32 768
# Application appicon dropped on the Clip: kept by the workspace's Clip.
drag 32 768 1248 96
check "appicon glissée sur le Clip : retenue dans state.kdl" 1 "$(sed -n '/^clip/,/^}/p' "$STATE" | grep -c 'waystep-testclient')"
shot 131-clip
expect_fg "… icône à gauche du Clip" 131-clip 1184 96
expect_bg "… plus d'appicon en bas de l'écran" 131-clip 32 768
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
shot 132-bureau2
expect_bg "Clip d'un autre bureau : vide" 132-bureau2 1184 96
xdotool key --clearmodifiers ctrl+alt+1; sleep 1
dclick 1248 96
shot 133-replie
expect_bg "double-clic sur le Clip : icônes repliées" 133-replie 1184 96
check "… retenu dans state.kdl" 1 "$(grep -c '^clip collapsed=#true' "$STATE")"
dclick 1248 96
shot 134-deplie
expect_fg "… et dépliées" 134-deplie 1184 96
drag 1184 96 600 400
check "icône lâchée hors du Clip : retirée" 0 "$(sed -n '/^clip/,/^}/p' "$STATE" | grep -c 'waystep-testclient')"
# Drawer: menu of the foot tile → "Nouveau tiroir" (New drawer, 2nd entry).
xdotool mousemove 1248 160 click 3; sleep 1
click 1190 201
check "nouveau tiroir dans state.kdl" 1 "$(grep -c 'drawer ' "$STATE")"
shot 135-tiroir
expect_fg "… tuile du tiroir après foot" 135-tiroir 1248 224
drag 32 768 1248 224
check "appicon glissée dans le tiroir ouvert" 1 "$(sed -n '/drawer /,/}/p' "$STATE" | grep -c 'waystep-testclient')"
shot 136-tiroir-plein
expect_fg "… icône dans le tiroir" 136-tiroir-plein 1184 224
click 1248 224
shot 137-ferme
expect_bg "clic sur le tiroir : refermé" 137-ferme 1184 224
click 1248 224
shot 138-ouvert
expect_fg "… et rouvert" 138-ouvert 1184 224
stop

# --- Edges: snapping and workspace switching ---------------------------------
# A window moved close to a screen edge sticks to it (snapping). Pushed
# against the right edge longer than `edge-workspace-delay` (300 ms), it
# moves to the next workspace together with the pointer.
echo "== Bords : attraction et changement de bureau"
cat >"$OUT/edges.kdl" <<'KDL'
terminal "foot"
placement "cascade"
workspaces "Un" "Deux"
balloons #false
edge-workspace-delay 300
binds {
    "Ctrl+Alt+Q" { quit; }
}
KDL
start "$OUT/edges.kdl" -c true
client e window --color 3060c8
wait_line e "^configure" 5 >/dev/null; sleep 1
# Content at (48,70): dragged 43 pt to the left, edge 5 pt from the
# screen → stuck to the edge (10 pt snapping by default).
xdotool keydown alt; drag 200 200 157 200; xdotool keyup alt
shot 140-attraction
check "attraction : la fenêtre se colle au bord gauche" "$BLUE" "$(pixel 140-attraction 1 200)"
# Pushed against the right edge: next workspace, the window follows.
xdotool keydown alt mousemove 200 200 mousedown 1 mousemove 700 200 mousemove 1279 200; sleep 1.2
xdotool mouseup 1 keyup alt; sleep 1
check "fenêtre poussée au bord droit : bureau « Deux »" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-edges.log" | grep -c 'bureau index=1 name=Deux')"
shot 141-bureau2
check "… la fenêtre suit sur le nouveau bureau" "$BLUE" "$(pixel 141-bureau2 900 400)"
stop

# --- Window Maker import (waystep import-wmaker) -----------------------------
# A GNUstep/Defaults folder is built with the three files the import
# reads, in GNUstep's "property list" format: WindowMaker (preferences
# and shortcuts), WMRootMenu (root menu), WMState (dock and workspaces).
# The import must merge these settings into import.kdl while keeping its
# comments, back up the old file, write the dock into state.kdl and report
# what it cannot convert (RootMenuKey).
echo "== Import Window Maker (waystep import-wmaker)"
GS="$OUT/GNUstep/Defaults"
rm -rf "$OUT/GNUstep"; mkdir -p "$GS"
cat >"$GS/WindowMaker" <<'EOF'
{
  WindowPlacement = center;
  NextWorkspaceKey = "Mod1+Control+Right";
  Workspace2Key = "Mod1+2";
  RootMenuKey = F12;
}
EOF
cat >"$GS/WMRootMenu" <<'EOF'
("Mon menu",
  ("Terminal X", EXEC, "foot -T 'mon terminal'"),
  ("Bureaux", WORKSPACE_MENU),
  ("Session", ("Quitter", EXIT)))
EOF
cat >"$GS/WMState" <<'EOF'
{
  Dock = {
    Applications = (
      { Command = "#wprefs#"; Name = Logo.WMDock; Position = "0,0"; Lock = Yes; },
      { Command = foot; Name = foot.foot; Position = "0,2"; },
      { Command = "waystep-testclient window --color 3060c8"; Name = waystep-testclient.waystep-testclient; Position = "0,1"; }
    );
  };
  Workspaces = ( { Name = "Travail"; }, { Name = "Web"; } );
}
EOF
printf 'terminal "foot"\n// à garder\nbinds {\n    "Ctrl+Alt+Q" { quit; }\n}\n' >"$OUT/import.kdl"
rm -f "$OUT/state.kdl" "$OUT/import.kdl.before-import"
IMPORT=$("$BIN" import-wmaker --config "$OUT/import.kdl" "$GS" 2>&1)
check "import-wmaker : réussi" 0 $?
check "… configuration valide" ok "$("$BIN" --config "$OUT/import.kdl" --check-config >/dev/null 2>&1 && echo ok)"
check "… sauvegarde de l'ancienne" 1 "$(ls "$OUT/import.kdl.before-import" 2>/dev/null | wc -l)"
check "… commentaires et raccourcis gardés" 2 "$(grep -c '// à garder\|Ctrl+Alt+Q' "$OUT/import.kdl")"
check "… raccourcis repris" 2 "$(grep -c 'Alt+Ctrl+Right\|Alt+2' "$OUT/import.kdl")"
check "… placement, bureaux, menu" 3 "$(grep -c '^placement center\|^workspaces Travail Web\|^menu "Mon menu"' "$OUT/import.kdl")"
check "… dock dans state.kdl, dans l'ordre" "waystep-testclient foot" "$(STATE="$OUT/state.kdl"; grep '^ *launcher ' "$STATE" | awk '{print $2}' | tr -d '"' | tr '\n' ' ' | sed 's/ $//')"
check "… ce qui manque est signalé" 1 "$(echo "$IMPORT" | grep -c 'RootMenuKey')"
# Real session with the result: two launchers in the dock (foot and the
# test client; the logo is not a launcher) and the imported root menu,
# recognized by OCR ("Mon menu").
KEEP_STATE=1 start "$OUT/import.kdl" -c true
shot 130-import
expect_fg "session avec l'import : deux lanceurs au dock" 130-import 1248 224
expect_bg "… pas de troisième" 130-import 1248 288
xdotool mousemove 600 400 click 3; sleep 1
shot 131-import-menu
check "… menu racine importé" ok "$(find_word "$OUT/131-import-menu.png" Mon | grep -q . && echo ok)"
xdotool key Escape; sleep 0.5
stop

# --- Isolated applications (wp-security-context-v1) --------------------------
# The test client lists the visible Wayland globals, once connected
# normally (`globals`), once through a security context (`sandbox`, like
# Flatpak). The 8 sensitive protocols must be visible to the first and
# hidden from the second, which keeps the ordinary protocols
# (xdg_wm_base).
echo "== Applications isolées (wp-security-context-v1)"
start "$OUT/dock.kdl" -c true
NORMAL=$(WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" globals)
SANDBOXED=$(WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" sandbox)
SENSITIVE='ext_session_lock_manager_v1|zwlr_screencopy_manager_v1|zwlr_output_manager_v1|zwlr_layer_shell_v1|zwlr_foreign_toplevel_manager_v1|ext_foreign_toplevel_list_v1|waystep_dockapp_manager_v1|wp_security_context_manager_v1'
check "client ordinaire : protocoles sensibles visibles" 8 "$(echo "$NORMAL" | grep -cE "global ($SENSITIVE)$")"
check "client isolé : connecté par le bac à sable" ok "$(echo "$SANDBOXED" | grep -q 'global xdg_wm_base' && echo ok || echo "$SANDBOXED" | head -3)"
check "… aucun protocole sensible visible" 0 "$(echo "$SANDBOXED" | grep -cE "global ($SENSITIVE)$")"
stop

# --- Lock keys: event stream, toggle-lock, cnslock ---------------------------
# The compositor publishes Num/Caps/Scroll Lock on its event stream
# (`event locks …`, sent at subscription then at each change) and
# switches a lock on `waystep msg toggle-lock`, which the cnslock
# dock-app uses for its clicks.
echo "== Verrous du clavier (event locks, toggle-lock)"
start "$OUT/dock.kdl" -c true
SOCK="$XDG_RUNTIME_DIR/waystep-$(socket).sock"
python3 -c '
import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall(b"events\n")
s.settimeout(6); data = b""; end = time.time() + 6
while time.time() < end:
    try:
        chunk = s.recv(4096)
    except socket.timeout:
        break
    if not chunk:
        break
    data += chunk
open(sys.argv[2], "wb").write(data)
' "$SOCK" "$OUT/locks.log" &
SUB=$!
sleep 1
WAYLAND_DISPLAY=$(socket) "$BIN" msg toggle-lock caps >/dev/null
sleep 0.5
WAYLAND_DISPLAY=$(socket) "$BIN" msg toggle-lock caps >/dev/null
check "toggle-lock : verrou inconnu refusé" 1 "$(WAYLAND_DISPLAY=$(socket) "$BIN" msg toggle-lock shift >/dev/null 2>&1; echo $?)"
wait $SUB
check "abonnement : état des verrous envoyé d'emblée" "event locks num=0 caps=0 scroll=0" "$(sed -n 2p "$OUT/locks.log")"
check "toggle-lock caps : Caps Lock allumé puis éteint" "caps=1 caps=0" "$(grep -o 'caps=[01]' "$OUT/locks.log" | sed -n '2,3p' | tr '\n' ' ' | sed 's/ $//')"
stop

exit $fail
