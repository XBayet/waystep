# Roadmap

Where Waystep stands against the milestones of its specification (v0.1,
5 November 2026). Each milestone closes with a **gate**: a check done on
the target machine, not in the test suite.

*State on 27 November 2026: `main` plus the open pull requests #17–#26.*

## Summary

| Milestone | Scope | Features | Gate |
| --- | --- | --- | --- |
| **M0** Skeleton | Nested compositor, xdg-shell, move/resize, KDL, CI | ✅ Done | ✅ G0 passed |
| **M1** MVP | Window Maker decorations, dock, native clock, focus, shortcuts, integer and fractional scale, TTY backend | ✅ Done | ⏳ G1 open |
| **M2** X11 and menus | XWayland, appicons, root and window menus, workspaces, legacy dock-app bridge | ✅ Done | ⏳ G2 not verified |
| **M3** Fidelity | Clip, Window Maker themes and plist import, mixed multi-output, native dock-apps | 🟡 Mostly done | ❌ G3 not passed |
| **M4** Daily use | Preferences, lock, idle, hot corners, screenshots, package | 🟡 Mostly done | — |

**In one sentence:** the features of all five milestones are largely
there, but only the first gate has been passed. Everything has been tested
in nested mode (inside another session); Waystep has **never run as a
session of its own on real hardware**, which is what gate G1 asks for and
what blocks the following ones.

## Milestones

### M0 · Skeleton — done

Nested compositor (winit) derived from Smithay's `smallvil`, `xdg-shell`,
popups, cascade placement, Alt+drag, KDL configuration with shortcuts,
smoke test under Xvfb, CI.

- **G0** — *a GTK and a Qt application show in nested Waystep*: passed
  (`waystep-prefs` in GTK 4 in the test suite; Konsole in Qt on the Arch
  machine).

### M1 · MVP — features done, gate open

| Item | State |
| --- | --- |
| Window Maker decorations (title bar, resize bar, double-click shades) | ✅ |
| Dock of 64 pt tiles, double-click launch, "running" mark | ✅ |
| Native clock over `waystep-dockapp-v1` | ✅ |
| Click and sloppy focus, configurable shortcuts, Alt+drag | ✅ |
| Integer and fractional scale per output | ✅ |
| TTY backend (DRM/KMS, libinput, libseat) | 🟡 Written, never run on hardware |

