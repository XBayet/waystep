# Roadmap

Where Waystep stands against the milestones of its specification (v0.1,
5 November 2026). Each milestone closes with a **gate**: a check done on
the target machine, not in the test suite.

*State on 1 December 2026: `main`, with every pull request up to #27 merged.*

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
  `waystep-session` on the Arch machine, then from the display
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
| Display-manager session entry | ✅ `dist/waystep-session`, `dist/waystep.desktop` |
| AUR package (PKGBUILD) | ❌ |

## Delivered beyond the specification

Pipe menus (`OPEN_PLMENU`), session save and restore, per-application
attributes, wallpapers and the desktop gradient, event sounds
(`WMSound`), edge snapping, persistent desktop icons, sandboxed
applications filtered (`wp-security-context-v1`), interface in six
languages, dock-app launcher (root menu and preferences).

## Missing Window Maker features

Not planned in any pull request yet. Items 1 to 3 are needed for gate G3.

1. **Theme pixmap textures** (`tpixmap`, `spixmap`, `cpixmap`,
   `th*gradient`) — parsed, but drawn as their average color.
2. **Theme fonts** (`TitlebarFont`, `MenuTextFont`…) — ignored; Waystep
   uses fontconfig's default sans-serif.
3. **`WorkspaceBack`** — the per-workspace background of the Window Maker
   preferences is not imported (only `wmsetbg`'s `Backdrops` domain is).
4. **Tear-off menus** — listed in the specification (M2), absent.
5. **Legacy `OPEN_MENU`** — pipes in the cpp format (`OPEN_MENU "| cmd"`)
   and directory listings (folder → submenu of its files) are not
   imported; only `OPEN_PLMENU` is (PR #22).
6. **Interactive menu entries** (`%a` question, `%s` input) — skipped on
   import.
7. **cpp preprocessor of legacy menus** (`#include`, directives) — not
   supported.
8. **Window Maker hot-corner commands** — not imported (Waystep's own hot
   corners have no import path).
9. **Iconification animations** (zoom, twist, flip, random in WPrefs) —
   absent; PR #21 only adds the workspace slide.
10. **Persistent appicon positions** — Window Maker remembers where each
    icon was dropped (`WMState`); Waystep lines appicons up in its row.
11. **Mouse button bindings** (`MouseButtons`, `MouseWheel`: which button
    opens the root menu, wheel on the desktop) — not configurable.
12. **Dock tile and menu item textures** — PR #21 draws title bars and
    menu titles. Dock tiles (`IconBack`) draw two-color gradients
    vertically; other gradients and pixmaps fall back to one color. Menu
    items (`MenuTextBack`) are always one color.
13. **Crash dialog** — Window Maker offers "Restart / Exit" when it
    crashes; Waystep does not (minor).

## Next steps, in order

1. **G1 on real hardware** — the TTY session has never been run on the
   Arch machine: start it with `waystep-session` from a text console (log
   in `~/.local/state/waystep/waystep.log`), then from GDM/LightDM; fix
   what comes up. Everything else waits on this.
2. **G2** — e2e check of `wmclock` at scale 2; SHAPE support for X11
   dock-apps.
3. **Multi-output** — two real screens with different scales.
4. **G3** — items 1 to 3 of the missing features (pixmap textures, theme
   fonts, `WorkspaceBack`).
5. **Packaging** — PKGBUILD for the AUR.
6. **Open items** — sharp X11 applications on HiDPI
   (`_XWAYLAND_GLOBAL_OUTPUT_SCALE`, still to evaluate), input settings
   (tap-to-click, natural scrolling, per-device acceleration), dock-app
   protocol v2 (scroll wheel, right click, theme colors, restart of a
   crashed dock-app), the `AppExit` sound and sounds for events Waystep
   does not emit, the Displays page of `waystep-prefs` without
   `gsettings-desktop-schemas` (content squeezed into a narrow column),
   then the other missing features above.

## Deliberate equivalents

Window Maker features replaced by a Wayland-era counterpart, or Waystep
additions; not gaps.

- **XSMP** (X session management) → `session.kdl`: applications are
  relaunched from their command line; none takes part in a
  protocol-level restore.
- **`WMScreenSaver`** (xlock) → `ext-session-lock` (swaylock).
- **`wmsetbg`** → `backdrop` in the configuration and the `set-backdrop`
  command (PR #20).
- **Clip as a separate tile in the top-left corner** → integrated into
  the dock, below its logo.
- **Tiling, persistent desktop icons, hot corners** → Waystep additions;
  Window Maker has none of them.

## Tests

322 unit tests, 45 smoke checks and 384 end-to-end checks
(`scripts/features.sh`) run under Xvfb in nested mode. The TTY backend has
no automated test.
