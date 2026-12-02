#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# End-to-end smoke test: Waystep nested inside Xvfb, llvmpipe rendering.
# Dependencies: Xvfb, xdotool, foot, xwd, ImageMagick (convert).
# Usage: scripts/smoke.sh [path/to/waystep]   (screenshots in $OUT, default ./smoke-out)
#
# Coordinates assume the host window at (0,0), 1280×800, and foot's default
# size (700×500 pt).
#
# Method: lib.sh starts a virtual X server and launches Waystep in it as an
# ordinary window. xdotool plays the user's gestures (shortcuts, clicks,
# drags); after each gesture a screenshot is taken and the color of a few
# chosen pixels is read: background color = nothing is shown at that spot,
# any other color = something is drawn there. The foot terminal serves as a
# real application; its processes are counted to check opening and closing.
set -u

. "$(dirname "$0")/lib.sh"

# Two configurations: scale1.kdl (scale 1) with a foot launcher and the ten
# bundled dock-apps, then scale2.kdl, identical but with the "winit" output
# (the host window) at scale 2, produced by sed.
cat > "$OUT/scale1.kdl" <<'EOF'
terminal "foot"
placement "cascade"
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

# --- Scale 1 -----------------------------------------------------------------
# Startup: a terminal is opened right away (`terminal` option). The reference
# background color ($BG) is sampled in an empty area, at the bottom left of
# the desktop. The dock occupies the column x 1216–1280, in 64 px tiles:
# logo (y 0–64), Clip (64–128), foot launcher (128–192), then the dock-apps.
# Their dark LCD "screen" has the color srgb(24,28,34).
echo "== Scale 1"
start "$OUT/scale1.kdl"
check "terminal at startup" 1 "$(count_foot)"
shot 01-startup
BG=$(pixel 01-startup 1000 700)
expect_fg "dock: header tile" 01-startup 1248 32
expect_fg "dock: Clip below the header" 01-startup 1248 96
expect_fg "dock: launcher tile" 01-startup 1248 160
expect_fg "title bar decorated by Waystep" 01-startup 400 59
check "clock dock-app: screen shown in the 4th tile" "srgb(24,28,34)" "$(pixel 01-startup 1226 204)"
check "the 10 dock-apps are connected" 10 "$(grep -c 'dock-app connected' "$OUT/waystep-scale1.log")"
# Tiles 3 to 12 (after the logo, the Clip and the launcher), in configuration
# order whatever the connection order: only the calendar (tile 4) has a red
# banner. 12 tiles per column: the 13th starts a new column to the left.
LCD="srgb(24,28,34)"
for i in 3 5 6 7 8 9 10 11; do
    check "dock-app in tile $i: screen shown" "$LCD" "$(pixel 01-startup 1224 $((64 * i + 8)))"
done
check "dock-app in tile 12: second column" "$LCD" "$(pixel 01-startup 1160 8)"
# The red header of the calendar, sampled above its text: the weekday
# name changes width (WEDNESDAY reaches x 1224 at y 264).
check "dock order: the calendar is in tile 4" "srgb(196,58,48)" "$(pixel 01-startup 1224 262)"
# A click on the calendar (the "date" dock-app) is forwarded to it: it
# replaces its red banner with the month grid, hence the LCD screen at the
# point that used to be red.
click 1248 288
shot 01b-click-dockapp
check "click passed to the dock-app (month grid)" "$LCD" "$(pixel 01b-click-dockapp 1224 264)"

# Shortcuts: Ctrl+Alt+T opens a second terminal, Ctrl+Alt+W closes the
# focused window. We also check that the closed process was reaped (no
# zombie) and that focus returns to the other window: a focused title bar
# is black.
xdotool key --clearmodifiers ctrl+alt+t; sleep 4
check "Ctrl+Alt+T opens a terminal" 2 "$(count_foot)"
shot 02-two-terminals
xdotool key --clearmodifiers ctrl+alt+w; sleep 2
check "Ctrl+Alt+W closes the focused window" 1 "$(count_foot)"
check "no zombie process" 0 "$(count_zombies)"
shot 02b-after-close
check "focus goes to the remaining window (black title)" "srgb(0,0,0)" "$(pixel 02b-after-close 150 59)"

