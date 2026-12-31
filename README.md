# Waystep

A Wayland compositor written in Rust, in the spirit of Window Maker: a dock, appicons, NeXTSTEP title bars, crisp rendering from 1× to 3× (up to 4K), and native HiDPI dockapps.

**Status:** usable as a session of its own (TTY backend, started from a display manager or a text console) on real hardware, at scale 1; HiDPI is tested in nested mode only. Milestones, gates and next steps: [docs/ROADMAP.md](docs/ROADMAP.md).

## Features

| Area | Features |
| --- | --- |
| Windows | Window Maker title bars (minimize, title, close), resize handles (bottom bar like Window Maker, plus invisible strips along the left and right sides — `side-resize #false` turns them off — and Alt + right drag from the nearest corner; Alt + left drag moves), smart placement outside the dock (or cascading/centered), maximize within the usable area (also vertically or horizontally only, like Window Maker's "Other maximization"), keyboard move and resize (window menu or `move-resize`: arrows move, Ctrl+arrows resize, Return keeps, Escape cancels), edge tiling (half-screen at the left/right edge, quarter-screen in a corner, full-screen at the top), fullscreen above the dock, application menus, and focus on open. Edge resistance snaps moving windows to screen and window edges; pushing a window to an edge can switch workspaces. Window menus include always-on-top, always-on-bottom, show-on-all-workspaces, no-titlebar and skip-window-list options. **Per-application attributes** (`app` blocks, like Window Maker's Attributes inspector) apply these options, an initial workspace, starting maximized, miniaturized or hidden, no appicon or a chosen icon to every window of an application; the window menu can remember a window's options for its application. Window Maker's finer attributes are there too: remove the close or miniaturize button or both, remove the resize bar, keep a window out of the Alt-Tab cycle (`skip-focus`), maximize over the whole screen (`full-maximize`), or build the appicon from the application itself (`emulate-app-icon`, `_NET_WM_ICON` for X11). |
| Focus | Click-to-focus or sloppy focus (`focus-mode "sloppy"`) with delayed raise (`raise-delay`); Alt-Tab window switcher with icons and titles (Alt+Shift+Tab to go back, Esc to cancel); hot corners and tooltips for icons and truncated titles. Configurable double-click delay (`double-click-delay`, imported from Window Maker's `DoubleClickTime`) and an optional slide animation between workspaces (`workspace-animation "slide"`; Window Maker has none). |
| Menus | Right-click the desktop for a configurable root menu with submenus and installed applications grouped by category from `.desktop` files. Middle-click lists windows. Right-click a title bar for window actions. Menus support mouse and keyboard navigation and scroll when taller than the screen. **Pipe menus** (Window Maker's `OPEN_PLMENU`): `pipe "Label" "program" "args"…` runs a program each time the root menu opens and shows its output as a submenu — a Window Maker property-list menu (the default, so the existing plmenu scripts work as they are) or Waystep menu items (`format="kdl"`); the program runs in the background (5 s at most), the submenu showing the previous result meanwhile. A **Dock-apps** submenu (`dockapps` item, under Settings by default) lists the installed dockapps and adds or removes one with a click. |
| Workspaces | Named virtual workspaces; a Window Maker-style Clip below the dock logo with workspace navigation and per-workspace icons, whose menu adds a workspace, removes the last one (its windows move to the previous one) or renames the current one (name typed in place); shortcuts for switching and moving windows; a window list spanning all workspaces. |
| Dock | Right-edge columns, added when the screen fills; header tile, launchers, freedesktop theme icons and `.desktop` entries. Drag appicons onto the dock to pin apps; drag tiles to rearrange them. Context menus, launch-state indicators, and expandable drawers are supported. Each tile's **Settings…** panel (like Window Maker's) edits its command, icon (theme name or image file, with a preview and a file chooser), window identifier and launch at startup; for a drawer, its name and icon (`waystep-prefs --launcher N`, also reachable from the Dock page of the preferences). Dock state persists separately from the main configuration. |
| Window Maker | `waystep import-wmaker` imports `~/GNUstep/Defaults` settings, including placement, focus, edge resistance, linked workspaces, shortcuts, root menu, dock, Clip, workspace names, per-workspace wallpapers (the `Backdrops` domain of `wmsetbg`) and per-application attributes (`WMWindowAttributes`). Import is automatic on first launch if no configuration exists; the import itself never modifies the Window Maker files. `waystep export-wmaker` writes the settings back as `WMState` and `WMWindowAttributes` (round-trip compatibility), **merging** with the files already present so that what Waystep does not manage (per-application icons, dock and Clip settings) is kept, for a Window Maker session or for checking the conversion. The root menu carries the Window Maker commands (`Arrange Icons`, `Iconify All`, `Hide Others` under **Windows**; `Save Session`, `Clear Session`, `Restart` and `Exit` — with a save-session confirmation — under **Session**): the saved session (`session.kdl`, written next to the configuration) holds one entry per running application with its workspace, position, size and command line, and is restored at startup (the applications are re-launched and put back); `save-session-on-exit` saves it when leaving through a shortcut or `quit`. |
| Sounds | `waystep-wssound` ("Waystep sound", after Window Maker's `wmsound`): a daemon that plays a WAV for each session event, configured in Window Maker's own `~/GNUstep/Defaults/WMSound` file (keys `AppStart`, `Iconify`, `DeIconify`, `Maximize`, `WindowShade`, `WorkspaceChange`, `Shutdown`…, search path `SoundPath`). The compositor broadcasts its events on the command socket (a client that sends `events` receives `event <name>` lines); sounds are played by an external player (`paplay`, `pw-play` or `aplay`). |
| Security | `wp-security-context-v1`: sandboxed applications (Flatpak) cannot access session locking, screen capture or configuration, layer-shell, task bars, or dockapps. Non-sandboxed applications are trusted, like in niri. |
| Appicons | One appicon per running application without a dock tile. Double-click to raise; right-click for launch, hide/show, hide others, pin to dock, or close windows. Drag appicons to the dock, Clip, or a drawer. Minimized windows appear as appicons. An appicon dragged onto the desktop returns to its place in the appicon row (Window Maker would leave it where it was dropped); Window Maker has no persistent desktop launchers (launchers live only in the dock and the Clip). Persistent **desktop icons** are a Waystep extension: launchers pinned through the **Pin to desktop** menu entry of a dock tile or a Clip/drawer icon (or an `icons` block in `state.kdl`, per workspace), which survive the application and the session (removing a workspace moves its icons to the last remaining one); double-click relaunches, right-click offers Launch and Remove from desktop, and they can be dragged back onto the dock, the Clip or a drawer. |
| Layer shell | `wlr-layer-shell` supports panels (e.g. waybar) with exclusive zones, wallpapers (swaybg), notifications, and launchers (fuzzel, wofi) with exclusive keyboard input. Panels can also provide window menus. |
| Session | `ext-session-lock` (e.g. swaylock): nothing else is displayed or receives input while locked; shortcuts are disabled, and the screen stays hidden if the locker exits. Also supports `ext-idle-notify` (swayidle), idle inhibition, and `wlr-screencopy` (grim), including zones; capture is denied while locked. Foreign toplevel management lets panels activate, close, minimize, maximize, or fullscreen windows. Output management supports per-screen modes, rotation, scale, and position. A session entry for display managers (`dist/waystep.desktop`, `dist/waystep-session`) starts Waystep from GDM, LightDM or SDDM; in TTY mode Waystep sets `XDG_CURRENT_DESKTOP` and passes the display variables to D-Bus and systemd. |
| XWayland | X11 applications are managed like native windows, with decorations, placement, keyboard focus, maximize/fullscreen, workspaces, task bars, and X11 menus. The clipboard and the primary selection (select, then middle-click) are shared both ways between X11 and Wayland applications; an X11 application can only read what was copied in a Wayland one while an X11 window has the keyboard focus. Original Window Maker dockapps (e.g. wmclock) can run in the dock. |
| Preferences | `waystep-prefs`, equivalent to WPrefs.app, is available from the root menu. Configure displays, keyboard and XKB, Waystep/application languages, printers, placement, workspaces, wallpapers (with thumbnails of the installed ones), dock and installed dockapps (with their descriptions), terminal (automatic by default), icon and appearance themes, and XWayland. Changes are saved to `waystep.kdl` (comments preserved) and applied immediately; display changes are automatically reverted after 15 seconds unless confirmed. |
| Dockapps | `waystep-dockapp-v1` protocol, `waystep-dockapp` SDK, and 40 included dockapps (see below). |
| System tray | StatusNotifierItem (SNI) host over DBus: the three tray dockapps (`waystep-docker`, `waystep-wmsystemtray`, `waystep-wmsystray`) show icons published by applications (mail, chat, network…); "Passive" items are hidden, and if another SNI host already owns the watcher name the second dockapp falls back to read-only mode. X11 tray icons (XEmbed: Wine and Proton games…) show up too when KDE's `xembedsniproxy` (plasma-workspace) is installed: a tray dockapp starts it if it is not running yet |
| Themes | NeXT (default), Enlightenment DR16 brushed metal, and palettes inspired by Fedora, Debian, Ubuntu, Linux Mint, Manjaro, and Arch Linux. The header tile displays the installed distribution's logo when available. Behind a workspace without a wallpaper image, a diagonal gradient in the distribution's colors (`background "gradient"`, the default; with NeXT or brushed metal, the installed distribution's, read from `/etc/os-release`; `background "plain"` for the flat color). Waystep ships no wallpaper image: **waystep-prefs** shows the ones installed by the distribution and the desktops as thumbnails (`backgrounds/`, KDE packages in `wallpapers/`, names from `gnome-background-properties/`, under the XDG data directories; `waystep-prefs list wallpapers`). GNOME's JPEG XL images are not listed (not decoded). Choose in the root menu or `waystep-prefs`; changes apply immediately. **Window Maker themes**: `wm-theme "/path/Name.themed"` in the configuration loads a Window Maker theme pack (or a `.style` file) over the built-in theme — title bars, menus and dock tiles take the style's colors; the textures of the title bars (`FTitleBack`, `UTitleBack`) and menu titles (`MenuTitleBack`) are drawn as such — gradients (`hgradient`, `vgradient`, `dgradient`…), images (`tpixmap` tiled, `spixmap` scaled, `cpixmap` centered) and images over a gradient (`thgradient`, `tvgradient`, `tdgradient`), at 1× and on HiDPI screens; the other textures (menu entries, resize bars, dock tiles) are reduced to their representative color (average). The fonts `TitlebarFont`, `MenuTitleFont` and `MenuTextFont` are used (fontconfig names such as `DejaVu Sans:bold:pixelsize=12`, or X11 names; fontconfig picks the closest installed family), and `WorkspaceBack` becomes the desktop background in place of the distribution gradient (not with `background "plain"`; a `backdrop` image still wins). Images named without a path are also looked up in Window Maker's `Pixmaps` and `Backgrounds` directories. `~/` is expanded; the theme appears checked in the root menu's Themes submenu, and choosing it removes the layer. |
| Keyboard | Configurable XKB layout and repeat settings. |
| Languages | The interface (menus, preferences, dockapps) is written in English and translated into French, German, Italian, Spanish and Portuguese (`waystep-i18n`); the language follows `language` in the configuration, otherwise the locale. Preferences-window texts are translated into French so far; the other languages fall back to English there. |
| HiDPI | Per-output integer or fractional scale; automatic scale based on pixel density in TTY mode. |
| Backends | `winit` (nested, tested); `tty` (DRM/KMS + libinput + libseat, tested on an AMD GPU at 1920×1080). |

Applications that support `xdg-decoration` (foot, Qt, Firefox, etc.) receive Waystep decorations; others (GTK) keep their own.

## Build

Arch Linux:

```sh
sudo pacman -S --needed rust wayland libxkbcommon libinput mesa seatd systemd-libs gtk4 libadwaita
cargo build --release
```

Or as an Arch package, built from the latest commit of `main`, with the session entry and the dock-apps:

```sh
cd dist/aur/waystep-git && makepkg -si
```

Debian / Ubuntu dependencies: `libwayland-dev libxkbcommon-dev libudev-dev libinput-dev libgbm-dev libseat-dev libegl-dev libgles-dev libgtk-4-dev libadwaita-1-dev`.
Optional at runtime: `xwayland` (X11 applications), `cups` (printers), `fontconfig` (`fc-match`: only the fonts Waystep needs are loaded; without it every installed font is read at startup), `dbus` (`dbus-update-activation-environment`, for a TTY session).

The build produces `target/release/waystep` (compositor), `target/release/waystep-prefs` (preferences), and `target/release/waystep-*` (dockapps). When the folder of the `waystep` executable is not in `PATH` (running from `target/release`), Waystep puts it first in the `PATH` of the programs it starts, so the preferences and dockapps of the same build are found.

## Preferences

`waystep-prefs` opens the preferences window (also available from the root menu). Command-line examples:

```sh
waystep-prefs list outputs              # displays, modes, rotation
waystep-prefs set output.HDMI-A-1.transform 90
waystep-prefs set keyboard.layout fr,us
waystep-prefs set locale.lang fr_FR.UTF-8
waystep msg reload                      # reload waystep.kdl after manual edits
waystep msg toggle-lock caps            # switch Caps Lock (also num, scroll)
waystep msg dock-image /tmp/dock.png    # the dock tiles as a PNG file, one column (thumbnails of waystep-prefs)
```

## Run

**Nested**, inside an existing X11 or Wayland session (the safest way to try Waystep):

```sh
./target/release/waystep
```

**Fullscreen**, from a text console (Ctrl+Alt+F3, logged in):

```sh
./target/release/waystep --backend tty
```

Requires `XDG_RUNTIME_DIR` (logind session) and seat access (logind or `seatd`; with seatd, the user must be in the `seat` group). Ctrl+Alt+F1…F12 switches consoles; `Super+Shift+E` exits. Useful variables: `WAYSTEP_DRM_DEVICE` (GPU to use), `XCURSOR_THEME`, `XCURSOR_SIZE`, `RUST_LOG=waystep=debug`.

Other options: `--check-config`, `-c <program>`, `--config <file>`.

In this mode Waystep is the session: unless already set, it exports `XDG_CURRENT_DESKTOP=Waystep` and `XDG_SESSION_TYPE=wayland`, and passes `WAYLAND_DISPLAY` (then `DISPLAY` once XWayland is ready) to D-Bus and systemd (`dbus-update-activation-environment --systemd`), so that portals and D-Bus-activated services find the display.

### Starting a session from a display manager

GDM, LightDM and SDDM list the sessions of `/usr/share/wayland-sessions`. Install the programs, the session script and its entry:

```sh
sudo install -Dm755 -t /usr/local/bin $(find target/release -maxdepth 1 -type f -executable -name 'waystep*' ! -name waystep-testclient)
sudo install -Dm755 -t /usr/local/bin dist/waystep-session
sudo install -Dm644 -t /usr/share/wayland-sessions dist/waystep.desktop
```

`waystep-session` sets the session variables and writes the log to `~/.local/state/waystep/waystep.log` (the previous one is kept as `waystep.log.old`). Try it first from a text console (Ctrl+Alt+F3, log in, run `waystep-session`): if something goes wrong there, you are back at the prompt with the log at hand, where a display manager would only show its login screen again.

### Fonts

Waystep draws its text in fontconfig's default sans-serif font (`fc-match sans-serif`) and only loads that font, its bold face, the fallback fonts fontconfig lists for it (`fc-match -s sans-serif`: other scripts, symbols) and the emoji font, instead of every installed font: startup stays fast with thousands of fonts installed. Without `fc-match`, all system fonts are loaded.

## Configuration

Configuration file: `~/.config/waystep/waystep.kdl`. If it does not exist, [`default.kdl`](crates/waystep-config/src/default.kdl) is used.

```kdl
// Without `terminal`: $TERMINAL, or the first installed of foot, konsole,
// kitty, alacritty, gnome-terminal, xfce4-terminal, terminology, xterm.
terminal "foot"
// Opened at login when no saved session is restored; #false: empty desktop.
startup-terminal #false

keyboard {
    layout "fr"
    variant "oss"
    repeat-delay 600
    repeat-rate 25
}
icon-theme "Papirus"
theme "arch"                // next, brushed-metal, fedora, debian, ubuntu, mint, manjaro, arch
placement "smart"            // or "cascade", "center"
workspaces "Main" "Web" "Code" // or a number: workspaces 4

binds {
    "Super+Return" { terminal; }
    "Super+Q" { close; }
    "Super+Shift+E" { quit; }
    "Super+Up" { maximize; }      // toggle
    "Super+Shift+Up" { maximize-vertical; }       // height only
    "Super+Shift+Right" { maximize-horizontal; }  // width only
    "Super+R" { move-resize; }    // arrows move, Ctrl+arrows resize, Return/Escape
    "Super+F" { fullscreen; }     // toggle
    "Super+M" { miniaturize; }
    "Super+2" { workspace 2; }
    "Super+Shift+2" { move-to-workspace 2; }
    "Super+Right" { workspace-next; }
    "Super+B" { spawn "firefox"; }
    "Alt+Tab" { focus-next; }          // switcher while Alt is held
    "Alt+Shift+Tab" { focus-previous; }
    "Super+T" { keep-on-top; }         // also keep-at-bottom, omnipresent
    "XF86Sleep" { suspend; }           // also hibernate, reboot, power-off (systemctl)
}

focus-mode "sloppy"        // "click" is the default
raise-delay 300             // ms; 0: hovering does not raise windows
edge-resistance 10          // points; 0: no snapping
edge-workspace-delay 300    // ms at left/right edges; 0 (default): disabled
double-click-delay 250      // ms between the two clicks (default 400; WM DoubleClickTime)
workspace-animation "slide" // windows of the new workspace slide in; "none" (default)
balloons #true
side-resize #true          // resize strips along the window sides (#false: bottom bar only, like Window Maker)
clip-attract #false
menu-icons #true            // application icons in the menus (#false: text only, like Window Maker)
hot-corners {
    delay 250
    top-left { focus-next; }
    bottom-right { spawn "swaylock"; }
}

// Per-application attributes (Window Maker's "Attributes" inspector):
// no-titlebar, keep-on-top, keep-at-bottom, omnipresent, workspace N,
// start-maximized, start-miniaturized, skip-window-list, no-appicon, icon,
// no-close-button, no-miniaturize-button, no-titlebar-buttons, no-resizebar,
// start-hidden, skip-focus, full-maximize, emulate-app-icon.
// Window menu → Options → "Remember for this application" writes one.
app "firefox" { workspace 2; }
app "foot" { no-titlebar; icon "utilities-terminal"; }

// Root menu: item, submenu, applications (.desktop files), windows;
// power: suspend, hibernate (when the swap allows it), reboot and shut
// down (the last two confirmed).
menu "Waystep" {
    item "Terminal" { terminal; }
    item "Browser" { spawn "firefox"; }
    applications
    windows
    workspaces
    submenu "Session" {
        item "Quit Waystep" { quit; }
    }
    power
}

dock {
    launcher "foot" icon="utilities-terminal"
    launcher "firefox"
    dockapp "waystep-clock"
    dockapp "waystep-cpu"
    dockapp "waystep-disk" "/" "/home"
}

// Wallpapers (the equivalent of `wmsetbg`): one image for all the
// workspaces, or per workspace (number written from 1). The image is
// scaled to cover the output, centered (PNG, JPEG, TIFF, XPM or SVG),
// decoded in the background; `~/` is the home directory. Also set from
// waystep-prefs (Windows & Workspaces page: the image for every
// workspace) or `waystep msg set-backdrop [N] path|off`.
backdrop "/usr/share/backgrounds/default.png"
backdrop 2 "/usr/share/backgrounds/web.png"
// Without an image: a gradient in the colors of the theme's distribution
// (with "next" or "brushed-metal", of the installed one); "plain" for the
// flat background color.
background "gradient"

// Per-output scale, resolution, rotation and position; "winit" is the
// nested host window. Here, a landscape and portrait display sit side by side.
output "DP-1" { mode "2560x1440@144"; scale 1.25; position x=0 y=0; }
output "HDMI-A-1" { mode "1920x1080"; transform "90"; position x=2048 y=0; }
```

The `dock` block in `waystep.kdl` is used only to populate the dock the first time. After that, `state.kdl` (beside `waystep.kdl`, written by Waystep and the Dock page in `waystep-prefs`) is authoritative, like Window Maker's `WMState`. A launcher can specify `app-id="…"` (Wayland app_id or X11 class) for its running indicator.

The persistent desktop icons are saved in the same file, in an `icons` block with one `workspace` sub-block per workspace:

```kdl
icons {
    workspace {
        icon "foot" "-e" "htop" icon="utilities-terminal" app-id="foot" x=120 y=560;
    }
}
```

The position (`x`, `y`) is the top left corner of the icon, in global coordinates; the block is only written when at least one icon exists.

```sh
waystep import-wmaker --dry-run   # show what would be written
waystep import-wmaker             # writes waystep.kdl (backs up the old file as .before-import) and state.kdl

waystep export-wmaker --dry-run   # show the WMState / WMWindowAttributes texts
waystep export-wmaker             # writes them into ~/GNUstep/Defaults (merges with existing files, keeps a .before-export backup; what Waystep does not manage — per-app icons, dock tiles — is preserved)
```

Without a `keyboard` block, the layout comes from `XKB_DEFAULT_LAYOUT` and `XKB_DEFAULT_VARIANT`, or defaults to `us`. In nested mode, the host session may intercept some `Super` shortcuts; use `Ctrl+Alt` combinations instead.

## Included dockapps

Original Rust rewrites with vector rendering, inspired by useful dockapps from [dockapps.net](https://www.dockapps.net/). Each occupies one tile, in the order of the `dockapp` entries in the configuration. Labels are localized in French, English, German, Italian, Spanish, or Portuguese.

The root menu's **Settings → Dock-apps** submenu (`dockapps` menu item) lists the installed dockapps — Waystep's, then the Window Maker X11 dockapps recognized by name (`wmclock`, `wmcpuload`…) — with the ones in the dock checked: choosing one adds it to the dock and starts it, choosing it again removes and stops it, without restarting the session. In **waystep-prefs** (Dock page, *Installed dock-apps*), the same list shows each dockapp's description with an *in the dock* switch. To reorder the dockapps, **Alt + drag** one in the dock (a plain click stays the dockapp's), or use the Dock page of waystep-prefs: arrows, dragged rows, or a tile dragged in its live preview of the dock. A dock edited in `state.kdl` applies on `waystep msg reload`.

| Dockapp | Display | Click | Inspired by |
| --- | --- | --- | --- |
| `waystep-clock [--analog]` | Time and date | Digital ↔ analog | wmclock, wmtime |
| `waystep-binclock [--horizontal]` | Binary clock | Digit columns ↔ pure binary rows | wmbinclock |
| `waystep-date [--month]` | Calendar | Day ↔ month grid | wmcalendar, hvclock |
| `waystep-cpu` | CPU usage and history | History ↔ one gauge per core | wmcpuload, wmcore |
| `waystep-mem` | Memory and swap | | wmmemload |
| `waystep-load` | 1, 5, and 15-minute load averages | | wmmon |
| `waystep-disk [mounts…]` | Disk usage and free space (every mounted partition by default) | Next mount point | wmfsm |
| `waystep-net [interface]` | Download and upload rates, in bits per second | Next interface | wmnet, wmnd |
| `waystep-battery` | Battery level and status | | wmbattery |
| `waystep-temp` | CPU temperature | | wmgtemp |
| `waystep-moon` | Moon phase (illumination, age) | Illumination ↔ lunar age | wmMoonClock |
| `waystep-sun [--lat D] [--lon D]` | Sunrise and sunset on a sky arc (local time zone's city by default) | | wmsun |
| `waystep-mixer` | Audio volume | Mute; +5% (right), −5% (middle) | wmix |
| `waystep-weather [--lat D] [--lon D] [--city N]` | Today's weather (open-meteo; local time zone's city by default) | Refresh | wmforecast |
| `waystep-sysmon` | Uptime, memory, swap, interrupts, load | | wmsysmon |
| `waystep-top` | Three most resource-intensive processes | Sort by CPU ↔ memory, at once | wmtop |
| `waystep-timer [--minutes N] [--seconds N]` | Stopwatch or countdown | Start/pause (left), reset (right) | wmtimer |
| `waystep-mail [--mbox F] [--maildir D]` | Unread messages (mbox or Maildir) | Check mailbox | wmbiff |
| `waystep-cpufreq` | CPU frequency (current, min, max) | | wmcpufreq |
| `waystep-tz [--zone "Name=Area/City"]… [--city ZONE]` | Up to four tzdata time zones, summer time included (UTC, New York, Tokyo and the local zone by default; `--city` replaces the fourth) | | wmtz |
| `waystep-puzzle` | Shuffled 4×4 sliding puzzle; move counter in the hole, green when solved | Slide clicked tile (left), new game (right) | wmpuzzle |
| `waystep-calc` | Four-function calculator | Keypad; display resets | wmcalc |
| `waystep-fire` | Animated fire | | wmfire |
| `waystep-fishtime` | Analog clock surrounded by fish | | wmfishtime |
| `waystep-fortune [--file F]` | Fortune from a traditional fortune file, in random order; long ones scroll | Next fortune | wmfortune |
| `waystep-bubble` | Memory and swap bottle, activity bubbles, duck on the surface | | bubblemon |
| `waystep-wave [interface]` | Wi-Fi signal quality (name, percentage, graph and gauge) | Next interface | wmWave |
| `waystep-life` | Animated Game of Life, new soup once it settles | Random soup (left), pause (right) | wmlife |
| `waystep-matrix` | Falling digital glyphs | Restart columns | wmMatrix |
| `waystep-gauge [--file F] [--label L] [--min N] [--max N]` | Needle gauge reading a value from a file, with its value and label | | wmGauge |
| `waystep-netmon [--host H:P]…` | Host availability: one row per host, its name beside a green/red light | Retry check | wmnetmon |
| `waystep-calclock` | Large bordered analog clock, date below | | wmCalClock |
| `waystep-smpmon` | Per-core gauges (all cores, grouped beyond 16), memory and swap | | wmSMPmon |
| `waystep-globe` | The Earth seen above the local time zone, day and night | | wmglobe |
| `waystep-mounts` | Mounted volumes and unmounted file systems, expandable list with pages | Expand/collapse and select (left), mount/unmount (right) | wmmount |
| `waystep-volumes [--volume name=path]…` | Volume manager with usage and custom network volumes (`--add`, `--remove`, `--list`), list with pages | Double-click to expand/collapse; right-click to mount/unmount | wmmount |
| `waystep-docker` | SNI system tray: application icons in a horizontal row, registration order | Activate the item (left) | docker |
| `waystep-wmsystemtray [--columns N]` | SNI system tray: icons in a vertical grid (two columns by default) | Activate the item (left) | wmsystemtray |
| `waystep-wmsystray` | Compact SNI system tray: icons shrink so they all fit | Activate the item (left) | wmsystray |
| `waystep-cnslock` | Keyboard lock LEDs (Num, Caps, Scroll), followed through the compositor's event stream (`event locks …`, no privilege needed) | Toggle the clicked lock (`waystep msg toggle-lock caps`) | cnslock |

The month grid in `waystep-date` is designed for HiDPI; at 1× it remains legible but is small. `waystep-battery` and `waystep-temp` have only been checked with test data (the development machine has no battery or sensor).

Preview all dockapps: `cargo run -p waystep-dockapps --example gallery -- .`

## Writing a dockapp

```rust
use std::time::Duration;
use waystep_dockapp::{tiny_skia::{Color, Pixmap}, DockApp};

struct Gray;
impl DockApp for Gray {
    fn app_id(&self) -> String { "gray".into() }
    fn draw(&mut self, canvas: &mut Pixmap, _scale: f64) {
        canvas.fill(Color::from_rgba8(90, 90, 90, 255));
    }
    fn interval(&self) -> Option<Duration> { Some(Duration::from_secs(5)) }
}
fn main() { waystep_dockapp::run(Gray).unwrap(); }
```

The pixmap is provided at physical resolution (128×128 at 2×): draw vectorially using `scale`; nothing is enlarged afterward. `waystep_dockapp::widgets` provides an LCD screen, text, gauges, and pixel-aligned point-history graphs. `tick()` is called at each interval to sample data and indicate whether a redraw is needed. The protocol is MIT-licensed ([`protocols/waystep-dockapp-v1.xml`](protocols/waystep-dockapp-v1.xml)).

## Tests

```sh
cargo test --workspace
scripts/smoke.sh    # 45 end-to-end checks under Xvfb, scale 1 and 2
scripts/features.sh # 384 checks: menus, placement, layer-shell, workspaces, session… (test client, swayidle, grim, wlrctl, wlr-randr)
```

Smoke-test dependencies: Xvfb, xdotool, foot, ImageMagick. `features.sh` additionally requires tesseract-ocr (to locate waystep-prefs labels) and gsettings-desktop-schemas (GTK's desktop defaults: without them the preferences window lays out differently). About 320 unit tests run with `cargo test`.

## Workspace crates

| Crate | Role | License |
| --- | --- | --- |
| `waystep` | Compositor | GPL-3.0-or-later |
| `waystep-config` | KDL configuration | GPL-3.0-or-later |
| `waystep-render` | Window frames, tiles, and icons (tiny-skia, cosmic-text, resvg) | GPL-3.0-or-later |
| `waystep-protocols` | Bindings for `waystep-dockapp-v1` | MIT |
| `waystep-dockapp` | Dockapp SDK and shared widgets | GPL-3.0-or-later |
| `waystep-dockapps` (`dockapps/`) | 40 included dockapps | GPL-3.0-or-later |
| `waystep-wssound` | Event sounds, `WMSound`-compatible | GPL-3.0-or-later |

## Contributing

See [`AGENTS.md`](AGENTS.md): everything (code, comments, documentation, commit messages, pull requests) is in English; interface texts go through `waystep_i18n::tr`.

## Known limitations

- The Clip is integrated into the dock below its logo rather than appearing as a separate tile in the top-left as in Window Maker. Its icons, like those in an open drawer (only one at a time), line up to the left of the dock.
- When edge snapping is active, dropping a window at the edge while changing workspaces also snaps it to that edge on the new workspace.
- Window Maker import does not import hot-corner commands, themes (`.themed`, styles), the legacy menu format (cpp preprocessor), or menu entries requiring input (`%a`, `%s`). The import report lists skipped items.
- Window Maker export (`export-wmaker`) writes the dock, dock-apps, workspaces, Clip icons and per-application attributes, but not drawers, custom dock icon names or themes (no equivalent in `WMState`); an `app-id` containing a dot is split by Window Maker's `instance.class` convention on re-import. The export report lists skipped items. The export **merges** with the `WMState` / `WMWindowAttributes` files already present: what Waystep does not manage (per-application icons, dock or Clip tiles and settings) is kept. The merge is additive: tiles and workspaces removed in Waystep are not removed from the Window Maker files.
- X11 applications render at scale 1 and are then enlarged on HiDPI displays (blurry).
- X11 dockapp shapes (SHAPE) are not applied, so the window background covers the tile. Under XWayland an icon window that is a child of the main window has no independent surface, so the main window is displayed instead (the same applies to wmgeneral dockapps).
- The `tty` backend has been run on one machine only (AMD GPU, one 1920×1080 screen): HiDPI and several screens are untested in a real session.
- Menus cannot be torn off, and a few other Window Maker features are missing: see [docs/ROADMAP.md](docs/ROADMAP.md#missing-window-maker-features).
- Without `gsettings-desktop-schemas` (present on any desktop), the Displays page of `waystep-prefs` squeezes its content into a narrow column.
- Sounds (`waystep-wssound`) need an external player (`paplay`, `pw-play` or `aplay`) and are limited to the events the compositor emits: applications started, workspace change, iconify/deiconify, maximize/unmaximize, shade/unshade and shutdown. There is no `AppExit` sound (tracking child exits would add bookkeeping for little gain), and no Waystep-native audio backend.

## License

GPL-3.0-or-later, except `waystep-protocols` (MIT). The compositor is derived from the `smallvil` example and the `udev` backend in anvil (Smithay, MIT); see [NOTICE](NOTICE).
