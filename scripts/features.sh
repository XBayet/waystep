#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Tests de bout en bout des fonctions de gestion de fenêtres, pilotés par le
# client de test (waystep-testclient) qui journalise ce que le compositeur
# lui envoie. Mêmes dépendances que smoke.sh.
# Usage : scripts/features.sh [chemin/vers/waystep]   (journaux dans $OUT, défaut ./smoke-out)
#
# Repères (fenêtre hôte 1280×800 en 0,0, scale 1) : la première fenêtre
# s'ouvre en cascade avec son contenu en (48,70), la deuxième en (80,102).
set -u

. "$(dirname "$0")/lib.sh"

cat > "$OUT/features.kdl" <<'EOF'
terminal "foot"
placement "cascade"
binds {
    "Ctrl+Alt+Q" { quit; }
}
EOF

LCD_RED="srgb(208,64,64)"
GREEN="srgb(58,125,68)"
BLUE="srgb(48,96,200)"

echo "== Menus (popup grabs)"
start "$OUT/features.kdl" -c true
BG="srgb(84,89,110)"
client menu window --popup --color 3a7d44
expect_line "fenêtre de test configurée" menu "^configure "
sleep 1

click 100 100
expect_line "un clic ouvre le menu" menu "^popup-configure"
shot 30-menu-ouvert
check "le menu est affiché au point cliqué" "$LCD_RED" "$(pixel 30-menu-ouvert 150 150)"
expect_line "le clavier passe au menu" menu "^keyboard-enter popup"
xdotool key --clearmodifiers x
expect_line "les touches vont au menu" menu "^key x"

click 900 600
expect_line "un clic sur le bureau ferme le menu" menu "^popup-done"
shot 31-menu-ferme
check "le menu a disparu" "$GREEN" "$(pixel 31-menu-ferme 150 150)"

: >"$OUT/client-menu.log"
click 100 100
expect_line "le menu se rouvre" menu "^popup-configure"
click 150 150
expect_line "un clic dans le menu lui parvient" menu "^popup-click"
expect_no_line "… sans le fermer" menu "^popup-done"

click 1248 32
expect_line "un clic sur le dock ferme le menu" menu "^popup-done"

# Deuxième fenêtre, écartée par Alt+glisser, puis menu de la première.
client other window --color 3060c8
expect_line "deuxième fenêtre configurée" other "^configure "
sleep 1
xdotool keydown alt; drag 200 200 820 500; xdotool keyup alt
: >"$OUT/client-menu.log"
: >"$OUT/client-other.log"
click 100 100
expect_line "menu rouvert pour le test multi-fenêtres" menu "^popup-configure"
click 900 600
expect_line "un clic sur une autre fenêtre ferme le menu" menu "^popup-done"
expect_line "… et donne le focus à cette fenêtre" other "^keyboard-enter main"
stop

echo "== Placement, maximisation, plein écran"
cat > "$OUT/layout.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+M" { maximize; }
    "Ctrl+Alt+F" { fullscreen; }
}
EOF
# Zone utile : 1280 − une colonne de dock (64) = 1216 × 800 ; titre 22, barre 8.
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

client c window --maximize --color d04040
expect_line "maximisée dès l'ouverture" c "^configure 1216 770 maximized=true"
client d window --fullscreen --color d04040
expect_line "plein écran dès l'ouverture" d "^configure 1280 800 maximized=false fullscreen=true"
stop

echo "== wlr-layer-shell"
# Barre top exclusive de 30 en haut, fond d'écran en background.
YELLOW="srgb(192,192,64)"
WALL="srgb(80,48,96)"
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
click 600 10
expect_line "un clic sur la barre lui parvient" bar "^click "
expect_line "… et y ouvre un menu" bar "^popup-configure"
sleep 1
shot 52b-menu-barre
check "le menu de la barre s'affiche sous le clic, par-dessus la fenêtre" "$LCD_RED" "$(pixel 52b-menu-barre 650 50)"
click 300 600
expect_line "un clic ailleurs ferme le menu de la barre" bar "^popup-done"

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

exit $fail
