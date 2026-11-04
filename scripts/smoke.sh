#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Test fumée de bout en bout : Waystep imbriqué dans un Xvfb, rendu llvmpipe.
# Dépendances : Xvfb, xdotool, foot, xwd, ImageMagick (convert).
# Usage : scripts/smoke.sh [chemin/vers/waystep]   (captures dans $OUT, défaut ./smoke-out)
set -u

BIN=${1:-target/debug/waystep}
OUT=${OUT:-smoke-out}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

export XDG_RUNTIME_DIR="$OUT/run"
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
rm -f "$XDG_RUNTIME_DIR"/wayland-*

# Écran X libre.
for n in $(seq 90 120); do
    [ -e "/tmp/.X$n-lock" ] || { DISPLAY_NUM=$n; break; }
done
export DISPLAY=":$DISPLAY_NUM"

cat > "$OUT/test.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+T" { terminal; }
    "Ctrl+Alt+W" { close; }
    "Ctrl+Alt+Q" { quit; }
}
EOF

Xvfb "$DISPLAY" -screen 0 1600x1000x24 >"$OUT/xvfb.log" 2>&1 &
XVFB=$!
cleanup() {
    kill "${WS:-}" 2>/dev/null
    pkill -P $$ foot 2>/dev/null
    kill "$XVFB" 2>/dev/null
}
trap cleanup EXIT
sleep 2

"$BIN" --config "$OUT/test.kdl" --check-config || exit 1

RUST_LOG=${RUST_LOG:-waystep=debug} "$BIN" --config "$OUT/test.kdl" >"$OUT/waystep.log" 2>&1 &
WS=$!
sleep 6

fail=0
# Terminaux vivants lancés par Waystep (les zombies comptent comme un échec : ils
# révèleraient un enfant non récolté).
count_foot() { ps -o stat=,comm= --ppid "$WS" | awk '$2=="foot" && $1 !~ /^Z/' | wc -l; }
count_zombies() { ps -o stat= --ppid "$WS" | grep -c '^Z' || true; }
shot() { xwd -root -silent | convert xwd:- "$OUT/$1.png"; }
check() { # libellé, attendu, obtenu
    if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1 (attendu $2, obtenu $3)"; fail=1; fi
}

WIN=$(xdotool search --name Smithay | head -1)
xdotool windowfocus "$WIN"

check "terminal au démarrage" 1 "$(count_foot)"
shot 1-demarrage

xdotool key --clearmodifiers ctrl+alt+t; sleep 4
check "Ctrl+Alt+T ouvre un terminal" 2 "$(count_foot)"
shot 2-deux-terminaux

xdotool key --clearmodifiers ctrl+alt+w; sleep 2
check "Ctrl+Alt+W ferme la fenêtre focalisée" 1 "$(count_foot)"
check "aucun processus zombie" 0 "$(count_zombies)"
shot 3-apres-fermeture

# Alt + glisser : la barre de titre du terminal restant (cascade, en 48,48) doit suivre.
pixel() { convert "$OUT/$1.png" -format "%[pixel:p{$2,$3}]" info:; }
BG=$(pixel 3-apres-fermeture 1000 700)
xdotool mousemove 300 300 keydown alt mousedown 1 mousemove 450 400 mousemove 600 500 mouseup 1 keyup alt
sleep 2
shot 4-deplacement
check "Alt+glisser : ancienne position libérée" "$BG" "$(pixel 4-deplacement 60 60)"
if [ "$(pixel 4-deplacement 360 260)" != "$BG" ]; then echo "ok   Alt+glisser : fenêtre à la nouvelle position"; else echo "FAIL Alt+glisser : fenêtre absente de la nouvelle position"; fail=1; fi

xdotool key --clearmodifiers ctrl+alt+q; sleep 2
if kill -0 "$WS" 2>/dev/null; then echo "FAIL Ctrl+Alt+Q quitte"; fail=1; else echo "ok   Ctrl+Alt+Q quitte"; fi

exit $fail
