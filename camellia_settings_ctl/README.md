# camellia_settings_ctl

`settings-ctl`: a command-line client for the settings provider, for driving
`camellia.settings.ConfigManager` and `ThemeManager` from the host without
the Settings application -- scripting, QA, and recovering a desktop whose
settings are wrong.

It is a never-eager session child that holds the two privileged managers, so
the only way to run it is inside its own component namespace with
`ffx component explore`.

## Running

```sh
# Once per device boot, so the component is resolvable.
ffx component resolve core/session-manager/session:session/camellia_settings_ctl

ffx component explore core/session-manager/session:session/camellia_settings_ctl \
  -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_settings_ctl \
  -c 'settings-ctl <command>'
```

`-l namespace` is required: the managers are only visible from the
component's own `/svc`.

## Commands

```
settings-ctl theme list
settings-ctl theme select-dark <name>
settings-ctl theme select-light <name>
settings-ctl theme mode dark|light
settings-ctl theme mode auto [sun|<HH:MM light> <HH:MM dark>]   # G9; default the last schedule
settings-ctl theme gap <px>
settings-ctl theme desktop <#rrggbb>|theme [dark|light]   # C13: per mode; default the active one
settings-ctl theme shadow <margin> <offset_y> <focused> <unfocused> [dark|light]
settings-ctl theme hint on|off|auto|strength <0..0.3>|colour <#rrggbb>   # C16, the active mode
settings-ctl theme customize dark|light '<builder patch ron>'
settings-ctl theme reset-custom dark|light
settings-ctl theme show
settings-ctl theme fonts show
settings-ctl theme fonts interface <family>|default [weight]
settings-ctl theme fonts mono <family>|default [weight]
settings-ctl theme fonts star [<family>...]   # none: the font server's order
settings-ctl theme fonts hinting on|off         # K5: on = grid-fitted (Windows-like), off = smooth (macOS-like)
settings-ctl theme fonts darkening on|off       # K11: heavier small text, clearer light text (macOS-like); smooth text only
settings-ctl fonts list                         # K4d: installed fonts
settings-ctl fonts install /data/<file>         # see install-font.sh
settings-ctl fonts remove <file name>
settings-ctl config set '<ron fragment>'
settings-ctl config reset
settings-ctl config show
settings-ctl intl show                          # G8: the language, hour cycle and time zone
settings-ctl intl set-languages [<tag>,...]     # e.g. el,en-US; none: the login language
settings-ctl intl set-hour-cycle auto|h23|h12
settings-ctl intl set-time-zone <IANA zone>     # admin; e.g. Europe/Athens
settings-ctl intl set-login-language <tag>      # admin
```

The `intl` commands write the `intl` section through `ConfigManager.Set`;
the settings service validates them and writes setui's
`fuchsia.settings.Intl` (g8_n0_intl_design.md §4). A language change
relaunches the shell; apps use it when they next start.

Examples:

```sh
# A theme per mode, then switch.
settings-ctl theme select-light cosmic-light
settings-ctl theme mode light

# A red accent on the dark theme, then back to the theme's own.
settings-ctl theme customize dark '(accent: Some((red: 0.9, green: 0.3, blue: 0.2)))'
settings-ctl theme reset-custom dark

# One configuration key; the fragment is merged over what is stored.
settings-ctl config set '(input: (double_click_ms: 250))'

# Everything back to the packaged defaults.
settings-ctl config reset
```

`theme show` prints the active theme's name, generation and `Chrome` table;
`config show` prints the effective configuration document.

## Source

`src/main.rs` -- argument parsing and one FIDL call per command.

## Installing a font from the host (K4d)

```sh
src/camellia/camellia_settings_ctl/install-font.sh path/to/Lobster-Regular.ttf
```

The script pushes the file into this component's `/data` over `ffx target
ssh` and runs `settings-ctl fonts install` on it; `camellia_font_server`
validates it (it must parse, be at most 64 MiB, and not name a bundled
family), stores it, and tells every running client. It is the install path
until the platform has a file picker; the Settings Fonts page lists and
removes installed fonts.
