#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Outils communs aux tests de bout en bout : Xvfb, lancement de Waystep,
# captures, sondes de pixels, client de test. À sourcer après `set -u`.
# Variables : BIN (waystep), OUT (dossier des captures et journaux).
#
# Principe : Waystep tourne en mode imbriqué (backend winit), c'est-à-dire
# comme une simple fenêtre d'un serveur X virtuel (Xvfb, sans écran
# physique). xdotool simule clavier et souris sur ce serveur X ; winit les
# transmet à Waystep comme de vraies entrées. On vérifie ensuite le
# résultat de trois façons : la couleur de pixels précis d'une capture
# d'écran (fonctions `shot`, `pixel`, `expect_bg`/`expect_fg`), les lignes
# écrites par le client de test (`client`, `expect_line`), et les journaux
# de Waystep lui-même.
#
# Le fichier est « sourcé » (`. lib.sh`) : il s'exécute dans le shell du
# script appelant, dont il partage les variables et les arguments ($1).

# Chemins : binaire de Waystep (premier argument du script appelant) et
# dossier de sortie, rendu absolu pour rester valable après un `cd`.
BIN=${1:-target/debug/waystep}
OUT=${OUT:-smoke-out}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

# XDG_RUNTIME_DIR privé : Waystep y crée son socket Wayland (wayland-N). On
# efface les sockets d'une exécution précédente pour que `socket` trouve le
# bon. Le mode 700 est exigé par les bibliothèques Wayland.
export XDG_RUNTIME_DIR="$OUT/run"
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
rm -f "$XDG_RUNTIME_DIR"/wayland-*

# Premier numéro d'affichage X libre entre 90 et 120 (un fichier verrou
# /tmp/.XN-lock signale un serveur X déjà présent).
for n in $(seq 90 120); do
    [ -e "/tmp/.X$n-lock" ] || { DISPLAY_NUM=$n; break; }
done
export DISPLAY=":$DISPLAY_NUM"

# Serveur X virtuel, plus grand que la fenêtre de Waystep (1280×800 par
# défaut) pour que celle-ci tienne entière en (0,0). Le piège EXIT arrête
# Waystep et Xvfb quelle que soit la façon dont le script se termine.
Xvfb "$DISPLAY" -screen 0 1600x1000x24 >"$OUT/xvfb.log" 2>&1 &
XVFB=$!
WS=""
cleanup() {
    [ -n "$WS" ] && kill "$WS" 2>/dev/null
    kill "$XVFB" 2>/dev/null
}
trap cleanup EXIT
sleep 2

# --- Vérifications -----------------------------------------------------------
# `fail` passe à 1 au premier échec ; le script appelant le rend comme code
# de sortie. Chaque vérification écrit une ligne « ok » ou « FAIL ».
#
# count_foot / count_zombies : processus enfants de Waystep (terminaux foot
# vivants, zombies non récoltés), pour vérifier lancement et fermeture.
# shot : capture de tout l'écran X (xwd) convertie en PNG dans $OUT.
# pixel : couleur d'un pixel d'une capture, au format « srgb(R,G,B) ».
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
# Fond et premier plan : $BG est la couleur du fond du bureau, relevée par le
# script appelant. expect_bg vérifie qu'un point est vide (rien n'y est
# dessiné), expect_fg qu'il est occupé (n'importe quelle autre couleur).
is_bg() { [ "$(pixel "$1" "$2" "$3")" = "$BG" ]; }
expect_bg() { if is_bg "$2" "$3" "$4"; then ok "$1"; else ko "$1 (pixel $3,$4 = $(pixel "$2" "$3" "$4"))"; fi; }
expect_fg() { if is_bg "$2" "$3" "$4"; then ko "$1 (pixel $3,$4 = fond)"; else ok "$1"; fi; }
# Gestes souris avec xdotool : glisser de (x1,y1) à (x2,y2) en passant par le
# milieu (pour que Waystep voie un vrai déplacement), double-clic et clic.
# La pause laisse à Waystep le temps de redessiner avant la capture suivante.
drag() { xdotool mousemove "$1" "$2" mousedown 1 mousemove $(( ($1+$3)/2 )) $(( ($2+$4)/2 )) mousemove "$3" "$4" mouseup 1; sleep 1.5; }
dclick() { xdotool mousemove "$1" "$2" click --repeat 2 --delay 120 1; sleep 1.5; }
click() { xdotool mousemove "$1" "$2" click 1; sleep 1.5; }

