# Templates

What `tools/new_app.py` makes a new application from. Design:
[t_app_templates.md](../documentation/t_app_templates.md).

    python3 src/camellia/tools/new_app.py org.camelliadesktop.Weather "Weather"

writes `//src/camellia/weather`: a window with a navigation bar, a menu, an
About page, its own settings and eleven languages. `--applet` adds a panel
applet. It then says what to add to the build.

**Menu width.** A menu has one fixed width and shortens a label that does not
fit, so leave room for translations: German, Greek and Dutch are often half as
long again as English. The template's menu is 320, as in COSMIC's Terminal;
Files has 360. libcosmic's own default, 150, fits little but English. Set it
with `item_width`, no wider than the window at its narrowest.

- `cosmic_app.gni`: the build rules those applications share.
- `app/`, `applet/`: Camellia's files, with `{{names}}` for the generator. The
  rest is pop-os's `cosmic-app-template`
  (`third_party_patches/submodules/cosmic_app_template`).
- `../camellia_template_example`: what comes out. Change it only by changing
  the templates and running `tools/test_new_app.py --remake`.
