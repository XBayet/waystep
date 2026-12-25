# Roadmap

Where Waystep stands against the milestones of its specification (v0.1,
5 November 2026). Each milestone closes with a **gate**: a check done on
the target machine, not in the test suite.

*State on 24 December 2026: `main`, with every pull request up to #29 merged;
gates G1, G2 and G3 passed on real hardware.*

## Summary

| Milestone | Scope | Features | Gate |
| --- | --- | --- | --- |
| **M0** Skeleton | Nested compositor, xdg-shell, move/resize, KDL, CI | ✅ Done | ✅ G0 passed |
| **M1** MVP | Window Maker decorations, dock, native clock, focus, shortcuts, integer and fractional scale, TTY backend | ✅ Done | ✅ G1 passed |
| **M2** X11 and menus | XWayland, appicons, root and window menus, workspaces, legacy dock-app bridge | ✅ Done | ✅ G2 passed |
| **M3** Fidelity | Clip, Window Maker themes and plist import, mixed multi-output, native dock-apps | 🟡 Mostly done | ✅ G3 passed |
| **M4** Daily use | Preferences, lock, idle, hot corners, screenshots, package | 🟡 Mostly done | — |

**In one sentence:** the features of all five milestones are largely
there, and the first four gates have been passed: Waystep runs as a
session of its own on real hardware (TTY backend, started from SDDM or a
text console), X11 applications and dock-apps included, and draws
Window Maker themes (pixmap title bars, theme fonts, `WorkspaceBack`).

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
| TTY backend (DRM/KMS, libinput, libseat) | ✅ Run on hardware (AMD RX 6700, 1920×1080 HDMI) |

- **G1** — *daily session possible in pure Wayland*: **passed** on
  9 December 2026, on the Arch machine (AMD RX 6700, one 1920×1080 screen
  over HDMI, scale 1). Started from a text console with `waystep-session`
  and from SDDM; menus, windows (miniaturize, shade, restore), console
  switching and a clean exit work, with no error in the log. The gate
  named a 4K screen, which this machine does not have: integer and
  fractional scales are covered by the nested tests only, and a HiDPI
  screen remains to be tried in a real session.

### M2 · X11 and menus — done, gate passed

| Item | State |
| --- | --- |
| XWayland and the X11 window manager (decorations, focus, stacking, EWMH) | ✅ |
| Appicons, miniaturization to the icon | ✅ |
| Root menu (XDG applications, submenus, keyboard), window list | ✅ |
| Workspaces (shortcuts, Clip, edges, names) | ✅ |
| Legacy dock-app bridge (`wmclock` in a tile) | ✅ Works at scales 1 and 2 |

- **G2** — *`wmclock` sharp at ×2 in a tile*: **passed** on 9 December
  2026, in a real session on the Arch machine with the output forced to
  scale 2: `wmclock` sits in its tile with sharp pixels. In the same
  session, an X11 application (decorations, focus, clipboard both ways),
  miniaturization to an appicon and back, new workspaces, moving windows
  between them, the Clip and the window list work. Known gaps, outside
  the gate: X11 shapes (SHAPE) are not applied, and a dock-app whose icon window is a child of its main window
  shows the main window instead (wmgeneral-based dock-apps).
- Menus are not detachable ("tear-off"), which the specification listed.

### M3 · Fidelity — mostly done

| Item | State |
| --- | --- |
| Clip (per-workspace icons, attraction, collapse), drawers | ✅ Integrated into the dock rather than a separate tile |
| Window Maker settings import (`import-wmaker`) and export | ✅ |
| Window Maker theme packs (`.themed`, `.style`) | ✅ Colors, gradients and pixmap textures of title bars and menu titles, theme fonts, `WorkspaceBack`; other textures reduced to their average color (item 12 below) |
| Mixed multi-output (per-output scale, `wlr-output-management`) | 🟡 Implemented, never tested with two real screens |
| Native dock-apps (CPU, memory, network, battery…) | ✅ 40 dock-apps |

- **G3** — *an imported Window Maker theme renders correctly at 1× and
  2×*: **passed** on 24 December 2026, in the real TTY session on the
  Arch machine, with a theme pack written for the check: title bars
  tiled from an `.xpm` image (`tpixmap`, focused and unfocused), title
  bar and menu fonts (`TitlebarFont`, `MenuTitleFont`, `MenuTextFont`;
  the title bar grows with its font) and a solid `WorkspaceBack` as the
  desktop, at 1× and 2× (image pixels stay sharp). Real theme packs
  from the `windowmaker` package were not tried.

