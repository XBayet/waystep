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
expect_line "test window configured" menu "^configure "
sleep 1

# Opening: click at (100,100), inside the window; the menu extends down
# and to the right of the click, hence the red at (150,150).
click 100 100
expect_line "a click opens the menu" menu "^popup-configure"
shot 30-menu-open
check "the menu is shown at the clicked point" "$LCD_RED" "$(pixel 30-menu-open 150 150)"
expect_line "the keyboard goes to the menu" menu "^keyboard-enter popup"
xdotool key --clearmodifiers x
expect_line "keys go to the menu" menu "^key x"

# Click on the desktop: the menu closes and the green window shows again.
click 900 600
expect_line "a click on the desktop closes the menu" menu "^popup-done"
shot 31-menu-closed
check "the menu is gone" "$GREEN" "$(pixel 31-menu-closed 150 150)"

# Log emptied before reopening the menu, so that lines from the first
# pass are not mistaken for the expected answer (same practice below).
: >"$OUT/client-menu.log"
click 100 100
expect_line "the menu opens again" menu "^popup-configure"
click 150 150
expect_line "a click in the menu reaches it" menu "^popup-click"
expect_no_line "… without closing it" menu "^popup-done"

# Click on the dock (logo tile): the menu closes too.
click 1248 32
expect_line "a click on the dock closes the menu" menu "^popup-done"

# Second window, moved aside with Alt+drag, then a menu on the first one.
client other window --color 3060c8
expect_line "second window configured" other "^configure "
sleep 1
# B opens in cascade on top of A; Alt+drag shifts it by +620,+300, so
# that (900,600) falls on B and (100,100) on A.
xdotool keydown alt; drag 200 200 820 500; xdotool keyup alt
: >"$OUT/client-menu.log"
: >"$OUT/client-other.log"
click 100 100
expect_line "menu reopened for the multi-window test" menu "^popup-configure"
click 900 600
expect_line "a click on another window closes the menu" menu "^popup-done"
expect_line "… and gives the focus to that window" other "^keyboard-enter main"
stop

# --- Placement, maximize, fullscreen, edge snapping --------------------------
# layout.kdl has no `placement`: smart placement by default (first free
# spot). Each state is checked twice: by the line
# `configure W H maximized=… fullscreen=… tiled=…` the client receives, and
# by the screenshot pixels (blue window where expected, dock not covered).
echo "== Placement, maximization, fullscreen"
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
# not_blue: "blue" if the pixel has B's color, "other" otherwise; used to
# check that a point is not covered by B.
not_blue() { [ "$(pixel "$1" "$2" "$3")" = "$BLUE" ] && echo blue || echo other; }
start "$OUT/layout.kdl" -c true
client a window --color 3a7d44
expect_line "window A configured" a "^configure "
sleep 1
client b window --color 3060c8
expect_line "window B configured" b "^configure "
sleep 1
shot 40-placement
check "smart placement: A in the corner of the usable area" "$GREEN" "$(pixel 40-placement 10 40)"
check "smart placement: B right of A, no overlap" "$BLUE" "$(pixel 40-placement 310 40)"

# Ctrl+Alt+M toggles maximization of the focused window (B, the last one
# opened): 1216×770, i.e. the usable area minus the title bar (22) and the
# bottom bar (8).
xdotool key --clearmodifiers ctrl+alt+m
expect_line "maximize: the usable area minus the frame" b "^configure 1216 770 maximized=true"
sleep 1
shot 41-maximized
check "maximize: the window covers the usable area" "$BLUE" "$(pixel 41-maximized 5 30)"
check "maximize: … down to the bottom of the area" "$BLUE" "$(pixel 41-maximized 1210 790)"
check "maximize: the dock is not covered" other "$(not_blue 41-maximized 1248 32)"

xdotool key --clearmodifiers ctrl+alt+m
expect_line "unmaximize: original size" b "^configure 300 200 maximized=false"
sleep 1
shot 42-restored
check "unmaximize: A visible again" "$GREEN" "$(pixel 42-restored 10 40)"
check "unmaximize: B in its place" "$BLUE" "$(pixel 42-restored 310 40)"

# Fullscreen: the whole output (1280×800), undecorated and above the
# dock; a click where the dock is then goes to the window.
xdotool key --clearmodifiers ctrl+alt+f
expect_line "fullscreen: the whole output" b "^configure 1280 800 maximized=false fullscreen=true"
sleep 1
shot 43-full-screen
check "fullscreen: no title bar" "$BLUE" "$(pixel 43-full-screen 5 5)"
check "fullscreen: the dock is covered" "$BLUE" "$(pixel 43-full-screen 1248 32)"
: >"$OUT/client-b.log"
click 1248 32
expect_line "fullscreen: a click on the former dock goes to the window" b "^click "

xdotool key --clearmodifiers ctrl+alt+f
expect_line "leave fullscreen" b "^configure 300 200 maximized=false fullscreen=false"
sleep 1
shot 44-window
check "the dock comes back on top" other "$(not_blue 44-window 1248 32)"
check "B goes back to its place" "$BLUE" "$(pixel 44-window 310 40)"

# Edge snapping: B (title at y 0–22, x 300–600) dragged against the left
# edge takes the left half of the usable area (608 × 800, frame included).
: >"$OUT/client-b.log"
drag 450 11 0 400
expect_line "left edge: left half, tiled edges" b "^configure 608 770 maximized=false .* tiled=L-TB"
sleep 1
shot 45-snapped-left
# (y 700: the bottom left is occupied by the application's appicon.)
check "… the window covers the left half" "$BLUE" "$(pixel 45-snapped-left 5 700)"
check "… and no further" other "$(not_blue 45-snapped-left 700 400)"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+Right
expect_line "snap right shortcut: right half" b "^configure 608 770 maximized=false .* tiled=-RTB"
sleep 1
shot 46-snapped-right
check "… the window covers the right half" "$BLUE" "$(pixel 46-snapped-right 1210 790)"
check "… the dock is not covered" other "$(not_blue 46-snapped-right 1248 32)"
# Grabbed at 48 % of its width: the window (300 px) gets its size back
# under the pointer, content at (556,311) after the move.
: >"$OUT/client-b.log"
drag 900 11 700 300
expect_line "moving a snapped window: free size back" b "^configure 300 200 maximized=false .* tiled=----"
sleep 1
shot 47-detached
check "… under the pointer" "$BLUE" "$(pixel 47-detached 700 400)"
: >"$OUT/client-b.log"
# Drag to the top-right corner: a quarter of the usable area (608×370,
# frame subtracted). Ctrl+Alt+R then restores the free size and the
# previous position.
drag 700 300 1279 5
expect_line "top right corner: quarter of the screen" b "^configure 608 370 maximized=false .* tiled=-RT-"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+r
expect_line "restore: free size" b "^configure 300 200 maximized=false .* tiled=----"
sleep 1
shot 48-restored
check "… at its place before snapping" "$BLUE" "$(pixel 48-restored 700 400)"
: >"$OUT/client-b.log"
# Dragging against the top edge maximizes the window; Ctrl+Alt+M restores it.
drag 700 300 600 0
expect_line "top edge: maximized" b "^configure 1216 770 maximized=true"
: >"$OUT/client-b.log"
xdotool key --clearmodifiers ctrl+alt+m
expect_line "… and restored" b "^configure 300 200 maximized=false"
sleep 1

# States requested by the client before it is first shown (--maximize,
# --fullscreen): the first configure must already apply them.
client c window --maximize --color d04040
expect_line "maximized from the start" c "^configure 1216 770 maximized=true"
client d window --fullscreen --color d04040
expect_line "fullscreen from the start" d "^configure 1280 800 maximized=false fullscreen=true"
stop

# A window larger than the usable area stays on screen. The first
# configure advises the largest size (`configure_bounds`: 1216 × 770, the
# usable area minus the frame); the test client ignores it and draws at
# 1400 × 900, as Firefox did in the live run. Waystep then shrinks it to
# the same 1216 × 770 and puts its frame in the top-left corner, with the
# bottom-right corner within reach of the pointer.
echo "== Oversized window kept on screen"
start "$OUT/layout.kdl" -c true
client e window --size 1400x900 --color 3060c8
expect_line "configure_bounds: usable area minus the frame" e "^bounds 1216 770"
expect_line "oversized window shrunk to the usable area" e "^configure 1216 770 maximized=false"
sleep 1
shot 49-oversized
check "… its title bar is on screen" other "$(not_blue 49-oversized 10 10)"
check "… its content starts below the title bar" "$BLUE" "$(pixel 49-oversized 10 30)"
check "… and reaches the bottom right of the area" "$BLUE" "$(pixel 49-oversized 1210 785)"
check "… without covering the dock" other "$(not_blue 49-oversized 1248 32)"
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
# neither: "other" if the pixel has neither of the two given colors,
# otherwise the color found (shown in the failure message).
neither() { local p; p=$(pixel "$1" "$2" "$3"); [ "$p" != "$4" ] && [ "$p" != "$5" ] && echo other || echo "$p"; }
start "$OUT/layout.kdl" -c true
client wall layer --layer background --anchor top,bottom,left,right --color 503060
expect_line "wallpaper: the whole output" wall "^layer-configure 1280 800"
client bar layer --layer top --anchor top,left,right --size 0x30 --exclusive 30 --color c0c040 --popup
expect_line "bar: the full width" bar "^layer-configure 1280 30"
sleep 1
shot 50-layers
check "the bar is shown at the top" "$YELLOW" "$(pixel 50-layers 600 10)"
check "the wallpaper replaces the plain background" "$WALL" "$(pixel 50-layers 900 600)"
check "the bar covers the former place of the dock" "$YELLOW" "$(pixel 50-layers 1248 10)"
check "the dock moves below the bar" other "$(neither 50-layers 1248 62 "$YELLOW" "$WALL")"

# Ordinary window with the panel in place: placement, maximize and
# fullscreen take the exclusive zone into account.
client w window --color 3060c8
expect_line "window configured" w "^configure "
sleep 1
shot 51-window-sub-bar
check "placement below the bar (content at y 52)" "$BLUE" "$(pixel 51-window-sub-bar 10 60)"
check "… title bar at y 30–52" other "$(neither 51-window-sub-bar 10 40 "$BLUE" "$YELLOW")"
xdotool key --clearmodifiers ctrl+alt+m
expect_line "maximize: usable area minus the exclusive bar" w "^configure 1216 740 maximized=true"
xdotool key --clearmodifiers ctrl+alt+f
expect_line "fullscreen despite the bar" w "^configure 1280 800 maximized=false fullscreen=true"
sleep 1
shot 52-full-screen
check "fullscreen covers the top bar" "$BLUE" "$(pixel 52-full-screen 600 10)"
xdotool key --clearmodifiers ctrl+alt+f
expect_line "leaving fullscreen: maximized again" w "^configure 1216 740 maximized=true fullscreen=false"
sleep 1
# The panel was launched with --popup: its menus behave like a window's
# (popup attached to the layer-shell surface).
click 600 10
expect_line "a click on the bar reaches it" bar "^click "
expect_line "… and opens a menu there" bar "^popup-configure"
sleep 1
shot 52b-menu-bar
check "the bar's menu shows below the click, above the window" "$LCD_RED" "$(pixel 52b-menu-bar 650 50)"
click 300 600
expect_line "a click elsewhere closes the bar's menu" bar "^popup-done"