# Moves: Alt+drag anywhere in the window, then drag by the title bar. Each
# time, the old position must be background again and the new one must be
# occupied.
# Remaining window: content (48,70) 700×500, title y 48–70.
xdotool keydown alt; drag 300 300 600 500; xdotool keyup alt
shot 03-alt-drag
expect_bg "Alt+drag: old position freed" 03-alt-drag 60 60
expect_fg "Alt+drag: new position" 03-alt-drag 360 260

# Content (348,270). Drag the title bar by −200,−100 → content (148,170).
drag 698 259 498 159
shot 04-drag-title
expect_fg "dragging the title bar: new position" 04-drag-title 160 159
expect_bg "dragging the title bar: old position freed" 04-drag-title 1000 259

# Shade: a double-click on the title leaves only the title bar; a second
# double-click brings the content back.
dclick 500 159
shot 05-shade
expect_bg "double click on the title: window shaded" 05-shade 500 400
expect_fg "double click on the title: title bar kept" 05-shade 500 159
dclick 500 159
shot 06-unshade
expect_fg "second double click: window unshaded" 06-unshade 500 400

# Miniaturize: the button on the left of the title bar hides the window and
# creates an appicon at the bottom left of the screen; a double-click on the
# appicon restores the window and removes the appicon.
click 159 159
shot 07-miniaturized
expect_bg "miniaturize: window hidden" 07-miniaturized 500 400
expect_fg "miniaturize: appicon at the bottom left" 07-miniaturized 32 768
dclick 32 768
shot 08-restored
expect_fg "double click on the appicon: window restored" 08-restored 500 400
expect_bg "double click on the appicon: appicon removed" 08-restored 32 768

# Resize: drag the corner handle of the bottom bar; an area that was empty
# before the gesture must be covered after it.
# Right handle of the resize bar (y 670–678, x 820–848): +100,+100.
expect_bg "before resizing: free area" 08-restored 900 720
drag 835 674 935 774
sleep 1
shot 09-resized
expect_fg "resize by the corner handle" 09-resized 900 720

# Dock launcher: the number of foot processes proves whether an instance was
# launched or not. The tile menu opens on right click; "Launch" is
# its first entry.
# Double-click on the launcher of a running application: it is raised (as
# in Window Maker), no second instance; "Launch" opens another one.
dclick 1248 160
sleep 2
check "double click on a launcher whose application runs: no 2nd instance" 1 "$(count_foot)"
xdotool mousemove 1248 160 click 3; sleep 1
click 1190 181
sleep 2
check "tile menu: Launch opens another instance" 2 "$(count_foot)"
shot 10-launcher
# New cascaded window: title (80,80)–(780,102), close button x 758–780.
click 769 91
sleep 1
check "title bar close button" 1 "$(count_foot)"
shot 11-close
stop

# --- Scale 2 -----------------------------------------------------------------
# Same configuration, output at scale 2: logical sizes (pt) double in
# pixels. We check that window, dock and dock-apps are rendered at 2× and
# that the dock, shorter in points, wraps onto several columns.
echo "== Scale 2"
start "$OUT/scale2.kdl"
shot 20-scale2
# Usable area 448×400 pt (three dock columns): foot (700×500 pt) does not
# fit and snaps into the corner, content at (0,22) pt → (0,44) px; title
# y 0–44 px.
check "scale 2: focused title bar (black)" "srgb(0,0,0)" "$(pixel 20-scale2 400 22)"
expect_fg "scale 2: window content at 2×" 20-scale2 600 600
expect_fg "scale 2: dock tile at 128 px" 20-scale2 1180 60
check "scale 2: clock rendered at 2× (screen at 1172,408)" "srgb(24,28,34)" "$(pixel 20-scale2 1172 408)"
# 400 pt tall = 6 tiles per column: the 7th tile starts a new column to the left.
check "scale 2: the dock moves to a second column" "srgb(24,28,34)" "$(pixel 20-scale2 1044 20)"
stop

exit $fail