- **G1** — *daily session possible in pure Wayland on the 4K screen*:
  **open.** Next step: start a session from a text console with
  `waystep-session` (PR #25) on the Arch machine, then from the display
  manager.

### M2 · X11 and menus — features done, gate not verified

| Item | State |
| --- | --- |
| XWayland and the X11 window manager (decorations, focus, stacking, EWMH) | ✅ |
| Appicons, miniaturization to the icon | ✅ |
| Root menu (XDG applications, submenus, keyboard), window list | ✅ |
| Workspaces (shortcuts, Clip, edges, names) | ✅ |
| Legacy dock-app bridge (`wmclock` in a tile) | ✅ Works at scale 1 |

- **G2** — *`wmclock` sharp at ×2 in a tile*: **not verified.** The bridge
  is tested at scale 1 only. Known gaps: X11 shapes (SHAPE) are not
  applied, and a dock-app whose icon window is a child of its main window
  shows the main window instead (wmgeneral-based dock-apps).
- Menus are not detachable ("tear-off"), which the specification listed.

### M3 · Fidelity — mostly done

| Item | State |
| --- | --- |
| Clip (per-workspace icons, attraction, collapse), drawers | ✅ Integrated into the dock rather than a separate tile |
| Window Maker settings import (`import-wmaker`) and export | ✅ |
| Window Maker theme packs (`.themed`, `.style`) | 🟡 Colors and gradients; pixmap textures reduced to their average color; theme fonts and root background ignored |
| Mixed multi-output (per-output scale, `wlr-output-management`) | 🟡 Implemented, never tested with two real screens |
| Native dock-apps (CPU, memory, network, battery…) | ✅ 40 dock-apps |

- **G3** — *an imported Window Maker theme renders correctly at 1× and
  2×*: **not passed** while pixmap textures, theme fonts and the
  workspace background (`WorkspaceBack`) are not drawn.

### M4 · Daily use — mostly done

| Item | State |
| --- | --- |
| Preferences (`waystep-prefs`, GTK 4 / libadwaita) | ✅ |
| Session lock (`ext-session-lock`), idle (`ext-idle-notify`), hot corners | ✅ |
| Screenshots (`wlr-screencopy`, grim) | ✅ Portal (xdg-desktop-portal-wlr) not tested |
| Display-manager session entry | 🟡 PR #25 |
| AUR package (PKGBUILD) | ❌ |

## Delivered beyond the specification

Pipe menus (`OPEN_PLMENU`), session save and restore, per-application
attributes, wallpapers and the desktop gradient, event sounds
(`WMSound`), edge snapping, persistent desktop icons, sandboxed
applications filtered (`wp-security-context-v1`), interface in six
languages, dock-app launcher (root menu and preferences).

## Next steps, in order

1. **G1 on real hardware** — TTY session on the Arch machine
   (`waystep-session`, log in `~/.local/state/waystep/waystep.log`), then
   from GDM/LightDM; fix what comes up. Everything else waits on this.
2. **G2** — e2e check of `wmclock` at scale 2; SHAPE support for X11
   dock-apps.
3. **Multi-output** — two real screens with different scales.
4. **G3** — pixmap textures (`tpixmap`, `spixmap`, `cpixmap`), theme
   fonts, `WorkspaceBack`.
5. **Packaging** — PKGBUILD for the AUR.
6. **Open items** — sharp X11 applications on HiDPI
   (`_XWAYLAND_GLOBAL_OUTPUT_SCALE`, still to evaluate), input settings
   (tap-to-click, natural scrolling, per-device acceleration), detachable
   menus, dock-app protocol v2 (scroll wheel, right click, theme colors,
   restart of a crashed dock-app).

## Tests

318 unit tests, about 45 smoke checks and 383 end-to-end checks
(`scripts/features.sh`) run under Xvfb in nested mode. The TTY backend has
no automated test.

## Not yet started

Missing Window Maker Features

### Actual, unplanned omissions

 1. **Theme pixmap textures** (tpixmap, spixmap, cpixmap, th*gradient) — these are parsed but rendered as an average color; G3 requires them, but no PR currently implements their rendering. 
 2. **Theme fonts** (TitlebarFont, MenuTextFont, etc.) — ignored; Waystep sets its own fonts (G3). 
 3. **WorkspaceBack — per-workspace backgrounds** defined in the WMaker preferences file are not imported (only the `Backdrops` domain from `wmsetbg` is); G3. 
 4. **Tear-off menus** — listed in the specification but currently absent (M2). 
 5. **Legacy `OPEN_MENU`** — pipes in `cpp` format (`OPEN_MENU "| cmd"`) and directory listing (directory → submenu of files) are not imported; PR #22 only covers `OPEN_PLMENU`. 
 6. **Interactive menu entries** (`%a` for "question," `%s` for "input") — ignored during import. 
 7. **Legacy menu** `cpp` preprocessor directives (e.g., `#include`) — **not supported**. 
 8. **WMaker "hot corner" commands** — not imported (Waystep has its own hot corners, but there is no import mechanism for these settings). 
 9. **Iconification animations** (zoom/twist/flip/random, as seen in WPrefs) — absent; PR #21 only adds workspace sliding animations. 
10. **Persistent appicon positioning** — WMaker remembers the specific location of each icon (via `WMState`); Waystep resets appicons to its own designated row. 
11. **Mouse button customization** (MouseButtons/MouseWheel settings—such as which button opens the root menu or how the mouse wheel behaves on the desktop) — not configurable. 
12. **Textures for dock tiles and menu items** — PR #21 covers titlebars and menu titles, but dock tiles and menu items remain rendered as a solid/average color. Crash dialog — WMaker displays a "Restart/Exit" prompt if it crashes; Waystep does not (minor issue).

### Gaps already identified in the roadmap (no need to address again)

 1. **G1 on actual hardware** — TTY session never launches on Arch (blocks everything else); 
 2. **G2 — `wmclock`** rendered at 2x scale; SHAPE support for X11 dockapps; 
 3. **Multi-monitor** setups with different scaling factors; 
 4. **X11 rendering in HiDPI** (`_XWAYLAND_GLOBAL_OUTPUT_SCALE` to be evaluated); 
 5. **Input settings** (tap-to-click, natural scrolling, per-device acceleration); 
 6. **Dockapp protocol v2** (mouse wheel support, right-click, theme colors, restarting crashed dockapps); 
 7. **PKGBUILD** for the AUR; 
 8. **AppExit sounds and event-triggered sounds** are not implemented (documented limitation).

### Intended functional equivalents (not gaps; to be documented)

 1. **XSMP** (X Session Management Protocol) → replaced by `session.kdl`: consistent for Wayland, though native applications do not participate in protocol-based session restoration (relaunching is handled solely via command line); 
 2. **WMScreenSaver** (`xlock`) → `ext-session-lock` (`swaylock`); 
 3. **`wmsetbg`** → `backdrop`/IPC `set-backdrop` (PR #20); 
 4. **"Clip" (workspace/app switcher)** as a separate tile in the top-left corner → integrated into the dock (known limitation, intentional design choice); 
 5. **Tiling**, persistent desktop icons, hot corners → Waystep extensions (not present in WMaker).