### M4 · Daily use — mostly done

| Item | State |
| --- | --- |
| Preferences (`waystep-prefs`, GTK 4 / libadwaita) | ✅ |
| Session lock (`ext-session-lock`), idle (`ext-idle-notify`), hot corners | ✅ |
| Screenshots (`wlr-screencopy`, grim) | ✅ Portal (xdg-desktop-portal-wlr) not tested |
| Display-manager session entry | ✅ `dist/waystep-session`, `dist/waystep.desktop` |
| AUR package (PKGBUILD) | 🟡 `dist/aur/waystep-git` (built from `main`); not published on the AUR yet |

## Delivered beyond the specification

Pipe menus (`OPEN_PLMENU`), session save and restore, per-application
attributes, wallpapers and the desktop gradient, event sounds
(`WMSound`), edge snapping, persistent desktop icons, sandboxed
applications filtered (`wp-security-context-v1`), interface in six
languages, dock-app launcher (root menu and preferences), new windows
kept inside the usable area (`configure_bounds`, then shrunk if the
application ignores it), launchers matched to reverse-DNS app_ids
(`konsole` ↔ `org.kde.konsole`).

## Missing Window Maker features

Not planned in any pull request yet.

1. **Tear-off menus** — listed in the specification (M2), absent.
2. **Legacy `OPEN_MENU`** — pipes in the cpp format (`OPEN_MENU "| cmd"`)
   and directory listings (folder → submenu of its files) are not
   imported; only `OPEN_PLMENU` is (PR #22).
3. **Interactive menu entries** (`%a` question, `%s` input) — skipped on
   import.
4. **cpp preprocessor of legacy menus** (`#include`, directives) — not
   supported.
5. **Window Maker hot-corner commands** — not imported (Waystep's own hot
   corners have no import path).
6. **Iconification animations** (zoom, twist, flip, random in WPrefs) —
   absent; PR #21 only adds the workspace slide.
7. **Persistent appicon positions** — Window Maker remembers where each
   icon was dropped (`WMState`); Waystep lines appicons up in its row.
8. **Mouse button bindings** (`MouseButtons`, `MouseWheel`: which button
   opens the root menu, wheel on the desktop) — not configurable.
9. **Dock tile, menu item and resize bar textures** — title bars, menu
   titles and the desktop draw every texture. Dock tiles (`IconBack`)
   draw two-color gradients vertically; other gradients and pixmaps fall
   back to one color. Menu items (`MenuTextBack`) and resize bars
   (`ResizebarBack`) are always one color. Other theme fonts
   (`IconTitleFont`, `ClipTitleFont`, `LargeDisplayFont`) are ignored.
10. **Crash dialog** — Window Maker offers "Restart / Exit" when it
    crashes; Waystep does not (minor).

## Next steps, in order

1. **X11 dock-apps** — an e2e check of `wmclock` at scale 2 (verified by
   hand for G2 only); SHAPE support.
2. **Multi-output** — two real screens with different scales.
3. **Themes** — try a few real theme packs (`windowmaker` package,
   `/usr/share/WindowMaker/Themes`) beyond the G3 test pack.
4. **Packaging** — publish `dist/aur/waystep-git` on the AUR; a
   versioned `waystep` package once there is a release tag.
5. **Open items** — sharp X11 applications on HiDPI
   (`_XWAYLAND_GLOBAL_OUTPUT_SCALE`, still to evaluate), input settings
   (tap-to-click, natural scrolling, per-device acceleration), dock-app
   protocol v2 (scroll wheel, right click, theme colors, restart of a
   crashed dock-app), the `AppExit` sound and sounds for events Waystep
   does not emit, the Displays page of `waystep-prefs` without
   `gsettings-desktop-schemas` (content squeezed into a narrow column),
   the Keyboard page of `waystep-prefs` showing the technical variant name
   next to XKB's description ("French (alt.) — oss": `oss` is hard to find
   among "alt.", "legacy, alt." and "alt., Latin-9 only"),
   then the other missing features above.
6. **Dock-apps** — after the on-screen review of all forty (2026-12-24):
   the context menu of tray items (`com.canonical.dbusmenu`, what
   nm-applet offers on a right click), IMAP accounts in `waystep-mail`
   (local mailboxes only), the mouse wheel in `waystep-mixer` (needs the
   protocol v2 above).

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
no automated test; it is checked by hand (gate G1).