# start : valide la configuration (--check-config), lance Waystep en
# arrière-plan avec son journal dans $OUT/waystep-NOM.log, attend son
# démarrage, puis donne le focus X à sa fenêtre pour que xdotool y envoie
# les touches.
start() { # fichier de configuration [options de waystep…]
    local config=$1
    shift
    # state.kdl (dock, bureau) d'une section précédente : effacé, sauf si
    # KEEP_STATE=1 (test de la persistance).
    [ "${KEEP_STATE:-0}" = 1 ] || rm -f "$(dirname "$config")/state.kdl"
    "$BIN" --config "$config" --check-config >/dev/null || { ko "configuration $config"; exit 1; }
    RUST_LOG=${RUST_LOG:-waystep=debug} "$BIN" --config "$config" "$@" >"$OUT/waystep-$(basename "$config" .kdl).log" 2>&1 &
    WS=$!
    sleep 8
    xdotool windowfocus "$(xdotool search --name Waystep | head -1)"
}
# stop : quitte par le raccourci Ctrl+Alt+Q, ce qui vérifie au passage que
# Waystep s'arrête proprement ; sinon il est tué et l'échec est noté.
stop() {
    xdotool key --clearmodifiers ctrl+alt+q; sleep 2
    if kill -0 "$WS" 2>/dev/null; then ko "Ctrl+Alt+Q quitte"; kill "$WS"; else ok "Ctrl+Alt+Q quitte"; fi
    WS=""
}

# --- Client de test ----------------------------------------------------------
# waystep-testclient (tools/testclient) est compilé à côté de waystep. Il
# écrit une ligne par événement Wayland reçu (configure, keyboard-enter,
# popup-done…), ce qui permet de vérifier ce que Waystep envoie aux
# applications, au-delà de ce qui est visible à l'écran.
TESTCLIENT=${TESTCLIENT:-$(dirname "$BIN")/waystep-testclient}

# Socket Wayland ouvert par Waystep dans XDG_RUNTIME_DIR.
socket() { ls "$XDG_RUNTIME_DIR" | grep -E '^wayland-[0-9]+$' | head -1; }

# client NOM ARGS… : lance le client de test, son journal dans $OUT/client-NOM.log.
# Son pid est rangé dans la variable CLIENT_NOM (eval construit le nom de la
# variable), pour pouvoir le tuer plus tard.
client() {
    local name=$1
    shift
    : >"$OUT/client-$name.log"
    WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" "$@" >>"$OUT/client-$name.log" 2>&1 &
    eval "CLIENT_$name=$!"
}

# wait_line NOM MOTIF [SECONDES] : attend une ligne du journal du client.
# Scrute le journal toutes les 0,2 s jusqu'à l'échéance ($SECONDS est le
# compteur de secondes de bash) ; code de retour 1 si le motif n'est pas venu.
# Les scripts vident un journal (`: >fichier`) avant une action pour ne pas
# confondre une ancienne ligne avec la réponse attendue.
wait_line() {
    local deadline=$(( SECONDS + ${3:-5} ))
    while [ $SECONDS -lt $deadline ]; do
        grep -qE "$2" "$OUT/client-$1.log" 2>/dev/null && return 0
        sleep 0.2
    done
    return 1
}
expect_line() { # libellé, client, motif [secondes]
    if wait_line "$2" "$3" "${4:-5}"; then ok "$1"; else ko "$1 (« $3 » absent de client-$2.log)"; fi
}
# Vérification négative : on attend un délai fixe (1 s par défaut, 4e
# argument) puis on s'assure que le motif n'est pas apparu.
expect_no_line() { # libellé, client, motif
    sleep "${4:-1}"
    if grep -qE "$3" "$OUT/client-$2.log" 2>/dev/null; then ko "$1 (« $3 » présent)"; else ok "$1"; fi
}
# Dernière ligne correspondant au motif.
last_line() { grep -E "$2" "$OUT/client-$1.log" | tail -1; }

# Centre du premier mot commençant par $2 dans l'image $1 (OCR tesseract).
# Sert quand la position d'un libellé dépend de la police ou du thème
# (fenêtre GTK des préférences). L'image est agrandie 2× et passée en gris
# pour fiabiliser la reconnaissance ; la sortie TSV de tesseract donne pour
# chaque mot sa boîte (colonnes 7 à 10 : gauche, haut, largeur, hauteur) et
# son texte (colonne 12). awk calcule le centre puis divise par 2 pour
# revenir aux coordonnées de l'écran.
find_word() {
    convert "$1" -resize 200% -colorspace Gray png:- 2>/dev/null |
        tesseract - - --psm 11 -l eng tsv 2>/dev/null |
        awk -F'\t' -v w="$2" '$12 ~ "^"w {printf "%d %d\n", ($7+$9/2)/2, ($8+$10/2)/2; exit}'
}
