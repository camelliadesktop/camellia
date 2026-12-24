# E4b: the launcher as a grid of icons

**Status:** built and verified on FEMU. Replaces the list of
[E4](e4_camellia_launcher.md); the surface, the ways to open and close it, the
keyboard grab and what a choice does are E4's, unchanged.

## What the user sees

A floating panel, centred, 720 x 520:

- **A search field**, large, across the top. It has the keyboard from the start.
- **Category buttons**: All, Productivity, Media, Internet, System, Utilities.
- **The apps**, as 64-pixel icons with their names under them, six across,
  under a heading per category. Every category is shown, also an empty one,
  which says so. A button shows its category alone.
- **A dot under the icon** of an app that is running.
- **Typing** searches every app, whatever category is chosen, and shows the
  results as one grid, best first, the best one selected. `Enter` opens it.
- **The arrow keys** move in all four directions, and the grid scrolls to keep
  the selection in view. `Tab` and `Shift+Tab` go through the categories.

Not included: recent apps, groups the user makes, dragging. Flatland cannot blur
what is behind, so the panel stays the theme's surface.

## Categories

An app already says what it is: `categories` in its `app.ron`, in freedesktop's
words. The library now carries them (`AppEntry.categories`), and
`camellia_apps::Category::of` maps them to ours, in one table:

| Ours | freedesktop's |
|---|---|
| Productivity | Office, TextEditor, WordProcessor, Spreadsheet, Presentation, Calendar, ContactManagement, ProjectManagement |
| Media | AudioVideo, Audio, Video, Graphics, Photography, Game |
| Internet | Network, WebBrowser, Email, Chat, InstantMessaging, News |
| System | System, Settings, FileManager, Monitor, PackageManager |
| Utilities | everything else, and an app that names none |

The first of our categories, in that order, that any of its words belongs to
wins: the Text Editor (`Utility`, `TextEditor`) is Productivity. The entries that
are not packages (Settings, the Store, the System Monitor) say theirs in
`camellia_settings/data/apps.ron`.

## Search order

`camellia_apps::search`: the name starts with the words typed; then a word of the
name does; then the name contains them; then a keyword does. Within each, by name.
It finds exactly what E4's filter found.

## The parts

| Where | What |
|---|---|
| `camellia_apps` | `Category`, `search`: pure, shared |
| `camellia_launcher/src/grid.rs` | pure: the sections, a move by an arrow key, where the selection is, and how far to scroll to show it |
| `camellia_launcher/src/main.rs` | the application: state, keys, drawing |

**Moving.** Left and right go through the apps in reading order, across headings.
Up and down keep the column, across headings too, and stop at the last app of a
shorter row; they do not wrap. An empty category is stepped over.

**Scrolling.** Every row and heading has a fixed height, so where a tile is is
arithmetic. The view scrolls by as little as shows the selected tile whole, and
its heading when it is in a category's first row.

**The keyboard.** The search field keeps it. Left and right also reach the field,
so its caret is put back at the end after each: the next letter typed goes where
the user expects. The toolkit's own `Tab` focus is off, since focus on a button
would take `Enter` from the grid.

## Settings

`launcher.width` and `height` become 720 and 520 (`defaults.ron`). The number of
columns follows the width, which is at least 640: what the category buttons need in
the widest language.

## Tests

- `camellia_apps`: the table, the order of results, that every shipped `app.ron`
  and system entry lands where it should.
- `grid.rs`: moves over uneven rows and empty categories, the ends, the scroll.
- On the device: the `launcher` golden at every scale; `launcher_grid` (the arrow
  keys past the bottom of the view, and the dot) and `launcher_category` (`Tab`,
  then a search over every app).