# Overlay launcher with exclusive keyboard: with no anchor it is centered;
# it keeps the keyboard even when a window is clicked, until it goes away
# (process killed).
: >"$OUT/client-w.log"
client launcher layer --layer overlay --size 400x200 --keyboard exclusive --color d04040
expect_line "launcher configured at its size" launcher "^layer-configure 400 200"
expect_line "the launcher takes the keyboard" launcher "^keyboard-enter main"
expect_line "… which the window loses" w "^keyboard-leave"
sleep 1
shot 53-launcher
check "launcher centered, above everything" "$LCD_RED" "$(pixel 53-launcher 640 400)"
xdotool key --clearmodifiers x
expect_line "keys go to the launcher" launcher "^key x"
click 100 600
expect_no_line "a click on the window does not give it the keyboard back" w "^keyboard-enter"
kill "$CLIENT_launcher"
expect_line "launcher closed: the window gets the keyboard back" w "^keyboard-enter main"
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
Name=Test app
Exec=sh -c "exec $TC window --title \\\\"Test app\\\\" --color 3a7d44 >>$OUT/client-app.log 2>&1" %U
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
shot 60-menu-root
check "right click on the desktop: root menu (title)" "srgb(0,0,0)" "$(pixel 60-menu-root 600 395)"
check "… grey entries" "$WIDGET" "$(pixel 60-menu-root 630 421)"
xdotool mousemove 630 441; sleep 1
shot 61-sub-menu
# Read 2 pt under the row's top edge, above the label (which starts
# further right when the menu has icons).
check "hover: entry highlighted" "$WHITE" "$(pixel 61-sub-menu 630 433)"
check "hover: Applications submenu opened on the right" "srgb(0,0,0)" "$(pixel 61-sub-menu 775 412)"
# Applications → Accessories (Utility category of the .desktop) → "Test
# app": the click launches the test client, which writes to client-app.log.
xdotool mousemove 700 441; sleep 1
shot 62-category
check "Accessories category: its applications" "srgb(0,0,0)" "$(pixel 62-category 895 412)"
xdotool mousemove 800 441; sleep 0.5
click 800 441
expect_line "click on an application: it is launched" app "^configure "
shot 63-menu-closed
check "the menu closes" "$BG" "$(pixel 63-menu-closed 600 395)"

# Window menu: the window (300×200) is at (0,22), title y 0–22; the menu,
# kept on screen, has its title at y 0–22. Entries: Maximize (32),
# Fullscreen (52), Miniaturize (72), Shade (92), Move to (112), Snap (132),
# Options (152), Keep in dock (172), Move/resize (192), Close (212), Kill
# application (232).
xdotool mousemove 150 11 click 3; sleep 1
click 150 32
expect_line "window menu: Maximize" app "^configure 1216 770 maximized=true"
xdotool mousemove 150 11 click 3; sleep 1
click 150 32
expect_line "window menu: Unmaximize" app "^configure 300 200 maximized=false"
sleep 1
xdotool mousemove 150 11 click 3; sleep 1
click 150 72
shot 64-miniaturized
check "window menu: Miniaturize" "$BG" "$(pixel 64-miniaturized 10 40)"

# Window list (middle click): one entry, the miniaturized window.
xdotool mousemove 600 400 click 2; sleep 1
shot 65-list
check "middle click: window list" "$WIDGET" "$(pixel 65-list 676 421)"
click 600 421
shot 66-restored
check "window list: the window is restored" "$GREEN" "$(pixel 66-restored 10 40)"

# A click outside the menu closes it without reaching the window.
: >"$OUT/client-app.log"
xdotool mousemove 600 400 click 3; sleep 1
click 100 100
expect_no_line "a click outside the menu does not go to the window" app "^click "
shot 67-closed-by-click
check "… but closes the menu" "$BG" "$(pixel 67-closed-by-click 600 395)"

# Keyboard: ↓ ↓ → opens Applications, Escape closes everything.
xdotool mousemove 600 400 click 3; sleep 1
xdotool mousemove 900 700; sleep 0.5
xdotool key Down Down Right; sleep 1
shot 68-keyboard
check "keyboard: ↓ ↓ → opens the submenu" "srgb(0,0,0)" "$(pixel 68-keyboard 775 412)"
check "… its first entry highlighted" "$WHITE" "$(pixel 68-keyboard 750 441)"
xdotool key Escape; sleep 1
shot 69-escape
check "Escape closes the menus" "$BG" "$(pixel 69-escape 775 412)"
expect_no_line "menu keys do not go to the window" app "^key "

# "Kill application" (last entry) cuts the client's connection: the client
# notices it through a protocol error.
xdotool mousemove 150 11 click 3; sleep 1
click 150 232
expect_line "window menu: Kill application" app "^protocol-error"
sleep 1
shot 69b-killed
check "… and its window disappears" "$BG" "$(pixel 69b-killed 10 40)"

# Session → Save Session: session.kdl is written, Waystep keeps running.
xdotool mousemove 600 400 click 3; sleep 1
xdotool mousemove 630 521; sleep 1
click 700 521
sleep 1
if test -f "$OUT/session.kdl"; then ok "Session → Save Session (session.kdl)"; else ko "Session → Save Session (session.kdl)"; fi
# Session → Exit → confirmation submenu → "Save session and exit":
# the session is rewritten, then Waystep leaves. Submenu entries are 20
# points high: Save Session (521), Clear Session (541), Restart (561),
# Exit (581); the confirmation opens to the right, its first entry
# ("Save session and exit") facing the Exit entry.
xdotool mousemove 600 400 click 3; sleep 1
xdotool mousemove 630 521; sleep 1
xdotool mousemove 700 581; sleep 1
click 850 581
sleep 2
if kill -0 "$WS" 2>/dev/null; then ko "Session → Exit → Save session and exit"; kill "$WS"; else ok "Session → Exit → Save session and exit"; fi
WS=""

# --- Session restore on startup --------------------------------------------
# Where Window Maker restarts the saved applications: a window is open and
# moved, the session saved by the menu, Waystep quit by the shortcut
# (without saving: the saved file stays as it is), Waystep restarted with
# the same configuration — the saved application is re-launched and put
# back where it was. (The re-launched process writes to Waystep's log, not
# to client-save.log: the check is on screen.)
echo "== Session restore"
rm -f "$OUT/session.kdl"
KEEP_STATE=1 start "$OUT/menu.kdl" -c true
client save window --title Restored --color 5050c0
expect_line "session window open" save "^configure "
sleep 1
SESSION_BLUE="srgb(80,80,192)"
# Alt+drag by (0, +400): away from the place smart placement gives, and
# clear of the root menu opened at (600,400).
xdotool keydown alt; drag 100 100 100 500; xdotool keyup alt
shot 70a-session-moved
check "window moved before saving" "$SESSION_BLUE" "$(pixel 70a-session-moved 50 470)"
xdotool mousemove 600 400 click 3; sleep 1
xdotool mousemove 630 521; sleep 1
click 700 521
sleep 1
check "Save Session writes the application" 1 "$(grep -c 'waystep-testclient' "$OUT/session.kdl" 2>/dev/null)"
stop
KEEP_STATE=1 start "$OUT/menu.kdl" -c true
sleep 3
shot 70b-session-restored
check "session restored: application launched again, at its place" "$SESSION_BLUE" "$(pixel 70b-session-restored 50 470)"
check "… not where a new window would open" "$BG" "$(pixel 70b-session-restored 60 60)"
stop
pkill -f -- '--title Restored' 2>/dev/null
rm -f "$OUT/session.kdl"

# --- Workspaces and Clip -----------------------------------------------------
# Three named workspaces. The workspace is switched by shortcut, by the Clip
# arrows (tile under the dock logo), by the window list and by the
# workspaces menu; windows of a hidden workspace are hidden and
# deactivated. A window is also sent to another workspace, by shortcut and
# through the window menu.
echo "== Workspaces and Clip"
cat > "$OUT/ws.kdl" <<'EOF'
terminal "foot"
workspaces "One" "Two" "Three"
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
check "Clip: arrow to the next workspace" "$ARROW" "$(pixel 70-clip 1274 68)"
check "Clip: arrow to the previous workspace" "$ARROW" "$(pixel 70-clip 1220 124)"
# A on workspace 1; when switching to workspace 2, A is hidden and
# deactivated, and B opens at the free spot (the same corner as A).
client a window --color 3a7d44
expect_line "window A on workspace 1" a "^configure "
sleep 1
: >"$OUT/client-a.log"
xdotool key --clearmodifiers ctrl+alt+2
expect_line "workspace 2: A no longer active" a "activated=false"
shot 71-workspace2
check "workspace 2: A no longer shown" "$BG" "$(pixel 71-workspace2 10 40)"
client b window --color 3060c8
expect_line "window B on workspace 2" b "^configure "
sleep 1
shot 72-b
check "B takes the free place of workspace 2" "$BLUE" "$(pixel 72-b 10 40)"
: >"$OUT/client-a.log"
xdotool key --clearmodifiers ctrl+alt+1
expect_line "back to workspace 1: A gets the keyboard back" a "^keyboard-enter main"
shot 73-workspace1
check "workspace 1: A shown again, B hidden" "$GREEN" "$(pixel 73-workspace1 10 40)"
# Clip arrows: next (workspace 2, B visible), then previous (workspace 1,
# A visible).
click 1274 68
shot 74-clip-next
check "Clip arrow: next workspace" "$BLUE" "$(pixel 74-clip-next 10 40)"
click 1220 124
shot 75-clip-previous
check "Clip arrow: previous workspace" "$GREEN" "$(pixel 75-clip-previous 10 40)"

# Ctrl+Alt+Shift+3 sends A (focused) to workspace 3: it disappears from
# workspace 1.
xdotool key --clearmodifiers ctrl+alt+shift+3
sleep 1
shot 76-moved
check "send A to workspace 3" "$BG" "$(pixel 76-moved 10 40)"
# Window list: B (Two) at 421, A (Three) at 441.
: >"$OUT/client-a.log"
xdotool mousemove 600 400 click 2; sleep 1
click 600 441
expect_line "window list: A, on another workspace, takes the keyboard back" a "^keyboard-enter main"
shot 77-list
check "… we switch to its workspace" "$GREEN" "$(pixel 77-list 10 40)"

# Right click on the Clip: workspaces menu (kept on screen, x 1160–1280,
# title y 85–107): One (117), Two (137), • Three (157).
xdotool mousemove 1248 96 click 3; sleep 1
click 1200 117
shot 78-menu-workspaces
check "workspaces menu: workspace 1 (empty)" "$BG" "$(pixel 78-menu-workspaces 10 40)"

# Window menu by keyboard: ↓×5 = Move to, → then Enter = "One".
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
xdotool mousemove 150 11 click 3; sleep 1
xdotool mousemove 600 700; sleep 0.5
xdotool key Down Down Down Down Down Right Return; sleep 1
shot 79-move-to
check "window menu → Move to → One" "$BG" "$(pixel 79-move-to 10 40)"
xdotool key --clearmodifiers ctrl+alt+1; sleep 1
shot 79b-arrival
check "… B is on workspace 1" "$BLUE" "$(pixel 79b-arrival 10 40)"
stop

# --- Lock (ext-session-lock) and idle (ext-idle-notify) ---------------------
# The test client in `lock` mode plays the role of a lock screen (like
# swaylock). While locked, only its surface is shown and it receives all
# input; Waystep's shortcuts are inactive.
echo "== Locking and idle"
start "$OUT/features.kdl" -c true
client a window --color 3a7d44
expect_line "test window configured" a "^configure "
sleep 1
: >"$OUT/client-a.log"
client lk lock --color d04040
expect_line "lock confirmed (locked)" lk "^locked"
expect_line "lock surface at the size of the screen" lk "^lock-configure 1280 800"
expect_line "… which receives the keyboard" lk "^keyboard-enter main"
sleep 1
shot 80-locked
check "only the lock surface is shown" "$LCD_RED" "$(pixel 80-locked 100 100)"
check "… dock included" "$LCD_RED" "$(pixel 80-locked 1248 32)"
xdotool key --clearmodifiers x
expect_line "keys go to the lock" lk "^key x"
expect_no_line "… and not to the window" a "^key "
click 10 40
expect_line "clicks too" lk "^click "
xdotool key --clearmodifiers ctrl+alt+q; sleep 2
check "shortcuts are inactive (Ctrl+Alt+Q does not quit)" alive "$(kill -0 "$WS" 2>/dev/null && echo alive || echo dead)"
xdotool key --clearmodifiers u
expect_line "unlock" lk "^unlocked"
expect_line "the window gets the keyboard back" a "^keyboard-enter main"
sleep 1
shot 81-unlocked
check "the desktop comes back" "$GREEN" "$(pixel 81-unlocked 100 100)"

