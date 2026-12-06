# BR2 — The page under the window

Status: **done** (2026-12-04; close-out §6). Follows BR1
(`br1_camellia_browser.md`).

## 1. Problem

Right-clicking Camellia Browser's address bar opens libcosmic's text
context menu (Cut, Copy, Paste, Select all). The menu dropped down over
the page and was cut off where it met the page: the page was drawn over it.

On Fuchsia libcosmic draws that menu into the window's own picture (an
in-window overlay; only on Wayland does it open a popup surface,
`text_input/input.rs`, `uses_popup_context_menu`). The page is a child
view of the window, and Flatland draws a transform's own content (the
window's picture was the root transform's content) before its children.
So every child view covered every overlay the window drew: the right-click
menu, and as well any tooltip, dropdown or suggestions list that reaches
into the page.

## 2. Options (operator decision, 2026-12-04)

1. libcosmic opens the menu as a runtime popup on Fuchsia, as on Wayland.
   Rejected: a fork change that touches every app's text fields.
2. The browser's own right-click menu as a runtime popup. Fixes this menu
   only.
3. **Chosen**: the page under the window. The window's picture is drawn
   over the page; the browser leaves the page's slot transparent, so the
   page shows through it and every overlay the toolbar draws is seen over
   the page. Runtime-only, opt-in per child view; no fork change, no Scenic
   patch.

## 3. Design

**Layering (runtime, `flatland.rs` `Picture`).** Flatland's z-order inside
one view is the transform tree: a transform's content, then its children in
order. A window starts as before, its picture the root transform's content.
`shell::embed_interactive_child_viewport_under(name, token, backdrop)`
moves the picture onto its own child of the root,
`PICTURE_TRANSFORM_ID` (2), kept the root's last child:

```
root (no content)
 ├── page transform  (content: backdrop, a solid rect; translated to the slot)
 │    └── view transform (content: the page's viewport)
 ├── [any view embedded over the window, re-added after the picture]
 └── picture transform (content: the window's current image)
```

- The move happens in two steps so no frame shows neither: `lift` creates
  the transform as the last child (the root still shows the last image);
  the next present sets the image on the picture transform and clears the
  root's content in the same batch. `Picture` is an atomic shared by the
  worker (embedding) and the render thread (every present, and B12b's
  `release_buffers`, which clears whichever transform holds the image).
- **Backdrop**: the page is drawn over a solid rectangle of its own size
  (white for the browser, sRGB converted to linear, C0), so where the page
  draws nothing -- before its first frame, a page without a background --
  white shows, never the desktop through the transparent slot. BR1 painted
  that white in the window's picture; it is now under the page.
- Views embedded the old way (`embed_child_viewport`, Play's video) are
  unchanged: over the picture. A window that has both re-adds its over
  views after the picture when an under view is embedded.

**The window's picture (browser).** The page slot is transparent: no
content container (`core.window.content_container = false`, whose
background spans the window), the toolbar paints its own background
(`Container::Background`), and `Application::style` clears to transparent
(libcosmic clears a maximized window to the theme colour otherwise). A
notice (no permission, an engine failure) paints the slot opaque white, so
it now shows over the page as well.

**Pointer.** The runtime passes samples inside the page's rectangle to the
page before libcosmic sees them (A8 §24). With the menu drawn over the
page, a click on a menu item there would reach the page. So
`shell::set_child_viewport_covered(name, true)` keeps the samples with the
window while the app has drawn something that takes clicks over the view:
`deliverable()` leaves a covered view out, and the router treats it as an
applet with no injector (the window keeps the sample; a press already
latched to the view finishes there). The browser covers the page on a right
press the address bar captured (only it captures a right press in the
toolbar: it opened its menu) and uncovers it on any other press -- a menu
item, a press outside the menu, a right press elsewhere, all of which close
the menu. libcosmic's in-window menu ignores Escape, so Escape neither
closes it nor uncovers. Inspect: `browser/page_covered`.

## 4. Security

None changed: the same views, the same injector, the same rectangle. A
covered view gets fewer samples, never more.

## 5. Test plan

T3 `browser` scenario: right-click the address bar over a page whose body
reports clicks in its title; `page_covered` is 1; click the menu's last
item, which lies over the page; the page's title is unchanged (the click
stopped at the menu) and `page_covered` is 0; a click in the page then
reaches it. The picture's order is checked by eye (screenshot, §6).

## 6. Close-out (2026-12-04)

- **Measured on FEMU at 1.35**: the address bar's menu draws whole over the
  page; hovering "Select All" over the page highlights it and a click runs
  it (the address is selected) and closes the menu; the page's `onclick`
  does not fire; the next click in the page reaches it. Log:
  `BR2: child viewport page covered=true`, then `false` on the item's press.
- **The header is the browser's own** (superseded by BR9: the toolbar
  is now libcosmic's header, one row). With the content container off,
  libcosmic's header paints its own background quad, and the toolbar
  another; at a fractional scale their edges fell on one row that neither
  covered (a see-through line of desktop between them). The browser turns
  libcosmic's header off (`show_headerbar = false`) and draws
  `cosmic::widget::header_bar()` itself, in one container with the toolbar:
  one background, no seam. Its window controls send libcosmic's own actions
  (`cosmic::app::Action::{Drag, Maximize, Minimize, Close}`), so they behave
  as before. No right-click on the header (libcosmic's window menu), so a
  right press the toolbar captures is the address bar's menu alone.
- **Scripted input**: libcosmic's menu runs only an item it has seen the
  pointer arrive on, so `wm-ctl click x y` (one move, press, release) on an
  item does nothing; the scenario moves to the item, then `press` and
  `release` (`input` steps), as a mouse does.
- Scenarios `browser` (53 steps then) and `browser_revoked` pass; the click
  and typing steps of BR1 pass unchanged with the page under the window.
- BR3 adds the browser menu (a popover), which covers the page the same
  way (`Browser::sync_covered`: either menu open).
- **Correction (2026-12-05, BR5 §4).** The menu's items did nothing: the
  item's release went to the page, uncovered by the press. The scenario
  above checked only that the page saw no click, and the "Select All"
  measured by hand above was not the item's doing. Fixed in the runtime's
  router (the release of a press the window took stays with the window);
  the scenario now checks the item's effect.
