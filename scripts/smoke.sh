#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Test fumée de bout en bout : Waystep imbriqué dans un Xvfb, rendu llvmpipe.
# Dépendances : Xvfb, xdotool, foot, xwd, ImageMagick (convert).
# Usage : scripts/smoke.sh [chemin/vers/waystep]   (captures dans $OUT, défaut ./smoke-out)
#
# Les coordonnées supposent la fenêtre hôte en (0,0), 1280×800, et la taille
# par défaut de foot (700×500 pt).
set -u

BIN=${1:-target/debug/waystep}
OUT=${OUT:-smoke-out}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

export XDG_RUNTIME_DIR="$OUT/run"
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
rm -f "$XDG_RUNTIME_DIR"/wayland-*

for n in $(seq 90 120); do
    [ -e "/tmp/.X$n-lock" ] || { DISPLAY_NUM=$n; break; }
done
export DISPLAY=":$DISPLAY_NUM"

Xvfb "$DISPLAY" -screen 0 1600x1000x24 >"$OUT/xvfb.log" 2>&1 &
XVFB=$!
WS=""
cleanup() {
    [ -n "$WS" ] && kill "$WS" 2>/dev/null
    kill "$XVFB" 2>/dev/null
}
trap cleanup EXIT
sleep 2

fail=0
count_foot() { ps -o stat=,comm= --ppid "$WS" | awk '$2=="foot" && $1 !~ /^Z/' | wc -l; }
count_zombies() { ps -o stat= --ppid "$WS" | grep -c '^Z' || true; }
shot() { xwd -root -silent | convert xwd:- "$OUT/$1.png"; }
pixel() { convert "$OUT/$1.png" -format "%[pixel:p{$2,$3}]" info:; }
ok() { echo "ok   $1"; }
ko() { echo "FAIL $1"; fail=1; }
check() { # libellé, attendu, obtenu
    if [ "$2" = "$3" ]; then ok "$1"; else ko "$1 (attendu $2, obtenu $3)"; fi
}
is_bg() { [ "$(pixel "$1" "$2" "$3")" = "$BG" ]; }
expect_bg() { if is_bg "$2" "$3" "$4"; then ok "$1"; else ko "$1 (pixel $3,$4 = $(pixel "$2" "$3" "$4"))"; fi; }
expect_fg() { if is_bg "$2" "$3" "$4"; then ko "$1 (pixel $3,$4 = fond)"; else ok "$1"; fi; }
drag() { xdotool mousemove "$1" "$2" mousedown 1 mousemove $(( ($1+$3)/2 )) $(( ($2+$4)/2 )) mousemove "$3" "$4" mouseup 1; sleep 1.5; }
dclick() { xdotool mousemove "$1" "$2" click --repeat 2 --delay 120 1; sleep 1.5; }
click() { xdotool mousemove "$1" "$2" click 1; sleep 1.5; }

start() { # fichier de configuration
    "$BIN" --config "$1" --check-config >/dev/null || { ko "configuration $1"; exit 1; }
    RUST_LOG=${RUST_LOG:-waystep=debug} "$BIN" --config "$1" >"$OUT/waystep-$(basename "$1" .kdl).log" 2>&1 &
    WS=$!
    sleep 8
    xdotool windowfocus "$(xdotool search --name Waystep | head -1)"
}
stop() {
    xdotool key --clearmodifiers ctrl+alt+q; sleep 2
    if kill -0 "$WS" 2>/dev/null; then ko "Ctrl+Alt+Q quitte"; kill "$WS"; else ok "Ctrl+Alt+Q quitte"; fi
    WS=""
}

cat > "$OUT/scale1.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+T" { terminal; }
    "Ctrl+Alt+W" { close; }
    "Ctrl+Alt+Q" { quit; }
}
dock {
    launcher "foot"
    dockapp "waystep-clock"
    dockapp "waystep-date"
    dockapp "waystep-cpu"
    dockapp "waystep-mem"
    dockapp "waystep-load"
    dockapp "waystep-disk" "/"
    dockapp "waystep-net"
    dockapp "waystep-battery"
    dockapp "waystep-temp"
    dockapp "waystep-binclock"
}
EOF
sed 's/^terminal "foot"$/terminal "foot"\noutput "winit" { scale 2.0; }/' "$OUT/scale1.kdl" > "$OUT/scale2.kdl"