# Lock client killed without unlocking: the session stays locked, screen
# hidden (plain background, no windows), and a new client can take over
# the lock and then unlock.
client lk2 lock --color d04040
expect_line "second lock" lk2 "^lock-configure"
sleep 1
kill -9 "$CLIENT_lk2"; sleep 1
shot 82-client-dead
check "lock client killed: the screen stays hidden" "$BG" "$(pixel 82-client-dead 100 100)"
client lk3 lock --color d04040
expect_line "a new client can take the lock over" lk3 "^locked"
expect_line "… and receive the keyboard" lk3 "^keyboard-enter main"
xdotool key --clearmodifiers u
expect_line "… then unlock" lk3 "^unlocked"
sleep 1
shot 83-resumed
check "the desktop comes back after takeover" "$GREEN" "$(pixel 83-resumed 100 100)"

# swayidle (if installed) subscribes to idle notifications: "idle" after
# 2 s without input, "resume" on the first mouse motion.
if command -v swayidle >/dev/null; then
    : >"$OUT/swayidle.log"
    WAYLAND_DISPLAY=$(socket) swayidle -w timeout 2 "echo idle >>$OUT/swayidle.log" \
        resume "echo resume >>$OUT/swayidle.log" >/dev/null 2>&1 &
    SWAYIDLE=$!
    sleep 4
    check "swayidle: idle reported" idle "$(head -1 "$OUT/swayidle.log")"
    xdotool mousemove 300 300 mousemove 310 310; sleep 1
    check "swayidle: resumed at the first input" resume "$(sed -n 2p "$OUT/swayidle.log")"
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
echo "== Screenshots (wlr-screencopy)"
if command -v grim >/dev/null; then
    start "$OUT/features.kdl" -c true
    client a window --color 3a7d44
    expect_line "test window configured" a "^configure "
    sleep 1
    shot 90-screen
    convert "$OUT/90-screen.png" -crop 1280x800+0+0 +repage "$OUT/90-screen-output.png"
    if WAYLAND_DISPLAY=$(socket) grim "$OUT/90-grim.png" 2>"$OUT/grim.log"; then
        ok "grim: capture of the output"
        diff=$(compare -metric AE -fuzz 2% "$OUT/90-screen-output.png" "$OUT/90-grim.png" null: 2>&1)
        check "grim: identical to the screen" 0 "${diff%% *}"
    else
        ko "grim: capture of the output ($(cat "$OUT/grim.log"))"
    fi
    if WAYLAND_DISPLAY=$(socket) grim -g "60,80 100x50" "$OUT/91-grim-zone.png" 2>>"$OUT/grim.log"; then
        check "grim -g: size of the area" "100x50" "$(identify -format %wx%h "$OUT/91-grim-zone.png")"
        check "grim -g: content of the area" "$GREEN" "$(convert "$OUT/91-grim-zone.png" -format "%[pixel:p{10,10}]" info:)"
    else
        ko "grim -g: capture of an area ($(cat "$OUT/grim.log"))"
    fi
    client lk lock --color d04040
    expect_line "session locked" lk "^locked"
    if WAYLAND_DISPLAY=$(socket) grim "$OUT/92-grim-lock.png" 2>/dev/null; then
        ko "no capture while locked"
    else
        ok "no capture while locked"
    fi
    xdotool key --clearmodifiers u
    expect_line "unlock" lk "^unlocked"
    stop
else
    echo "skip grim absent"
fi

# --- Taskbars (wlr-foreign-toplevel-management) with wlrctl -----------------
# An external client lists the windows and acts on them: activate,
# miniaturize, maximize, close (including a miniaturized window). Each
# action is checked through the target client's log or on screen.
echo "== Task bars (wlr-foreign-toplevel-management)"
if command -v wlrctl >/dev/null; then
    start "$OUT/features.kdl" -c true
    client a window --title alpha --color 3a7d44
    expect_line "window alpha" a "^configure "
    sleep 1
    client b window --title beta --color 3060c8
    expect_line "window beta" b "^configure "
    sleep 1
    W="env WAYLAND_DISPLAY=$(socket) wlrctl toplevel"
    check "window list" 2 "$($W list 2>/dev/null | grep -cE ': (alpha|beta)$')"
    : >"$OUT/client-a.log"
    $W focus title:alpha
    expect_line "activate: alpha receives the keyboard" a "^keyboard-enter main"
    # beta alone at (370,290): alpha (48,70)–(348,270), beta (80,102)–(380,302).
    $W minimize title:beta; sleep 1
    shot 95-minimized
    check "miniaturize: beta disappears" "$BG" "$(pixel 95-minimized 370 290)"
    expect_fg "… and becomes an appicon" 95-minimized 32 768
    $W maximize title:alpha
    expect_line "maximize alpha" a "^configure 1216 770 maximized=true"
    $W close title:beta
    expect_line "close beta (miniaturized)" b "^close"
    stop
else
    echo "skip wlrctl absent"
fi

# --- Output configuration (wlr-output-management) with wlr-randr -------------
# The nested output is called "winit". The scale is changed (checked through
# what wlr-randr reports and on screen: dock tile at 128 px), a mode that is
# not offered is checked to be refused, then the scale goes back to 1.
echo "== Output configuration (wlr-output-management)"
if command -v wlr-randr >/dev/null; then
    start "$OUT/features.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    check "wlr-randr: the output is listed" 1 "$($R 2>/dev/null | grep -c '^winit')"
    if $R --output winit --scale 2 2>/dev/null; then ok "wlr-randr --scale 2 accepted"; else ko "wlr-randr --scale 2 accepted"; fi
    sleep 2
    check "… the scale is advertised" "Scale: 2.000000" "$($R | grep -o 'Scale: [0-9.]*')"
    shot 96-scale2
    expect_fg "… and applied (dock tile at 128 px)" 96-scale2 1180 60
    if $R --output winit --mode 800x600 2>/dev/null; then ko "mode the output does not offer: refused"; else ok "mode the output does not offer: refused"; fi
    $R --output winit --scale 1 2>/dev/null
    sleep 1
    check "back to scale 1" "Scale: 1.000000" "$($R | grep -o 'Scale: [0-9.]*')"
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
echo "== XWayland and Window Maker dock-apps"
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
    XDISP=$(sed 's/\x1b\[[0-9;]*m//g' "$XLOG" | grep -o "XWayland ready display_number=[0-9]*" | grep -o "[0-9]*$")
    check "XWayland started" 1 "$([ -n "$XDISP" ] && echo 1 || echo 0)"
    if command -v wmclock >/dev/null; then
        check "X11 dock-app (wmclock) placed as configured" 1 \
            "$(sed 's/\x1b\[[0-9;]*m//g' "$XLOG" | grep -c 'X11 dock-app connected app_id=WMClock slot=0')"
        shot 97-wmclock
        check "… shown in its tile (below the Clip)" "srgb(0,0,0)" "$(pixel 97-wmclock 1218 188)"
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
    check "X11 window decorated by Waystep (black focused title)" "srgb(0,0,0)" "$(pixel 98-xeyes $((48 + W - 30)) 52)"
    expect_fg "… with its content" 98-xeyes 90 100
    if command -v wlrctl >/dev/null; then
        check "… and listed for task bars" 1 \
            "$(env WAYLAND_DISPLAY=$(socket) wlrctl toplevel list 2>/dev/null | grep -c 'XEyes')"
    fi
    # Close button: right edge of the title bar.
    click $((48 + W - 11)) 59
    sleep 1
    check "close button: xeyes exits" dead "$(kill -0 $XEYES 2>/dev/null && echo alive || echo dead)"
    # xev prints the keyboard events it receives: a then b must show up
    # (uniq merges the press and release lines of the same key).
    if command -v xev >/dev/null; then
        DISPLAY=":$XDISP" xev -event keyboard >"$OUT/xev.log" 2>&1 &
        XEV=$!
        sleep 3
        xdotool key --clearmodifiers a b; sleep 1
        check "the keyboard reaches the focused X11 application" "a b" \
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
        echo hello-wl | WAYLAND_DISPLAY=$(socket) timeout 5 wl-copy
        sleep 1
        check "clipboard: copied on the Wayland side, pasted on the X11 side" hello-wl \
            "$(DISPLAY=":$XDISP" timeout 5 xclip -o -selection clipboard 2>/dev/null)"
        echo hello-x | DISPLAY=":$XDISP" timeout 5 xclip -selection clipboard
        sleep 1
        check "clipboard: copied on the X11 side, pasted on the Wayland side" hello-x \
            "$(WAYLAND_DISPLAY=$(socket) timeout 5 wl-paste -n 2>/dev/null)"
        echo hello-primary | DISPLAY=":$XDISP" timeout 5 xclip -selection primary
        sleep 1
        check "primary selection: X11 → Wayland" hello-primary \
            "$(WAYLAND_DISPLAY=$(socket) timeout 5 wl-paste -p -n 2>/dev/null)"
        kill $XEV 2>/dev/null
        client clipwl window
        wait_line clipwl "^keyboard-enter" 5 >/dev/null
        echo secret | WAYLAND_DISPLAY=$(socket) timeout 5 wl-copy
        sleep 1
        check "… copied on the Wayland side, a Wayland window in front" secret \
            "$(WAYLAND_DISPLAY=$(socket) timeout 5 wl-paste -n 2>/dev/null)"
        # What matters is that the Wayland text does not reach X11: the X
        # side may still answer with an older X11 selection of its own
        # (the earlier xclip may still own it), which leaks nothing.
        X_READ=$(DISPLAY=":$XDISP" timeout 5 xclip -o -selection clipboard 2>/dev/null)
        check "… an X11 application in the background does not read the clipboard" protected \
            "$([ "$X_READ" = secret ] && echo leaked || echo protected)"
    fi
    stop
else
    echo "skip Xwayland ou xeyes absent"
fi

