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

exit $fail
