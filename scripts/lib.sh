#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Shared helpers for the end-to-end tests: Xvfb, launching Waystep,
# screenshots, pixel probes, test client. To be sourced after `set -u`.
# Variables: BIN (waystep), OUT (folder for screenshots and logs).
#
# Principle: Waystep runs in nested mode (winit backend), i.e. as a plain
# window of a virtual X server (Xvfb, with no physical screen). xdotool
# simulates keyboard and mouse on that X server; winit forwards them to
# Waystep as real input. The result is then checked in three ways: the
# color of specific pixels of a screenshot (functions `shot`, `pixel`,
# `expect_bg`/`expect_fg`), the lines written by the test client (`client`,
# `expect_line`), and Waystep's own logs.
#
# The file is "sourced" (`. lib.sh`): it runs inside the calling script's
# shell, sharing its variables and arguments ($1).

# Paths: Waystep binary (first argument of the calling script) and output
# folder, made absolute so it stays valid after a `cd`.
BIN=${1:-target/debug/waystep}
OUT=${OUT:-smoke-out}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

# Private XDG_RUNTIME_DIR: Waystep creates its Wayland socket there
# (wayland-N). Sockets left by a previous run are deleted so that `socket`
# finds the right one. Mode 700 is required by the Wayland libraries.
export XDG_RUNTIME_DIR="$OUT/run"
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
rm -f "$XDG_RUNTIME_DIR"/wayland-*

# First free X display number between 90 and 120 (a lock file
# /tmp/.XN-lock signals an X server already running).
for n in $(seq 90 120); do
    [ -e "/tmp/.X$n-lock" ] || { DISPLAY_NUM=$n; break; }
done
export DISPLAY=":$DISPLAY_NUM"

# Virtual X server, larger than Waystep's window (1280×800 by default) so
# that the window fits entirely at (0,0). The EXIT trap stops Waystep and
# Xvfb however the script ends.
Xvfb "$DISPLAY" -screen 0 1600x1000x24 >"$OUT/xvfb.log" 2>&1 &
XVFB=$!
WS=""
cleanup() {
    [ -n "$WS" ] && kill "$WS" 2>/dev/null
    kill "$XVFB" 2>/dev/null
}
trap cleanup EXIT
sleep 2

# --- Checks ------------------------------------------------------------------
# `fail` becomes 1 at the first failure; the calling script returns it as its
# exit code. Each check prints an "ok" or "FAIL" line.
#
# count_foot / count_zombies: Waystep's child processes (live foot
# terminals, unreaped zombies), to check launching and closing.
# shot: screenshot of the whole X screen (xwd) converted to PNG in $OUT.
# pixel: color of one pixel of a screenshot, as "srgb(R,G,B)".
fail=0
count_foot() { ps -o stat=,comm= --ppid "$WS" | awk '$2=="foot" && $1 !~ /^Z/' | wc -l; }
count_zombies() { ps -o stat= --ppid "$WS" | grep -c '^Z' || true; }
shot() { xwd -root -silent | convert xwd:- "$OUT/$1.png"; }
pixel() { convert "$OUT/$1.png" -format "%[pixel:p{$2,$3}]" info:; }
ok() { echo "ok   $1"; }
ko() { echo "FAIL $1"; fail=1; }
check() { # label, expected, actual
    if [ "$2" = "$3" ]; then ok "$1"; else ko "$1 (expected $2, got $3)"; fi
}
# Background and foreground: $BG is the desktop background color, sampled by
# the calling script. expect_bg checks that a point is empty (nothing drawn
# there), expect_fg that it is occupied (any other color).
is_bg() { [ "$(pixel "$1" "$2" "$3")" = "$BG" ]; }
expect_bg() { if is_bg "$2" "$3" "$4"; then ok "$1"; else ko "$1 (pixel $3,$4 = $(pixel "$2" "$3" "$4"))"; fi; }
expect_fg() { if is_bg "$2" "$3" "$4"; then ko "$1 (pixel $3,$4 = background)"; else ok "$1"; fi; }
# Mouse gestures with xdotool: drag from (x1,y1) to (x2,y2) through the
# midpoint (so Waystep sees a real motion), double-click and click.
# The pause gives Waystep time to redraw before the next screenshot.
drag() { xdotool mousemove "$1" "$2" mousedown 1 mousemove $(( ($1+$3)/2 )) $(( ($2+$4)/2 )) mousemove "$3" "$4" mouseup 1; sleep 1.5; }
dclick() { xdotool mousemove "$1" "$2" click --repeat 2 --delay 120 1; sleep 1.5; }
click() { xdotool mousemove "$1" "$2" click 1; sleep 1.5; }