# --- Menus taller than the screen (scrolling) --------------------------------
# A 60-entry menu, written by a loop into long.kdl, does not fit in 800 px:
# it is truncated with scroll arrows. Each entry writes its number to
# menu-choice.log, which proves which entry was really activated after
# scrolling (hovering the arrow, mouse wheel).
echo "== Menus taller than the screen (scrolling)"
{
    echo 'terminal "foot"'
    echo 'binds { "Ctrl+Alt+Q" { quit; }; }'
    echo 'menu "Long" {'
    for i in $(seq 0 59); do
        echo "    item \"Entry $i\" { spawn \"sh\" \"-c\" \"echo $i >>$OUT/menu-choice.log\"; }"
    done
    echo '}'
} > "$OUT/long.kdl"
: >"$OUT/menu-choice.log"
start "$OUT/long.kdl" -c true
# 60 entries, 800 px screen: 38 rows (title 22 + 38 × 20 = 782); the menu,
# moved up to fit on screen, has its title at y 18–40: row r is centered
# at y = 50 + 20 r, bottom arrow on row 37 (y 790).
xdotool mousemove 600 400 click 3; sleep 1
shot 99-menu-long
check "menu cut at the screen: bottom arrow" "srgb(0,0,0)" "$(pixel 99-menu-long 600 790)"
check "… no top arrow at first" "$WIDGET" "$(pixel 99-menu-long 600 50)"
xdotool mousemove 600 790; sleep 3
xdotool mousemove 600 400; sleep 0.5
shot 99b-menu-bottom
check "hovering the arrow: scrolls to the bottom (top arrow)" "srgb(0,0,0)" "$(pixel 99b-menu-bottom 600 50)"
check "… no more bottom arrow" "$WIDGET" "$(pixel 99b-menu-bottom 650 790)"
# After scrolling all the way, row 1 (y 70), under the top arrow, shows
# entry 23: entries 23 to 59 fill rows 1 to 37.
click 600 70
sleep 1
check "the clicked entry is the one shown (23)" 23 "$(tail -1 "$OUT/menu-choice.log")"
xdotool mousemove 600 400 click 3; sleep 1
# (Under Xvfb, winit sometimes receives two events per wheel notch: the
# round trip is checked rather than an exact number of entries.)
for i in $(seq 1 5); do xdotool click 5; done; sleep 0.5
shot 99c-wheel
check "wheel down: the menu scrolls (top arrow)" "srgb(0,0,0)" "$(pixel 99c-wheel 600 50)"
# 12 notches up, more than the 5 scrolled down: back to the top, row 0
# (y 50) shows entry 0 again.
for i in $(seq 1 12); do xdotool click 4; done; sleep 0.5
click 600 50
sleep 1
check "wheel up: back to the first entry" 0 "$(tail -1 "$OUT/menu-choice.log")"
stop

# --- Outputs: rotation (portrait) and resolution -----------------------------
# Output rotation through wlr-randr, then through the configuration
# (output { transform }). Rotated by 90°, the output has a logical space of
# 800×1280; this is checked through the dock position, the mouse input (the
# menu must open under the pointer) and the size of a grim capture.
# Then a resolution change (custom mode 1024×768): to the right of the
# output, the host window stays black.
echo "== Outputs: rotation (portrait) and resolution"
if command -v wlr-randr >/dev/null; then
    start "$OUT/features.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    if $R --output winit --transform 90 2>/dev/null; then ok "90° rotation accepted"; else ko "90° rotation accepted"; fi
    sleep 2
    check "… advertised" "Transform: 90" "$($R | grep -o 'Transform: [0-9a-z-]*')"
    shot 100-portrait
    # Logical space 800×1280 shown rotated: the logical top is on the right
    # of the window, the dock logo (logical top-right corner) at the bottom
    # right.
    expect_fg "portrait: dock logo at the bottom right of the window" 100-portrait 1248 768
    expect_bg "portrait: no more dock at the top right" 100-portrait 1248 32
    xdotool mousemove 300 300 click 3; sleep 1
    shot 101-portrait-menu
    check "portrait: the menu opens under the pointer (rotated mouse input)" "srgb(0,0,0)" "$(pixel 101-portrait-menu 300 345)"
    xdotool key Escape; sleep 0.5
    if command -v grim >/dev/null; then
        WAYLAND_DISPLAY=$(socket) grim "$OUT/102-grim-portrait.png" 2>/dev/null
        check "grim : capture en portrait" "800x1280" "$(identify -format %wx%h "$OUT/102-grim-portrait.png" 2>/dev/null)"
    fi
    if $R --output winit --custom-mode 1024x768 2>/dev/null; then ok "1024×768 resolution accepted"; else ko "1024×768 resolution accepted"; fi
    sleep 2
    check "… applied" 1 "$($R | grep -c '1024x768 px.*current')"
    shot 103-1024
    check "… the output is 1024 wide" "srgb(0,0,0)" "$(pixel 103-1024 1100 400)"
    $R --output winit --transform normal --custom-mode 1280x800 2>/dev/null
    sleep 2
    shot 104-back
    expect_fg "back to landscape: dock at the top right" 104-back 1248 32
    stop

    # 270° rotation written in the configuration, added by sed after the
    # `placement` line.
    sed 's/^placement "cascade"$/placement "cascade"\noutput "winit" { transform "270"; }/' "$OUT/features.kdl" > "$OUT/portrait.kdl"
    start "$OUT/portrait.kdl" -c true
    R="env WAYLAND_DISPLAY=$(socket) timeout 5 wlr-randr"
    check "rotation in the configuration (output { transform })" "Transform: 270" "$($R | grep -o 'Transform: [0-9a-z-]*')"
    shot 105-portrait-270
    # 270°: the logical top is on the left, the dock logo at the top left.
    expect_fg "270°: dock logo at the top left of the window" 105-portrait-270 32 32
    stop
else
    echo "skip wlr-randr absent"
fi

# --- Preferences (waystep-prefs) ---------------------------------------------
# waystep-prefs has two faces: a command line (`set`, `list`) and a GTK4
# interface. Both talk to Waystep through its command channel (Unix socket
# waystep-wayland-N.sock in XDG_RUNTIME_DIR) and write to the configuration
# file.
echo "== Preferences (waystep-prefs)"
PREFS="$(dirname "$BIN")/waystep-prefs"
if [ -x "$PREFS" ]; then
    cp "$OUT/features.kdl" "$OUT/prefs.kdl"
    start "$OUT/prefs.kdl" -c true
    P="env WAYLAND_DISPLAY=$(socket) $PREFS"
    client a window --color 3a7d44
    expect_line "test window" a "^configure "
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
    check "command channel: reply despite six silent peers" ok "$(echo "$VERSION" | grep -q . && echo ok || echo "$VERSION")"
    check "… without waiting (under 0.5 s)" ok "$([ $(( (T1 - T0) / 1000000 )) -lt 500 ] && echo ok || echo "$(( (T1 - T0) / 1000000 )) ms")"
    kill $MUTES 2>/dev/null
    # `set`: each setting is written to prefs.kdl then applied without a
    # restart; an invalid value is refused (non-zero exit code).
    $P set keyboard.layout fr >/dev/null
    check "set keyboard.layout: written to the configuration" 1 "$(grep -c 'layout fr' "$OUT/prefs.kdl")"
    : >"$OUT/client-a.log"
    xdotool key --clearmodifiers q
    expect_line "… and applied live (q in AZERTY gives a)" a "^key a"
    $P set keyboard.layout us >/dev/null
    $P set workspaces Alpha Beta >/dev/null
    check "set workspaces" 1 "$(grep -c 'workspaces Alpha Beta' "$OUT/prefs.kdl")"
    $P set output.winit.transform 270 >/dev/null
    check "set output.<name>.transform: rotation applied" "rotation 270" "$($P list outputs | head -1 | cut -f4)"
    $P set output.winit.transform normal >/dev/null
    check "the file's comments are kept" 1 "$(grep -c '^binds' "$OUT/prefs.kdl")"
    if $P set placement everywhere 2>/dev/null; then ko "invalid value refused"; else ok "invalid value refused"; fi

    # Interface: the only open window, placed like the first one of the cascade.
    kill "$CLIENT_a" 2>/dev/null; sleep 1
    WAYLAND_DISPLAY=$(socket) GSK_RENDERER=cairo \
        "$PREFS" >"$OUT/prefs-gui.log" 2>&1 &
    PREFS_PID=$!
    sleep 8
    shot 110-prefs
    check "the preferences window opens" alive "$(kill -0 $PREFS_PID 2>/dev/null && echo alive || echo dead)"
    # Outputs: the layout varies (font, decorations); labels are located by
    # OCR and the "Apply" button by its accent color.
    ACCENT="srgb(53,132,228)"
    BTN=$(convert "$OUT/110-prefs.png" -fill black +opaque "$ACCENT" -fill white -opaque "$ACCENT" \
        -trim -format "%w %h %X %Y" info: 2>/dev/null | tr -d '+')
    read -r BW BH BX BY <<<"$BTN"
    read -r OX OY <<<"$(find_word "$OUT/110-prefs.png" Orientation)"
    echo "     (Apply ${BW}x${BH} at ${BX},${BY}; Orientation at ${OX:-?},${OY:-?})"
    # Not found: what the screen shows, to tell a missing window from an
    # OCR or layout difference (the CI's screenshots are not always at hand).
    if [ -z "$OX" ] || [ "${BW:-1}" -le 1 ]; then
        echo "     OCR of 110-prefs:"
        convert "$OUT/110-prefs.png" -resize 200% -colorspace Gray png:- 2>/dev/null |
            tesseract - - --psm 11 -l eng tsv 2>/dev/null |
            awk -F'\t' 'NR > 1 && $12 != "" {printf "%s ", $12} END {print ""}' | fold -w 150 | sed 's/^/       /'
        echo "     most frequent colors:"
        convert "$OUT/110-prefs.png" -format %c histogram:info:- 2>/dev/null |
            sort -rn | head -6 | sed 's/^/       /'
        # The screenshot itself, small, as base64 between markers.
        echo "     SCREENSHOT-BEGIN $(convert "$OUT/110-prefs.png" -resize 50% -colors 32 png:- | base64 -w0) SCREENSHOT-END"
        echo "     prefs log:"
        tail -15 "$OUT/prefs-gui.log" | sed 's/^/       /'
    fi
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
    # after 15 s (16 s wait); Tab then Enter picks "Keep", and the
    # rotation is then kept and saved.
    rotate_portrait
    check "outputs: orientation applied at once" "rotation 90" "$($P list outputs | head -1 | cut -f4)"
    sleep 16
    check "… and reverted without confirmation" "rotation normal" "$($P list outputs | head -1 | cut -f4)"
    rotate_portrait
    xdotool key Tab Return; sleep 2
    check "'Keep': orientation kept" "rotation 90" "$($P list outputs | head -1 | cut -f4)"
    check "… and saved" 1 "$(grep -c 'transform "90"' "$OUT/prefs.kdl")"
    check "the application did not crash" alive "$(kill -0 $PREFS_PID 2>/dev/null && echo alive || echo dead)"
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
echo "== Interactive dock and state.kdl"
cat >"$OUT/dock.kdl" <<'EOF'
terminal "foot"
workspaces "One" "Two"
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
expect_fg "dock: appicon of the miniaturized window" 120-appicon 32 768
# Appicon dropped under foot (lower half of the foot tile): docked 3rd.
drag 32 768 1248 180
check "appicon dragged onto the dock: docked in state.kdl" 1 "$(grep -c 'launcher .*waystep-testclient.*app-id=.\?waystep-testclient' "$STATE" 2>/dev/null)"
check "… after foot" "foot waystep-testclient" "$(launchers)"
sleep 1
shot 121-snapped
expect_fg "… one more tile in the dock" 121-snapped 1248 224
check "… with the 'running' indicator" "srgb(20,20,20)" "$(pixel 121-snapped 1222 250)"
check "foot has no indicator (not running)" other "$( [ "$(pixel 121-snapped 1222 186)" = "srgb(20,20,20)" ] && echo indicator || echo other)"
# Reorder: foot dropped under the test client's tile.
drag 1248 160 1248 245
check "dragging a tile: order changed" "waystep-testclient foot" "$(launchers)"
# Current workspace remembered.
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
check "current workspace remembered" 1 "$(grep -c '^workspace 1' "$STATE")"
stop
# Restart: the dock and workspace from state.kdl take precedence over waystep.kdl.
KEEP_STATE=1 start "$OUT/dock.kdl" -c true
shot 122-restarted
expect_fg "restart: two launchers, from state.kdl" 122-restarted 1248 224
check "restart: workspace 'Two' restored" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-dock.log" | grep -c 'workspace index=1 name=Two')"
# Desktop icons: right click on foot → "Pin to desktop" (last entry,
# after "Remove from dock"; foot is the 4th tile since the reorder), then
# move, double-click launch, persistence.
xdotool mousemove 1248 224 click 3; sleep 1
click 1190 325
check "tile menu: Pin to desktop (state.kdl)" 1 "$(grep -c '^ *icon "\?foot\b' "$STATE" 2>/dev/null)"
check "… the tile stays in the dock" "waystep-testclient foot" "$(launchers)"
icon_xy() { grep '^ *icon "\?foot\b' "$STATE" | sed -n 's/.* x=\(-\?[0-9]*\) y=\(-\?[0-9]*\).*/\1 \2/p'; }
read -r IX IY <<<"$(icon_xy)"
shot 123a-icon-workspace
expect_fg "desktop icon shown" 123a-icon-workspace $((IX+32)) $((IY+32))
drag $((IX+32)) $((IY+32)) 400 300
read -r JX JY <<<"$(icon_xy)"
check "desktop icon moved (state.kdl)" yes "$( [ "$JX $JY" != "$IX $IY" ] && [ $((JX+32-400)) -le 2 ] && [ $((400-JX-32)) -le 2 ] && echo yes || echo "no ($IX,$IY → $JX,$JY)")"
shot 123b-icon-moved
expect_fg "… drawn at its new place" 123b-icon-moved 400 300
FOOTS=$(pgrep -cx foot)
dclick 400 300; sleep 1
check "double click on the desktop icon: launches foot" $((FOOTS+1)) "$(pgrep -cx foot)"
pkill -nx foot
# Persistence across a restart, at the same place.
stop
KEEP_STATE=1 start "$OUT/dock.kdl" -c true
shot 123c-icon-restarted
expect_fg "restart: desktop icon restored" 123c-icon-restarted 400 300
check "… at the same place in state.kdl" "$JX $JY" "$(icon_xy)"
# Tile dropped outside the dock: removed.
drag 1248 160 600 400
check "tile dropped out of the dock: removed" "foot" "$(launchers)"
# Right click → "Remove from dock" (4th entry, after Launch,
# New drawer and Settings…; "Pin to desktop" comes after it).
xdotool mousemove 1248 160 click 3; sleep 1
shot 124-menu-tile
click 1190 241
check "tile menu: Remove from dock" "" "$(launchers)"
# Window: "Keep in dock" from the window menu.
client b window --color 3060c8
wait_line b "^configure" 5 >/dev/null; sleep 1
shot 125-window
# Position of B: in the screenshot (dock excluded), B's blue is isolated;
# -trim gives the top-left corner of the content, so the title bar is
# 11 px above it.
read -r WX WY <<<"$(convert "$OUT/125-window.png" -crop 1216x800+0+0 -fill black +opaque "$BLUE" -fill white -opaque "$BLUE" -trim -format "%X %Y" info: | tr -d '+')"
xdotool mousemove $((WX + 60)) $((WY - 11)) click 3; sleep 1
shot 126-menu-window
# "Keep in dock": 8th entry (20 px each below the title).
click $((WX + 60)) $((WY - 11 + 161))
check "window menu: Keep in dock" 1 "$(grep -c 'waystep-testclient' "$STATE")"
stop

