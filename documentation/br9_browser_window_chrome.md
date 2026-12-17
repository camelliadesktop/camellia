# BR9 — Camellia Browser: libcosmic's header, a status bar, a themed backdrop

Status: **done** (2026-12-06; close-out §4). Follows BR8
(`br8_browser_hardening.md`).

## 1. Problem

On a floating window the browser's corners showed square patches outside
the window manager's rounded ring, on both themes: the dark (or light)
toolbar colour at the top, the page at the bottom. The home page in a dark
theme also flashed white before it drew.

**Why.** Flatland clips only to rectangles, so the WM does not round a
client-decorated window: a libcosmic app rounds itself, drawing
transparent pixels outside the corner arc (the fork's `WindowBackground`
and, with no content container, its header), and the WM's ring is drawn
over that edge (C6 §10). The browser did neither:

- **Top.** BR2 §6 turned libcosmic's header off and drew
  `cosmic::widget::header_bar()` in one square container with the toolbar,
  to avoid a see-through row where the header's and the toolbar's quads
  meet at a fractional scale.
- **Bottom.** The page is Chromium's own view, embedded under the window
  on an opaque backdrop (BR2), both rectangles; a child view cannot be cut
  to a curve at all.
- **Flash.** The backdrop was white whatever the theme.

## 2. Design

The browser is a libcosmic app in the ordinary way:

1. **The toolbar is libcosmic's header.** `show_headerbar` is left on,
   the content container stays off (the page slot must stay transparent);
   with no content container libcosmic draws the header on its own rounded
   background. Back, forward and reload are `header_start`, the address bar
   `header_center` (it fills the slot between them), the browser menu
   `header_end`, before the window controls -- one row, as GNOME Web and
   COSMIC Files lay theirs out. Two rows (libcosmic's header, then a
   toolbar) leave a see-through row between them: the header is 47 logical
   px (32 + 7 + 8), 63.45 device px at 1.35, so its last row is partly
   covered and the next quad's first row too. The gallery never shows it:
   its content container paints one background under the whole window.
   (A 1 px shadow under the toolbar does not cover it: the fork's tiny-skia
   renderer draws no quad shadows.) The page's title is the window's
   (`set_header_title`, C1b): the dock and the window list show it. While
   the address bar is not focused it shows the badge, the **site**, then
   the title: `www.google.com — Google` (`address::bar_title`). The site
   is the host from the URL the engine reports (punycode for an
   internationalized name), which the page cannot change; a title alone
   beside the padlock would let any HTTPS page call itself
   `accounts.google.com`. The title is isolated and its own isolates
   dropped, as in the window title. A click on the bar, Ctrl+L or F6
   shows the address in its place, all of it selected; so does a right
   press (focused and selected first, so its menu's Cut, Copy and Paste act
   on the address). The address stays while an edit is kept and while a
   navigation from the bar has not committed (the site would still be the
   last page's). Inspect: `browser/address_shows_title`.
2. **A status bar, libcosmic's `footer()`.** At least the window corner
   radius tall (libcosmic's own: `radius_s`, plus 4 above 4 px), rounded at
   the bottom unless `sharp_corners` (fullscreen on Camellia), on the
   window colour. The page ends above it, so nothing square reaches the
   arc. It says "Loading…" while a page loads. `border_padding` is 0:
   libcosmic pads the footer by it, and without a content container that
   gutter would be see-through.
3. **The header's right press.** libcosmic's header captures a right press
   (its window menu, nothing on Camellia). The browser took any captured
   right press for the address bar's context menu and covered the page; a
   press is now that menu's only inside the address bar (its bounds
   measured with the page area; the pointer's last position from
   `CursorMoved`; before the first, the press counts as the bar's).
4. **The page's edges.** A view under the window is placed on every device
   pixel its slot touches (`device_rect(.., outward)`; others still round
   each edge): where the header's or the status bar's edge covers a row in
   part, the page shows behind the blend, never the desktop.
5. **A themed backdrop.** The page's backdrop is the theme's window colour
   (`background(false).base`, opaque), passed to `engine::start` and
   updated by `Command::Theme` through a new runtime call,
   `shell::set_child_viewport_backdrop` (and `_for(koid, ..)`;
   worker-serialized, as BR8's placement; a colour asked for before the
   embed is kept for it).
   **Amended (2026-12-14):** once the first page commits, the backdrop is
   white in either theme (`engine::PAGE_BACKDROP`). WebEngine leaves
   transparent what a page paints no background for, so a site without
   one and without a dark mode (bbc.com/news) drew its default black text
   on the dark window colour. The theme's colour now covers only the
   frames before the first page, which is what the flash needed; a site
   with a dark mode paints its own background. Left open: a page that
   declares `color-scheme: dark` with no background gets white text on
   white (Chrome paints it a dark canvas).
6. **The home page** sets every colour for both schemes (background, text,
   cards, borders, accent; WCAG AA): WebEngine keeps a white canvas under
   `color-scheme: dark` while the default text turns white.

**Options not taken.** Square bottom corners for the browser
(`ring_rounding_for`, as for SSD windows): consistent, not rounded. WM
corner masks: the notch would need the desktop's own pixels. A rounded
page: WebEngine has no such API.

## 3. Tests

Unit tests: `device_rect` (rounded and grown edges, float error at a
whole pixel); `bar_title` (site first, a title posing as another site,
the page's own isolates, punycode, no host). The `browser` scenario checks the bar shows the title after a
click in the page, and the address after a click on it. The scenarios'
pointer steps on the toolbar moved to the header row (y 23 on a maximized
window). QA on FEMU, both
themes, at 1.0 and 1.35: all four corners round with no patch; no seam
under the header or above the status bar; a right press on the header
leaves the page clickable; a dark-theme start shows no white before the
home page.

## 4. Close-out (2026-12-06)

- **Automated tests** (recorded in commit `e7ec0cc1`): `run_all.py` on a fresh
  FEMU — host, build, unit 66/66, golden green (`workspace_indicator` passed
  twice alone), `--only gpu` green (6).
- **Manual QA on FEMU:** verified rounded corners, single-row header toolbar,
  address bar site+title/address switching, right-click menu on the address
  bar, status bar footer, and dark-theme backdrop/home page; updated
  `documentation/screenshots/desktop-dark.jpg` (`1440x810`, 106 KB progressive
  JPEG).