# start: validates the configuration (--check-config), launches Waystep in
# the background with its log in $OUT/waystep-NAME.log, waits for it to
# start, then gives X focus to its window so that xdotool sends keys to it.
start() { # configuration file [waystep options…]
    local config=$1
    shift
    # state.kdl (dock, workspace) from a previous section: deleted, unless
    # KEEP_STATE=1 (persistence test).
    [ "${KEEP_STATE:-0}" = 1 ] || rm -f "$(dirname "$config")/state.kdl"
    # Same for the saved session: a section must not inherit the
    # applications of the one before (the restore test keeps it with
    # KEEP_STATE=1).
    [ "${KEEP_STATE:-0}" = 1 ] || rm -f "$(dirname "$config")/session.kdl"
    # The default background is a gradient in the colors of the
    # distribution, which differs from one machine to the next: the
    # sections compare pixels with the plain background color, so they get
    # `background "plain"` unless their configuration chooses.
    grep -q '^background ' "$config" || echo 'background "plain"' >>"$config"
    "$BIN" --config "$config" --check-config >/dev/null || { ko "configuration $config"; exit 1; }
    RUST_LOG=${RUST_LOG:-waystep=debug} "$BIN" --config "$config" "$@" >"$OUT/waystep-$(basename "$config" .kdl).log" 2>&1 &
    WS=$!
    sleep 8
    xdotool windowfocus "$(xdotool search --name Waystep | head -1)"
}
# stop: quits through the Ctrl+Alt+Q shortcut, which also checks that
# Waystep shuts down cleanly; otherwise it is killed and the failure noted.
stop() {
    xdotool key --clearmodifiers ctrl+alt+q; sleep 2
    if kill -0 "$WS" 2>/dev/null; then ko "Ctrl+Alt+Q quits"; kill "$WS"; else ok "Ctrl+Alt+Q quits"; fi
    WS=""
}

# --- Test client -------------------------------------------------------------
# waystep-testclient (tools/testclient) is built next to waystep. It writes
# one line per Wayland event received (configure, keyboard-enter,
# popup-done…), which makes it possible to check what Waystep sends to
# applications, beyond what is visible on screen.
TESTCLIENT=${TESTCLIENT:-$(dirname "$BIN")/waystep-testclient}

# Wayland socket opened by Waystep in XDG_RUNTIME_DIR.
socket() { ls "$XDG_RUNTIME_DIR" | grep -E '^wayland-[0-9]+$' | head -1; }

# client NAME ARGS…: launches the test client, with its log in $OUT/client-NAME.log.
# Its pid is stored in the variable CLIENT_NAME (eval builds the variable
# name), so it can be killed later.
client() {
    local name=$1
    shift
    : >"$OUT/client-$name.log"
    WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" "$@" >>"$OUT/client-$name.log" 2>&1 &
    eval "CLIENT_$name=$!"
}

# wait_line NAME PATTERN [SECONDS]: waits for a line in the client's log.
# Polls the log every 0.2 s until the deadline ($SECONDS is bash's seconds
# counter); returns 1 if the pattern never showed up.
# The scripts empty a log (`: >file`) before an action so as not to mistake
# an old line for the expected answer.
wait_line() {
    local deadline=$(( SECONDS + ${3:-5} ))
    while [ $SECONDS -lt $deadline ]; do
        grep -qE "$2" "$OUT/client-$1.log" 2>/dev/null && return 0
        sleep 0.2
    done
    return 1
}
expect_line() { # label, client, pattern [seconds]
    if wait_line "$2" "$3" "${4:-5}"; then ok "$1"; else ko "$1 ("$3" missing from client-$2.log)"; fi
}
# Negative check: wait a fixed delay (1 s by default, 4th argument) then
# make sure the pattern did not appear.
expect_no_line() { # label, client, pattern
    sleep "${4:-1}"
    if grep -qE "$3" "$OUT/client-$2.log" 2>/dev/null; then ko "$1 ("$3" present)"; else ok "$1"; fi
}
# Last line matching the pattern.
last_line() { grep -E "$2" "$OUT/client-$1.log" | tail -1; }

# Center of the first word starting with $2 in image $1 (tesseract OCR).
# Used when the position of a label depends on the font or the theme (GTK
# preferences window). The image is scaled 2× and turned to grayscale to
# make recognition reliable; tesseract's TSV output gives each word's box
# (columns 7 to 10: left, top, width, height) and its text (column 12). awk
# computes the center, then divides by 2 to get back to screen coordinates.
find_word() {
    convert "$1" -resize 200% -colorspace Gray png:- 2>/dev/null |
        tesseract - - --psm 11 -l eng tsv 2>/dev/null |
        awk -F'\t' -v w="$2" '$12 ~ "^"w {printf "%d %d\n", ($7+$9/2)/2, ($8+$10/2)/2; exit}'
}