# --- Dragging the appicon of a running application ------------------------
# A running application without a tile has an appicon at the bottom left
# too (not only a miniaturized window). While it is dragged, its icon must
# follow the pointer: the ghost was only looked up among miniaturized
# windows, so nothing was drawn until the drop (live run, 2026-12-20). The
# drag is split so that the screenshot is taken with the button held.
echo "== Dragging the appicon of a running application"
cat >"$OUT/appdrag.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+Q" { quit; }
}
dock {
    launcher "foot"
}
EOF
start "$OUT/appdrag.kdl" -c true
client ad window --color 3060c8
wait_line ad "^configure" 5 >/dev/null; sleep 1
shot 127-appicon-running
expect_fg "running application: appicon at the bottom left" 127-appicon-running 32 768
xdotool mousemove 32 768 mousedown 1 mousemove 300 600 mousemove 600 400; sleep 1
shot 128-appicon-dragged
expect_fg "dragging it: the icon follows the pointer" 128-appicon-dragged 600 400
# Dropped under foot (lower half of the foot tile, x 1216–1280, y 128–192).
xdotool mousemove 1248 180 mouseup 1; sleep 1.5
check "… dropped on the dock: docked in state.kdl" 1 "$(grep -c 'launcher .*waystep-testclient' "$OUT/state.kdl" 2>/dev/null)"
stop

# --- Launcher matched to a reverse-DNS app_id --------------------------------
# A launcher without `app-id=` is known by its program name, while many
# applications announce a reverse-DNS app_id (Konsole: org.kde.konsole).
# The window must still light the launcher's "running" indicator, take no
# appicon of its own, and a double click on the tile must raise it rather
# than start a second instance (live run, 2026-12-20).
echo "== Launcher matched to a reverse-DNS app_id"
cat >"$OUT/revdns.kdl" <<'EOF'
terminal "foot"
binds {
    "Ctrl+Alt+Q" { quit; }
}
dock {
    launcher "waystep-testclient" "window" "--app-id" "org.example.waystep-testclient"
}
EOF
start "$OUT/revdns.kdl" -c true
# Dock tiles (x 1216–1280): logo 0–64, Clip 64–128, launcher 128–192.
client rd window --app-id org.example.waystep-testclient --color 3060c8
wait_line rd "^configure" 5 >/dev/null; sleep 1
shot 129-reverse-dns
check "reverse-DNS app_id: the launcher shows 'running'" "srgb(20,20,20)" "$(pixel 129-reverse-dns 1222 186)"
expect_bg "… and the window has no appicon of its own" 129-reverse-dns 32 768
dclick 1248 160
check "… double click raises it, no second instance" 1 "$(pgrep -fc 'waystep-testclient window --app-id org.example' || true)"
stop

# --- Settings panel of a dock icon (waystep-prefs --launcher N) --------------------
# The panel of the first launcher ("foot") opens in its own window; the
# "Command" field is replaced, then Return ("Save"): the
# launcher changes in state.kdl and the session redraws the dock.
echo "== Settings of a dock icon"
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
    shot 200-settings-icon
    check "the settings panel opens" alive "$(kill -0 $LPID 2>/dev/null && echo alive || echo dead)"
    # The "Command" field has the focus, its text selected: typing replaces
    # it, Return saves (default button).
    xdotool type --delay 30 'foot -e "htop -d 5"'
    sleep 0.5
    xdotool key Return; sleep 2
    check "'Save': command changed in state.kdl" 1 \
        "$(grep -c 'launcher foot -e "htop -d 5"' "$OUT/state.kdl" 2>/dev/null)"
    check "… and the panel closes" dead "$(kill -0 $LPID 2>/dev/null && echo alive || echo dead)"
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
echo "== Vertical and horizontal maximization"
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
expect_line "maximize-vertical: full height, same width" mx "^configure 300 770 maximized=false"
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+h
expect_line "… then horizontal: maximized on both axes" mx "^configure 1216 770 maximized=true"
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+h
expect_line "… again: free size back" mx "^configure 300 200 maximized=false"
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+h
expect_line "maximize-horizontal: full width, same height" mx "^configure 1216 200 maximized=false"
: >"$OUT/client-mx.log"
xdotool key --clearmodifiers super+h
expect_line "… again: restored" mx "^configure 300 200 maximized=false"
stop

# --- Keyboard move/resize -----------------------------------------------------
# move-resize (Super+R here): arrows move by 10 points, Ctrl+arrows resize,
# Return keeps, Escape puts the window back. Cascade placement: content at
# (48,70), title y 48–70, so (60,59) is on the title bar until the window
# moves 30 points to the right.
echo "== Moving and resizing with the keyboard"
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
expect_no_line "arrows do not go to the application" km "^key "
expect_line "Ctrl+arrows: resized (300 × 250)" km "^configure 300 250"
xdotool key Return; sleep 0.5
shot 190-moved
check "arrows: moved by 30 points" "$BG" "$(pixel 190-moved 60 59)"
check "… its content too (right edge from 348 to 378)" "$GREEN" "$(pixel 190-moved 365 100)"
# Escape: back where it was.
xdotool key --clearmodifiers super+r; sleep 0.3
xdotool key Down Down Down Down Down; sleep 0.5
shot 191-moved-down
check "… moved down by 50 points (content from y 120)" "$BG" "$(pixel 191-moved-down 200 95)"
xdotool key Escape; sleep 0.5
shot 192-cancelled
check "Escape: the window goes back to its place" "$GREEN" "$(pixel 192-cancelled 200 95)"
: >"$OUT/client-km.log"
xdotool key a; sleep 0.5
expect_line "… and the keyboard goes back to the application" km "^key "
stop

# --- Workspaces on the fly ------------------------------------------------------
# Clip menu (right click on the Clip, tile 1 of the dock): the workspaces,
# "Collapse icons", "Autoattract icons", then "New workspace", "Remove
# last workspace", "Rename workspace…". Driven by keyboard (first ↓ = first
# entry). Each change is written to the `workspaces` line of the file.
echo "== Workspaces on the fly (Clip menu)"
cat >"$OUT/wsedit.kdl" <<'KDL'
terminal "foot"
balloons #false
workspaces "One" "Two"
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
check "'New workspace': a third workspace, saved" 1 \
    "$(grep -cE '^workspaces One Two "?Workspace 3"?$' "$OUT/wsedit.kdl")"
check "… and shown" 1 \
    "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-wsedit.log" | grep -c 'workspace index=2')"
clip_menu 8
# The prompt starts with the current name ("Workspace 3"): erase it.
xdotool key --repeat 12 BackSpace
xdotool type --delay 50 "Workshop"
xdotool key Return; sleep 1
check "'Rename workspace…': name typed on the keyboard, saved" 1 \
    "$(grep -cE '^workspaces One Two "?Workshop"?$' "$OUT/wsedit.kdl")"
clip_menu 7
check "'Remove last workspace'" 1 "$(grep -cE '^workspaces One Two$' "$OUT/wsedit.kdl")"
stop

