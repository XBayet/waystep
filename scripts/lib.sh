#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Outils communs aux tests de bout en bout : Xvfb, lancement de Waystep,
# captures, sondes de pixels, client de test. À sourcer après `set -u`.
# Variables : BIN (waystep), OUT (dossier des captures et journaux).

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
stop() {
    xdotool key --clearmodifiers ctrl+alt+q; sleep 2
    if kill -0 "$WS" 2>/dev/null; then ko "Ctrl+Alt+Q quitte"; kill "$WS"; else ok "Ctrl+Alt+Q quitte"; fi
    WS=""
}

# --- Client de test ----------------------------------------------------------
TESTCLIENT=${TESTCLIENT:-$(dirname "$BIN")/waystep-testclient}

# Socket Wayland ouvert par Waystep dans XDG_RUNTIME_DIR.
socket() { ls "$XDG_RUNTIME_DIR" | grep -E '^wayland-[0-9]+$' | head -1; }

# client NOM ARGS… : lance le client de test, son journal dans $OUT/client-NOM.log.
client() {
    local name=$1
    shift
    : >"$OUT/client-$name.log"
    WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" "$@" >>"$OUT/client-$name.log" 2>&1 &
    eval "CLIENT_$name=$!"
}

# wait_line NOM MOTIF [SECONDES] : attend une ligne du journal du client.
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
expect_no_line() { # libellé, client, motif
    sleep "${4:-1}"
    if grep -qE "$3" "$OUT/client-$2.log" 2>/dev/null; then ko "$1 (« $3 » présent)"; else ok "$1"; fi
}
# Dernière ligne correspondant au motif.
last_line() { grep -E "$2" "$OUT/client-$1.log" | tail -1; }

# Centre du premier mot commençant par $2 dans l'image $1 (OCR tesseract).
find_word() {
    convert "$1" -resize 200% -colorspace Gray png:- 2>/dev/null |
        tesseract - - --psm 11 -l eng tsv 2>/dev/null |
        awk -F'\t' -v w="$2" '$12 ~ "^"w {printf "%d %d\n", ($7+$9/2)/2, ($8+$10/2)/2; exit}'
}