echo "== Scale 1"
start "$OUT/scale1.kdl"
check "terminal au démarrage" 1 "$(count_foot)"
shot 01-demarrage
BG=$(pixel 01-demarrage 1000 700)
expect_fg "dock : tuile d'en-tête" 01-demarrage 1248 32
expect_fg "dock : tuile du lanceur" 01-demarrage 1248 96
expect_fg "barre de titre décorée par Waystep" 01-demarrage 400 59
check "dock-app horloge : écran affiché dans la 3e tuile" "srgb(24,28,34)" "$(pixel 01-demarrage 1226 140)"
check "les 10 dock-apps sont connectées" 10 "$(grep -c 'dock-app connectée' "$OUT/waystep-scale1.log")"
# Tuiles 2 à 11 (après le logo et le lanceur), dans l'ordre de la configuration
# quel que soit l'ordre de connexion : seule l'éphéméride (tuile 3) a un bandeau rouge.
LCD="srgb(24,28,34)"
for i in 2 4 5 6 7 8 9 10 11; do
    check "dock-app en tuile $i : écran affiché" "$LCD" "$(pixel 01-demarrage 1224 $((64 * i + 8)))"
done
check "ordre du dock : l'éphéméride est en tuile 3" "srgb(196,58,48)" "$(pixel 01-demarrage 1224 200)"
click 1248 224
shot 01b-clic-dockapp
check "clic transmis à la dock-app (grille du mois)" "$LCD" "$(pixel 01b-clic-dockapp 1224 200)"

xdotool key --clearmodifiers ctrl+alt+t; sleep 4
check "Ctrl+Alt+T ouvre un terminal" 2 "$(count_foot)"
shot 02-deux-terminaux
xdotool key --clearmodifiers ctrl+alt+w; sleep 2
check "Ctrl+Alt+W ferme la fenêtre focalisée" 1 "$(count_foot)"
check "aucun processus zombie" 0 "$(count_zombies)"
shot 02b-apres-fermeture
check "le focus passe à la fenêtre restante (titre noir)" "srgb(0,0,0)" "$(pixel 02b-apres-fermeture 150 59)"

# Fenêtre restante : contenu (48,70) 700×500, titre y 48–70.
xdotool keydown alt; drag 300 300 600 500; xdotool keyup alt
shot 03-alt-glisser
expect_bg "Alt+glisser : ancienne position libérée" 03-alt-glisser 60 60
expect_fg "Alt+glisser : nouvelle position" 03-alt-glisser 360 260

# Contenu (348,270). Glisser la barre de titre de −200,−100 → contenu (148,170).
drag 698 259 498 159
shot 04-glisser-titre
expect_fg "glisser la barre de titre : nouvelle position" 04-glisser-titre 160 159
expect_bg "glisser la barre de titre : ancienne position libérée" 04-glisser-titre 1000 259

dclick 500 159
shot 05-shade
expect_bg "double-clic sur le titre : fenêtre enroulée" 05-shade 500 400
expect_fg "double-clic sur le titre : barre de titre conservée" 05-shade 500 159
dclick 500 159
shot 06-unshade
expect_fg "second double-clic : fenêtre déroulée" 06-unshade 500 400

click 159 159
shot 07-miniaturise
expect_bg "miniaturiser : fenêtre masquée" 07-miniaturise 500 400
expect_fg "miniaturiser : appicon en bas à gauche" 07-miniaturise 32 768
dclick 32 768
shot 08-restaure
expect_fg "double-clic sur l'appicon : fenêtre restaurée" 08-restaure 500 400
expect_bg "double-clic sur l'appicon : appicon retirée" 08-restaure 32 768

# Poignée droite de la barre de redimensionnement (y 670–678, x 820–848) : +100,+100.
expect_bg "avant redimensionnement : zone libre" 08-restaure 900 720
drag 835 674 935 774
sleep 1
shot 09-redimensionne
expect_fg "redimensionner par la poignée d'angle" 09-redimensionne 900 720

dclick 1248 96
sleep 3
check "double-clic sur un lanceur du dock" 2 "$(count_foot)"
shot 10-lanceur
# Nouvelle fenêtre en cascade : titre (80,80)–(780,102), bouton fermer x 758–780.
click 769 91
sleep 1
check "bouton fermer de la barre de titre" 1 "$(count_foot)"
shot 11-fermer
stop

echo "== Scale 2"
start "$OUT/scale2.kdl"
shot 20-scale2
# Fenêtre en (48,70) pt → (96,140) px ; titre y 96–140 px.
check "scale 2 : barre de titre focalisée (noire)" "srgb(0,0,0)" "$(pixel 20-scale2 400 118)"
expect_fg "scale 2 : contenu de la fenêtre à 2×" 20-scale2 1300 600
expect_fg "scale 2 : tuile du dock à 128 px" 20-scale2 1180 60
check "scale 2 : horloge rendue à 2× (écran en 1172,280)" "srgb(24,28,34)" "$(pixel 20-scale2 1172 280)"
# 400 pt de haut = 6 tuiles par colonne : la 7e tuile ouvre une colonne à gauche.
check "scale 2 : le dock passe sur une deuxième colonne" "srgb(24,28,34)" "$(pixel 20-scale2 1044 20)"
stop

exit $fail