# --- Application attributes (app blocks) -------------------------------------
# `app "waystep-testclient" { … }` applies to the test client's windows when
# they appear. With cascade placement, a decorated window has its content at
# (48,70) and its title at y 48–70; without a titlebar, the content starts
# at (48,48), so the pixel (60,59) shows the window's own color.
echo "== Application attributes"
cat >"$OUT/attrs.kdl" <<'KDL'
terminal "foot"
placement "cascade"
balloons #false
workspaces "One" "Two"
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
shot 180-no-title
check "no-titlebar: no title bar" "$GREEN" "$(pixel 180-no-title 60 59)"
stop
# workspace 2: the window opens on the second workspace, without focus.
sed -i 's/    no-titlebar/    workspace 2/' "$OUT/attrs.kdl"
start "$OUT/attrs.kdl" -c true
client at2 window --color 3a7d44
wait_line at2 "^configure" 5 >/dev/null; sleep 1
shot 181-other-workspace
check "workspace 2: the window is not on the current workspace" "$BG" "$(pixel 181-other-workspace 100 150)"
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
shot 182-workspace-2
check "… but on workspace 2" "$GREEN" "$(pixel 182-workspace-2 100 150)"
stop
# Window Maker's per-window flags. Content of a decorated window: (48,70);
# the resizebar occupies y 270–278, and the close button the right 22 px of
# the titlebar (x 326–348). `no-titlebar-buttons` must leave the window
# alive on a click where the close button would be (it then acts on the
# title), and `no-resizebar` must uncover the background below the content.
cat >"$OUT/attrs2.kdl" <<'KDL'
terminal "foot"
placement "cascade"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+M" { maximize; }
}
app "waystep-testclient" {
    no-titlebar-buttons
    no-resizebar
}
KDL
start "$OUT/attrs2.kdl" -c true
client atb window --color 3a7d44
wait_line atb "^configure" 5 >/dev/null; sleep 1
shot 183-no-buttons
check "no-resizebar: nothing below the content" "$BG" "$(pixel 183-no-buttons 100 274)"
: >"$OUT/client-atb.log"
xdotool mousemove 336 59 click 1; sleep 1
shot 184-click-no-button
check "no-titlebar-buttons: a click where the close button was does not close" "$GREEN" "$(pixel 184-click-no-button 100 150)"
stop
# full-maximize: the window covers the whole host window (1280 wide),
# not just the usable area (1216, the dock column left out).
sed -i 's/    no-titlebar-buttons/    full-maximize/; /    no-resizebar/d' "$OUT/attrs2.kdl"
start "$OUT/attrs2.kdl" -c true
client atm window --color 3a7d44
wait_line atm "^configure" 5 >/dev/null; sleep 1
xdotool key --clearmodifiers ctrl+alt+m
expect_line "full-maximize: the whole output" atm "^configure 1280 770 maximized=true"
sleep 1
shot 185-full-max
stop
# start-hidden (like StartMiniaturized): the window is iconified as soon
# as it appears; only its appicon remains, at the bottom-left slot (0–64,
# y 736–800).
sed -i 's/    full-maximize/    start-hidden/' "$OUT/attrs2.kdl"
start "$OUT/attrs2.kdl" -c true
client ath window --color 3a7d44
wait_line ath "^configure" 5 >/dev/null; sleep 1
shot 186-hidden
not_bg() { [ "$(pixel "$1" "$2" "$3")" = "$BG" ] && echo bg || echo other; }
check "start-hidden: the window is not shown" "$BG" "$(pixel 186-hidden 100 150)"
check "start-hidden: its appicon is at the bottom left" other "$(not_bg 186-hidden 32 768)"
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
check "'Remember for this application' writes the app block" 1 \
    "$(sed -n '/^app "\?waystep-testclient/,/^}/p' "$OUT/attrs.kdl" | grep -c 'keep-on-top')"
stop

# --- Themes ------------------------------------------------------------------
# Each of the 8 built-in themes is picked from the root menu, by keyboard.
# We check that it is written to the configuration and, for three of them,
# the color of the active title bar. `balloons #false` turns off the help
# balloons, which could cover the measured points.
echo "== Themes: chosen in the menu, applied at once"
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
    check "theme $t: saved in the configuration" 1 "$(grep -cE "^theme \"?$t\"?$" "$OUT/themes.kdl")"
done
# Active title bar (content at 48,70: title y 48–70) in the theme's colors.
check "Ubuntu: aubergine title bar" "srgb(94,39,80)" "$(pixel 165-theme-ubuntu 80 59)"
check "Arch: Arch blue title bar" "srgb(23,147,209)" "$(pixel 168-theme-arch 80 59)"
check "NeXT: black title bar" "srgb(0,0,0)" "$(pixel 161-theme-next 80 59)"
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
echo "== Focus: Alt-Tab, hover, hot corners, application appicons"
cat >"$OUT/focus.kdl" <<'KDL'
terminal "foot"
placement "cascade"
workspaces "One" "Two"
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
shot 150-switcher
expect_fg "Alt-Tab: switcher shown in the center" 150-switcher 608 400
xdotool keyup alt; sleep 1
expect_line "releasing Alt: the chosen window takes the focus" fa "^keyboard-enter"
# Focus on hover: B (content 80–380 × 102–302, A raised on top up to 348,270) hovered.
: >"$OUT/client-fb.log"
xdotool mousemove 370 290; sleep 1
expect_line "hover: the window under the pointer takes the focus" fb "^keyboard-enter"
# Application appicon (a single application: waystep-testclient).
xdotool mousemove 32 700; sleep 0.3
xdotool mousemove 32 768 click 3; sleep 1
shot 151-menu-app
# Menu kept on screen (y 678–800): Launch (710), Hide (730).
click 32 728
shot 152-hidden
check "'Hide': the application's windows disappear" "$BG" "$(pixel 152-hidden 370 290)"
dclick 32 768
shot 153-shown
check "double click on the appicon: the application comes back" "$BLUE" "$(pixel 153-shown 370 290)"
# Bottom-left hot corner: next workspace.
xdotool mousemove 0 799; sleep 1
check "hot corner: next workspace" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-focus.log" | grep -c 'workspace index=1 name=Two')"
xdotool mousemove 600 400; sleep 0.5
stop

# --- Clip and drawers --------------------------------------------------------
# The Clip keeps icons specific to each workspace; a double-click collapses
# them. A drawer is a dock tile that opens as a row of icons to the left.
# Each change is checked on screen and in state.kdl (`clip` block,
# `drawer` node).
echo "== Clip and drawers"
cat >"$OUT/rows.kdl" <<'KDL'
terminal "foot"
workspaces "One" "Two"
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
shot 130-app
expect_fg "appicon of an application launched without a tile" 130-app 32 768
# Application appicon dropped on the Clip: kept by the workspace's Clip.
drag 32 768 1248 96
check "appicon dragged onto the Clip: saved in state.kdl" 1 "$(sed -n '/^clip/,/^}/p' "$STATE" | grep -c 'waystep-testclient')"
shot 131-clip
expect_fg "… icon to the left of the Clip" 131-clip 1184 96
expect_bg "… no more appicon at the bottom of the screen" 131-clip 32 768
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
shot 132-workspace2
expect_bg "Clip of another workspace: empty" 132-workspace2 1184 96
xdotool key --clearmodifiers ctrl+alt+1; sleep 1
dclick 1248 96
shot 133-collapsed
expect_bg "double click on the Clip: icons collapsed" 133-collapsed 1184 96
check "… saved in state.kdl" 1 "$(grep -c '^clip collapsed=#true' "$STATE")"
dclick 1248 96
shot 134-expanded
expect_fg "… and expanded" 134-expanded 1184 96
drag 1184 96 600 400
check "icon dropped out of the Clip: removed" 0 "$(sed -n '/^clip/,/^}/p' "$STATE" | grep -c 'waystep-testclient')"
# Drawer: menu of the foot tile → "New drawer" (2nd entry).
xdotool mousemove 1248 160 click 3; sleep 1
click 1190 201
check "new drawer in state.kdl" 1 "$(grep -c 'drawer ' "$STATE")"
shot 135-drawer
expect_fg "… drawer tile after foot" 135-drawer 1248 224
drag 32 768 1248 224
check "appicon dragged into the open drawer" 1 "$(sed -n '/drawer /,/}/p' "$STATE" | grep -c 'waystep-testclient')"
shot 136-drawer-full
expect_fg "… icon in the drawer" 136-drawer-full 1184 224
click 1248 224
shot 137-closed
expect_bg "click on the drawer: closed" 137-closed 1184 224
click 1248 224
shot 138-open
expect_fg "… and opened again" 138-open 1184 224
stop

# --- Edges: snapping and workspace switching ---------------------------------
# A window moved close to a screen edge sticks to it (snapping). Pushed
# against the right edge longer than `edge-workspace-delay` (300 ms), it
# moves to the next workspace together with the pointer.
echo "== Edges: resistance and workspace switching"
cat >"$OUT/edges.kdl" <<'KDL'
terminal "foot"
placement "cascade"
workspaces "One" "Two"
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
shot 140-resistance
check "resistance: the window sticks to the left edge" "$BLUE" "$(pixel 140-resistance 1 200)"
# Pushed against the right edge: next workspace, the window follows.
xdotool keydown alt mousemove 200 200 mousedown 1 mousemove 700 200 mousemove 1279 200; sleep 1.2
xdotool mouseup 1 keyup alt; sleep 1
check "window pushed to the right edge: workspace 'Two'" 1 "$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-edges.log" | grep -c 'workspace index=1 name=Two')"
shot 141-workspace2
check "… the window follows on the new workspace" "$BLUE" "$(pixel 141-workspace2 900 400)"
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
("Imported",
  ("Terminal X", EXEC, "foot -T 'my terminal'"),
  ("Workspaces", WORKSPACE_MENU),
  ("Session", ("Exit", EXIT)))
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
  Workspaces = ( { Name = "Work"; }, { Name = "Web"; } );
}
EOF
printf 'terminal "foot"\n// keep me\nbinds {\n    "Ctrl+Alt+Q" { quit; }\n}\n' >"$OUT/import.kdl"
rm -f "$OUT/state.kdl" "$OUT/import.kdl.before-import"
IMPORT=$("$BIN" import-wmaker --config "$OUT/import.kdl" "$GS" 2>&1)
check "import-wmaker: succeeded" 0 $?
check "… configuration valid" ok "$("$BIN" --config "$OUT/import.kdl" --check-config >/dev/null 2>&1 && echo ok)"
check "… backup of the old one" 1 "$(ls "$OUT/import.kdl.before-import" 2>/dev/null | wc -l)"
check "… comments and shortcuts kept" 2 "$(grep -c '// keep me\|Ctrl+Alt+Q' "$OUT/import.kdl")"
check "… shortcuts imported" 2 "$(grep -c 'Alt+Ctrl+Right\|Alt+2' "$OUT/import.kdl")"
check "… placement, workspaces, menu" 3 "$(grep -c '^placement center\|^workspaces Work Web\|^menu "\?Imported' "$OUT/import.kdl")"
check "… dock in state.kdl, in order" "waystep-testclient foot" "$(STATE="$OUT/state.kdl"; grep '^ *launcher ' "$STATE" | awk '{print $2}' | tr -d '"' | tr '\n' ' ' | sed 's/ $//')"
check "… what is missing is reported" 1 "$(echo "$IMPORT" | grep -c 'RootMenuKey')"
# Real session with the result: two launchers in the dock (foot and the
# test client; the logo is not a launcher) and the imported root menu.
KEEP_STATE=1 start "$OUT/import.kdl" -c true
shot 130-import
expect_fg "session with the import: two launchers in the dock" 130-import 1248 224
expect_bg "… no third one" 130-import 1248 288
xdotool mousemove 600 400 click 3; sleep 1
shot 131-import-menu
# The imported menu has three entries (Terminal X, Workspaces, Session)
# under its title, the default one five: the 3rd row is filled, the 4th
# is the background.
expect_fg "… root menu imported (3rd entry)" 131-import-menu 620 460
expect_bg "… with its own entries only (no 4th entry)" 131-import-menu 620 480
xdotool key Escape; sleep 0.5
stop

# --- Isolated applications (wp-security-context-v1) --------------------------
# The test client lists the visible Wayland globals, once connected
# normally (`globals`), once through a security context (`sandbox`, like
# Flatpak). The 8 sensitive protocols must be visible to the first and
# hidden from the second, which keeps the ordinary protocols
# (xdg_wm_base).
echo "== Sandboxed applications (wp-security-context-v1)"
start "$OUT/dock.kdl" -c true
NORMAL=$(WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" globals)
SANDBOXED=$(WAYLAND_DISPLAY=$(socket) "$TESTCLIENT" sandbox)
SENSITIVE='ext_session_lock_manager_v1|zwlr_screencopy_manager_v1|zwlr_output_manager_v1|zwlr_layer_shell_v1|zwlr_foreign_toplevel_manager_v1|ext_foreign_toplevel_list_v1|waystep_dockapp_manager_v1|wp_security_context_manager_v1'
check "ordinary client: sensitive protocols visible" 8 "$(echo "$NORMAL" | grep -cE "global ($SENSITIVE)$")"
check "sandboxed client: connected through the sandbox" ok "$(echo "$SANDBOXED" | grep -q 'global xdg_wm_base' && echo ok || echo "$SANDBOXED" | head -3)"
check "… no sensitive protocol visible" 0 "$(echo "$SANDBOXED" | grep -cE "global ($SENSITIVE)$")"
stop

# --- Lock keys: event stream, toggle-lock, cnslock ---------------------------
# The compositor publishes Num/Caps/Scroll Lock on its event stream
# (`event locks …`, sent at subscription then at each change) and
# switches a lock on `waystep msg toggle-lock`, which the cnslock
# dock-app uses for its clicks.
echo "== Lock keys (event locks, toggle-lock)"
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
check "toggle-lock: unknown lock refused" 1 "$(WAYLAND_DISPLAY=$(socket) "$BIN" msg toggle-lock shift >/dev/null 2>&1; echo $?)"
wait $SUB
check "subscription: lock state sent at once" "event locks num=0 caps=0 scroll=0" "$(sed -n 2p "$OUT/locks.log")"
check "toggle-lock caps: Caps Lock on then off" "caps=1 caps=0" "$(grep -o 'caps=[01]' "$OUT/locks.log" | sed -n '2,3p' | tr '\n' ' ' | sed 's/ $//')"
stop

# --- Resizing from the sides, and with Alt + right drag -----------------------
# Window Maker only resizes through the bottom bar; Waystep adds invisible
# strips along the left and right edges (`side-resize`, on by default) and
# Alt + right drag from the nearest corner. The test window: content at
# (0,22), 300 × 200, so its right edge is at x 300.
echo "== Side strips and Alt + right drag"
start "$OUT/layout.kdl" -c true
client sr window --color 3a7d44
expect_line "test window configured" sr "^configure "
sleep 1
shot 230-side-before
check "before: free space right of the window" "$BG" "$(pixel 230-side-before 360 120)"
drag 302 120 402 120
sleep 1
shot 231-side-after
check "right side strip: the window is wider" "$GREEN" "$(pixel 231-side-after 360 120)"
check "… and keeps its height" "$BG" "$(pixel 231-side-after 100 300)"
xdotool mousemove 200 200 keydown alt mousedown 3; sleep 0.2
xdotool mousemove 200 260; sleep 0.2; xdotool mousemove 200 300; sleep 0.2
xdotool mouseup 3 keyup alt; sleep 1
shot 232-alt-resize
check "Alt + right drag: taller from the bottom corner" "$GREEN" "$(pixel 232-alt-resize 100 280)"
stop

# --- Wallpapers per workspace (wmsetbg) ---------------------------------------
# `backdrop "image"` covers every workspace, `backdrop N "image"` only
# workspace N (written from 1). The image is scaled to cover the output:
# a 64 x 64 solid rectangle fills the whole 1280 x 800 host window.
# Note: the general background srgb(84,89,110) stays valid for a workspace
# without any entry (nothing changes for it).
echo "== Wallpaper per workspace (wmsetbg)"
convert -size 64x64 xc:red "$OUT/wall-red.png"
convert -size 64x64 xc:'rgb(58,125,68)' "$OUT/wall-green.png"
convert -size 64x64 xc:blue "$OUT/wall-blue.png"
cat >"$OUT/backdrop.kdl" <<KDL
terminal "foot"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+1" { workspace 1; }
    "Ctrl+Alt+2" { workspace 2; }
}
backdrop "$OUT/wall-red.png"
backdrop 2 "$OUT/wall-green.png"
KDL
start "$OUT/backdrop.kdl" -c true
shot 190-backdrop
check "global backdrop: workspace 1 is red" "srgb(255,0,0)" "$(pixel 190-backdrop 640 200)"
# Workspace 2 has its own entry, which wins over the global one.
xdotool key Ctrl+Alt+2; sleep 1
shot 191-backdrop-ws2
check "workspace 2 backdrop: green" "srgb(58,125,68)" "$(pixel 191-backdrop-ws2 640 200)"
# Ctrl+Alt+1: back on workspace 1, the global red shows again.
xdotool key Ctrl+Alt+1; sleep 1
shot 192-backdrop-ws1
check "back to workspace 1: red" "srgb(255,0,0)" "$(pixel 192-backdrop-ws1 640 200)"
# IPC `set-backdrop N path`, on workspace 2 itself: applied right away,
# kept in the file.
xdotool key Ctrl+Alt+2; sleep 1
WAYLAND_DISPLAY=$(socket) "$BIN" msg set-backdrop 2 "$OUT/wall-blue.png" >/dev/null
sleep 1
shot 193-backdrop-ipc
check "set-backdrop: applied right away" "srgb(0,0,255)" "$(pixel 193-backdrop-ipc 640 200)"
check "set-backdrop: kept in the file" 1 "$(grep -c "backdrop 2 \"$OUT/wall-blue.png\"" "$OUT/backdrop.kdl")"
# `set-backdrop N off` withdraws the entry; the global image shows again.
WAYLAND_DISPLAY=$(socket) "$BIN" msg set-backdrop 2 off >/dev/null
sleep 1
shot 194-backdrop-off
check "set-backdrop off: workspace 2 falls back to the global image" "srgb(255,0,0)" "$(pixel 194-backdrop-off 640 200)"
check "set-backdrop off: the entry is gone from the file" 0 "$(grep -c "backdrop 2 " "$OUT/backdrop.kdl")"
stop

# --- Double-click delay, workspace slide, gradient title bars ----------------
# `double-click-delay 150`: two clicks 300 ms apart on the title are two
# single clicks, 60 ms apart a double click (the window shades).
# `workspace-animation "slide"`: right after switching back to workspace 1,
# its window is still on its way in from the left (its right edge, x 295,
# not reached yet); a second later it is in place. Window Maker theme with
# horizontal gradient title bars: red on the left, blue on the right.
echo "== Double-click delay, workspace slide, gradient title bars"
mkdir -p "$OUT/grad.themed"
echo '{ FTitleBack = (hgradient, red, blue); UTitleBack = (hgradient, red, blue); }' >"$OUT/grad.themed/style"
cat >"$OUT/finesse.kdl" <<KDL
terminal "foot"
balloons #false
double-click-delay 150
workspace-animation "slide"
wm-theme "$OUT/grad.themed"
workspaces "One" "Two"
binds {
    "Ctrl+Alt+Q" { quit; }
    "Ctrl+Alt+1" { workspace 1; }
    "Ctrl+Alt+2" { workspace 2; }
}
KDL
start "$OUT/finesse.kdl" -c true
client fin window --color 3a7d44
wait_line fin "^configure" 5 >/dev/null; sleep 1
shot 210-gradient
# Red or blue dominant in a pixel.
hue() { pixel "$1" "$2" "$3" | tr -d 'srgb()' | awk -F, '{ print ($1 > $3) ? "red" : "blue" }'; }
check "gradient title bar: red on the left" red "$(hue 210-gradient 40 5)"
check "… blue on the right" blue "$(hue 210-gradient 260 5)"
xdotool mousemove 150 11 click --repeat 2 --delay 300 1; sleep 1
shot 211-slow-clicks
check "double-click-delay 150: two clicks 300 ms apart do not shade" "$GREEN" "$(pixel 211-slow-clicks 100 100)"
xdotool mousemove 150 11 click --repeat 2 --delay 60 1; sleep 1
shot 212-fast-clicks
check "… two clicks 60 ms apart do" "$BG" "$(pixel 212-fast-clicks 100 100)"
xdotool mousemove 150 11 click --repeat 2 --delay 60 1; sleep 1
xdotool key --clearmodifiers ctrl+alt+2; sleep 1
xdotool key --clearmodifiers ctrl+alt+1; shot 213-sliding
check "workspace slide: the window is still coming in" "$BG" "$(pixel 213-sliding 295 100)"
sleep 1
shot 214-slid
check "… and reaches its place" "$GREEN" "$(pixel 214-slid 295 100)"
stop

# --- Window Maker theme: pixmap title bars, fonts, WorkspaceBack (G3) -------
# A theme pack whose title bars tile a 2×1 image (a red column, a blue
# column), with a 20-pixel title font (title bar 20 × 1.3 + 4 = 30
# points tall instead of 22) and a flat desktop color. Checked at 1×,
# then at 2×, where each image pixel covers 2×2 screen pixels.
echo "== Window Maker theme: pixmap title bars, fonts, desktop"
mkdir -p "$OUT/pix.themed"
cat >"$OUT/pix.themed/stripes.xpm" <<'XPM'
/* XPM */
static char * stripes_xpm[] = {
"2 1 2 1",
"r c #ff0000",
"b c #0000ff",
"rb"};
XPM
cat >"$OUT/pix.themed/style" <<'STYLE'
{
    FTitleBack = (tpixmap, "stripes.xpm", black);
    UTitleBack = (tpixmap, "stripes.xpm", black);
    TitlebarFont = "Sans:bold:pixelsize=20";
    WorkspaceBack = (solid, "#203040");
}
STYLE
DESK="srgb(32,48,64)"
for scale in 1 2; do
    cat >"$OUT/pixtheme.kdl" <<KDL
terminal "foot"
balloons #false
background "gradient"
wm-theme "$OUT/pix.themed"
output "winit" { scale $scale; }
binds {
    "Ctrl+Alt+Q" { quit; }
}
KDL
    start "$OUT/pixtheme.kdl" -c true
    # A one-character title: no text over the sampled points.
    client px$scale window --title . --color 3a7d44
    wait_line px$scale "^configure" 5 >/dev/null; sleep 1
    shot 215-pixmap-$scale
    # Red or blue dominant in a pixel.
    rb() { pixel "$1" "$2" "$3" | tr -d 'srgb()' | awk -F, '{ print ($1 > $3) ? "red" : "blue" }'; }
    # The window's frame is at the top-left corner; the tiles start at its
    # left edge. Logical x 40 (past the 30-point miniaturize button) is
    # the start of a red column, screen x 40 × scale.
    x=$((40 * scale))
    check "${scale}×: tiled pixmap title bar, red column" red "$(rb 215-pixmap-$scale $x $((10 * scale)))"
    check "${scale}×: … then blue, one image pixel = $scale screen pixel(s)" blue "$(rb 215-pixmap-$scale $((x + scale)) $((10 * scale)))"
    check "${scale}×: … repeated" red "$(rb 215-pixmap-$scale $((x + 2 * scale)) $((10 * scale)))"
    check "${scale}×: theme font: the title bar is 30 points tall" other "$( [ "$(pixel 215-pixmap-$scale 100 $((26 * scale)))" = "$GREEN" ] && echo window || echo other)"
    check "${scale}×: … and the window starts below it" "$GREEN" "$(pixel 215-pixmap-$scale 100 $((34 * scale)))"
    check "${scale}×: WorkspaceBack: the theme's desktop color" "$DESK" "$(pixel 215-pixmap-$scale 900 600)"
    stop
done

# --- Pipe menus (OPEN_PLMENU) ------------------------------------------------
# A `pipe` item runs its program when the root menu opens; the submenu
# shows "Loading…" until the output arrives, then is rebuilt in place with
# the generated entries (three here). The root menu opens at (600,400):
# its only entry, "Generated", at y 421; the submenu opens to its right,
# entries 20 high from y 421, checked near their right edge (x 770), clear
# of the text. The first generated entry writes a file.
echo "== Pipe menus"
cat >"$OUT/pipe.sh" <<SH
sleep 0.3
printf 'item "One" { spawn "touch" "$OUT/pipe-one"; }\n'
printf 'item "Two" { spawn "true"; }\n'
printf 'item "Three" { spawn "true"; }\n'
SH
cat >"$OUT/pipe.kdl" <<KDL
terminal "foot"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
}
menu "Pipes" {
    pipe "Generated" "sh" "$OUT/pipe.sh" format="kdl"
}
KDL
rm -f "$OUT/pipe-one"
start "$OUT/pipe.kdl" -c true
MENU_GRAY="srgb(174,170,174)"
xdotool mousemove 600 400 click 3; sleep 0.2
xdotool mousemove 630 421; sleep 1.5
shot 220-pipe
check "pipe menu: generated entries (3rd one)" "$MENU_GRAY" "$(pixel 220-pipe 770 461)"
check "… and no more" "$BG" "$(pixel 220-pipe 770 481)"
click 700 421
sleep 1
check "… a generated entry runs its action" 1 "$(ls "$OUT/pipe-one" 2>/dev/null | wc -l)"
stop

# --- Desktop gradient and installed wallpapers --------------------------------
# Without an image, `background "gradient"` (the default) draws a diagonal
# gradient in the colors of the distribution: with the Debian theme, Debian
# red in the top-left corner, a dark shade in the bottom-right one.
# `waystep-prefs set background plain` brings back the plain color at once.
# `waystep-prefs list wallpapers` finds the images of the data directories
# (here a fake one through XDG_DATA_DIRS): loose under backgrounds/, a KDE
# package (largest size), a name from a GNOME list.
echo "== Desktop gradient and installed wallpapers"
cat >"$OUT/gradient.kdl" <<'KDL'
terminal "foot"
theme "debian"
background "gradient"
binds {
    "Ctrl+Alt+Q" { quit; }
}
KDL
start "$OUT/gradient.kdl" -c true
shot 230-gradient
rgb() { pixel "$1" "$2" "$3" | tr -dc '0-9,'; }
TL=$(rgb 230-gradient 20 20)
BR=$(rgb 230-gradient 1270 795)
if awk -F, '{ exit !($1 > 180 && $2 < 40 && $3 > 60) }' <<<"$TL"; then ok "gradient: Debian red top left"; else ko "gradient: Debian red top left ($TL)"; fi
if awk -F, '{ exit !($1 < 80 && $2 < 20 && $3 < 40) }' <<<"$BR"; then ok "gradient: dark bottom right"; else ko "gradient: dark bottom right ($BR)"; fi
PREFS="$(dirname "$BIN")/waystep-prefs"
WAYLAND_DISPLAY=$(socket) "$PREFS" set background plain >/dev/null
sleep 1.5
shot 231-plain
check "set background plain: plain color at once" "$BG" "$(pixel 231-plain 20 20)"
check "… kept in the file" 1 "$(grep -cE '^background "?plain' "$OUT/gradient.kdl")"
stop
WP="$OUT/wp-share"
rm -rf "$WP"
mkdir -p "$WP/backgrounds/archlinux" "$WP/wallpapers/Next/contents/images" "$WP/gnome-background-properties"
convert -size 8x8 xc:red "$WP/backgrounds/archlinux/archwave.png"
convert -size 8x8 xc:red "$WP/backgrounds/blob.png"
: >"$WP/backgrounds/adwaita-l.jxl"
convert -size 8x8 xc:red "$WP/wallpapers/Next/contents/images/1280x800.png"
convert -size 8x8 xc:red "$WP/wallpapers/Next/contents/images/3840x2160.png"
echo '{ "KPlugin": { "Name": "Next" } }' >"$WP/wallpapers/Next/metadata.json"
cat >"$WP/gnome-background-properties/blob.xml" <<XML
<?xml version="1.0"?>
<wallpapers><wallpaper deleted="false"><name>Blobs</name><filename>$WP/backgrounds/blob.png</filename></wallpaper></wallpapers>
XML
LIST=$(XDG_DATA_HOME="$WP" XDG_DATA_DIRS=/nonexistent "$PREFS" list wallpapers)
check "list wallpapers: names, sorted" "archwave Blobs Next" "$(cut -f1 <<<"$LIST" | tr '\n' ' ' | sed 's/ $//')"
check "list wallpapers: KDE package at its largest size" "$WP/wallpapers/Next/contents/images/3840x2160.png" "$(grep '^Next' <<<"$LIST" | cut -f2)"

# --- Session environment, fonts, dock-app exit --------------------------------
# Programs started by Waystep find the tools of the same build: the folder
# of the waystep executable comes first in their PATH (it is not in the
# test PATH). Fonts: only fontconfig's choice is loaded (default sans,
# bold, fallbacks, emoji), fewer faces than installed. A dock-app whose
# compositor stops exits quietly (no "event loop: Broken pipe"). The
# terminal is `true` rather than `-c true`, which would also skip the
# autostart programs and the dock-apps.
echo "== Session environment, fonts, dock-app exit"
rm -f "$OUT/env-path"
cat >"$OUT/session-env.kdl" <<KDL
terminal "true"
autostart "sh" "-c" "echo \$PATH > $OUT/env-path"
dock {
    dockapp "waystep-clock"
}
binds {
    "Ctrl+Alt+Q" { quit; }
}
KDL
start "$OUT/session-env.kdl"
check "executable folder first in the PATH of launched programs" "$(cd "$(dirname "$BIN")" && pwd -P)" "$(cut -d: -f1 "$OUT/env-path" 2>/dev/null)"
FACES=$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-session-env.log" | grep -o 'fonts loaded.*' | grep -o 'faces=[0-9]*' | head -1 | cut -d= -f2)
TOTAL=$(fc-list | wc -l)
if [ -n "$FACES" ] && [ "$FACES" -gt 0 ] && [ "$FACES" -lt "$TOTAL" ]; then ok "fonts: $FACES faces loaded out of $TOTAL installed"; else ko "fonts: faces loaded ($FACES) out of $TOTAL"; fi
check "dock-app running" 1 "$(pgrep -fc 'waystep-clock$' || true)"
stop
sleep 1
check "dock-app gone with the compositor" 0 "$(pgrep -fc 'waystep-clock$' || true)"
check "dock-app exits quietly" 0 "$(grep -c 'waystep-clock:' "$OUT/waystep-session-env.log")"
check "session script: valid shell" 0 "$(sh -n dist/waystep-session 2>&1 | wc -l)"
if command -v desktop-file-validate >/dev/null; then
    check "session entry: valid desktop file" "" "$(desktop-file-validate dist/waystep.desktop 2>&1)"
else
    echo "skip desktop-file-validate not installed"
fi

# --- Dock-apps submenu, dock-apps added and removed at once -------------------
# The `dockapps` menu item lists the installed dock-apps (the first one,
# alphabetically, is waystep-battery); choosing one adds it to the dock and
# starts it, choosing it again removes and stops it; both are saved in
# state.kdl. A dock edited in state.kdl (as waystep-prefs does) applies on
# `waystep msg reload`, without restarting the session.
echo "== Dock-apps submenu, dock-apps added and removed at once"
cat >"$OUT/dockmenu.kdl" <<'KDL'
terminal "true"
balloons #false
binds {
    "Ctrl+Alt+Q" { quit; }
}
menu "Waystep" {
    dockapps
}
KDL
start "$OUT/dockmenu.kdl"
# Root menu at (600,400), its only entry "Dock-apps", then the first
# dock-app of the submenu.
toggle_first_dockapp() {
    xdotool mousemove 600 400 click 3; sleep 0.8
    xdotool key Down Right; sleep 0.5
    shot "$1"
    xdotool key Return; sleep 2
}
toggle_first_dockapp 240-dockapps-menu
check "menu: dock-app started" 1 "$(pgrep -fc 'waystep-battery$' || true)"
check "… saved in state.kdl" 1 "$(grep -cE 'dockapp "?waystep-battery' "$OUT/state.kdl")"
toggle_first_dockapp 241-dockapps-menu-checked
check "menu again: dock-app stopped" 0 "$(pgrep -fc 'waystep-battery$' || true)"
check "… removed from state.kdl" 0 "$(grep -cE 'dockapp "?waystep-battery' "$OUT/state.kdl")"
printf 'dock {\n    dockapp "waystep-mem"\n}\n' >"$OUT/state.kdl"
WAYLAND_DISPLAY=$(socket) "$BIN" msg reload >/dev/null; sleep 2
check "reload: dock-app added to state.kdl starts" 1 "$(pgrep -fc 'waystep-mem$' || true)"
printf 'dock {\n}\n' >"$OUT/state.kdl"
WAYLAND_DISPLAY=$(socket) "$BIN" msg reload >/dev/null; sleep 2
check "reload: dock-app removed from state.kdl stops" 0 "$(pgrep -fc 'waystep-mem$' || true)"
stop

# --- Menu icons and the Power menu --------------------------------------------
# An application icon in front of a launch entry (`menu-icons`, on by
# default), none in front of an entry that launches nothing, none at all
# with `menu-icons #false`. The icon is a plain blue PNG named by the
# `.desktop` file of the launched program, so it is found whatever the
# icon theme. The Power submenu is walked with the keyboard and never
# activated: its entries would suspend or stop the machine.
echo "== Menu icons and Power menu"
ICONS="$OUT/menu-icons"
mkdir -p "$ICONS/applications"
convert -size 48x48 xc:'#3060c8' "$ICONS/blue.png"
cat > "$ICONS/applications/waystep-bluetest.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Blue test
Exec=waystep-bluetest
Icon=$ICONS/blue.png
DESKTOP
menu_icons_kdl() { # menu-icons value
    cat > "$OUT/menuicons.kdl" <<KDL
terminal "foot"
menu-icons $1
binds {
    "Ctrl+Alt+Q" { quit; }
}
menu "Waystep" {
    item "Blue test" { spawn "waystep-bluetest"; }
    item "Plain" { close; }
    power
}
KDL
}
# Blue pixels in the left part of a root menu row (menu opened at
# (600,400): title y 389–411, entries 20 high from y 411).
blue_in_row() { # shot, row
    convert "$OUT/$1.png" -crop 220x16+380+$((413 + 20 * $2)) +repage \
        -fill white -opaque '#3060c8' -fill black +opaque white \
        -format '%[fx:round(mean*w*h)]' info:
}
menu_icons_kdl '#true'
XDG_DATA_HOME="$ICONS" XDG_DATA_DIRS="$ICONS" start "$OUT/menuicons.kdl" -c true
xdotool mousemove 600 400 click 3; sleep 1
shot 250-menu-icons
n=$(blue_in_row 250-menu-icons 0)
if [ "$n" -ge 100 ]; then ok "launch entry: its application's icon ($n px)"; else ko "launch entry: no icon ($n blue px)"; fi
check "entry launching nothing: no icon" 0 "$(blue_in_row 250-menu-icons 1)"
# Power submenu, then the confirmation of Shut Down, by keyboard; Escape
# closes everything without running anything. A submenu opened by
# keyboard starts on its first entry: Up wraps to the last one, Shut
# Down, whether Hibernate is offered or not.
xdotool key Down Down Down Right; sleep 0.8
xdotool key Up Right; sleep 0.8
shot 251-power
xdotool key Escape; sleep 0.5
PLOG=$(sed 's/\x1b\[[0-9;]*m//g' "$OUT/waystep-menuicons.log")
check "Power submenu opens" 1 "$(grep -c 'submenu open title=Power' <<<"$PLOG")"
check "… Shut Down asks for confirmation" 1 "$(grep -c 'submenu open title=Shut down the computer?' <<<"$PLOG")"
check "… nothing was run" 0 "$(grep -c 'power verb' <<<"$PLOG")"
stop
menu_icons_kdl '#false'
XDG_DATA_HOME="$ICONS" XDG_DATA_DIRS="$ICONS" start "$OUT/menuicons.kdl" -c true
xdotool mousemove 600 400 click 3; sleep 1
shot 252-menu-text-only
check "menu-icons #false: text only" 0 "$(blue_in_row 252-menu-text-only 0)"
xdotool key Escape; sleep 0.5
stop

exit $fail
