#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""T-APP: start a Camellia application from pop-os's own template.

    python3 src/camellia/tools/new_app.py org.camelliadesktop.Weather "Weather"
    python3 src/camellia/tools/new_app.py org.camelliadesktop.Weather "Weather" --applet

The application's model, configuration and localisation come from
cosmic-app-template (a submodule, never edited); what Camellia adds comes from
templates/. The result is //src/camellia/<package>, which builds as it is.
Design: documentation/t_app_templates.md.
"""

import argparse
import os
import re
import sys

import format as fmt

CAMELLIA = os.path.normpath(os.path.join(os.path.dirname(__file__), ".."))
UPSTREAM = os.path.join(
    CAMELLIA, "third_party_patches", "submodules", "cosmic_app_template"
)
TEMPLATES = os.path.join(CAMELLIA, "templates")
LANGUAGES = ["de", "el", "en", "es", "fr", "it", "nl", "pl", "pt", "ro", "sv"]
APPLET_WIDTH = 28

# What Camellia changes in upstream's files, by file: each text is there
# exactly once, or the pin moved past it and the change needs another look.
EDITS = {
    "src/app.rs": [
        (
            '"../resources/icons/hicolor/scalable/apps/icon.svg"',
            '"../icon.svg"',
        ),
        (
            'APP_ID: &\'static str = "dev.mmurphy.Test"',
            'APP_ID: &\'static str = "{{id}}"',
        ),
        (
            """            Message::LaunchUrl(url) => match open::that_detached(&url) {
                Ok(()) => {}
                Err(err) => {
                    eprintln!("failed to open {url:?}: {err}");
                }
            },
""",
            """            Message::LaunchUrl(url) => {
                // An app cannot open a link on Camellia yet.
                log::info!("not opened: {url}");
            }
""",
        ),
        (
            """                vec![menu::Item::Button(fl!("about"), None, MenuAction::About)],
            ),
        )]);
""",
            """                vec![menu::Item::Button(fl!("about"), None, MenuAction::About)],
            ),
        )])
        // Wide enough for every language: a menu does not grow with its
        // labels, and the default, 150, cuts most translations short. Files
        // has 360, Terminal 320.
        .item_width(menu::ItemWidth::Uniform(320));
""",
        ),
    ],
    "src/config.rs": [],
    "src/i18n.rs": [("{% raw %}\n", ""), ("{% endraw %}\n", "")],
    "i18n/en/cosmic_app_template.ftl": [
        ("{{ project-name | title_case }}", "{{name}}"),
        # For the Linux desktop file only, which app.ron replaces.
        ("app-comment = {{ description }}\napp-keywords =\n", ""),
        ("Welcome to COSMIC! \u2728", "Welcome"),
    ],
}


class TemplateError(Exception):
    pass


def read(*path):
    with open(os.path.join(*path), encoding="utf-8") as f:
        return f.read()


def upstream(path):
    """One of upstream's files, with Camellia's changes."""
    text = read(UPSTREAM, path)
    for old, new in EDITS[path]:
        if text.count(old) != 1:
            raise TemplateError(
                f"{path}: expected once, found {text.count(old)}: {old!r}"
            )
        text = text.replace(old, new)
    return text.replace("{{ license }}", "{{license}}")


def fill(text, values):
    """`text` with every `{{key}}` replaced; an unknown one is an error."""

    def value(match):
        if match[1] not in values:
            raise TemplateError(f"unknown placeholder {match[0]}")
        return values[match[1]]

    return re.sub(r"\{\{\s*([\w|. -]+?)\s*\}\}", value, text)


def generate(app_id, name, summary, package, applet, licence, repository):
    """The new application's files: relative path to text."""
    values = {
        "id": app_id,
        "name": name,
        "summary": summary,
        "crate": package,
        "version": "0.1.0",
        "license": licence,
        "repository": repository,
        "languages": ", ".join(f'"{l}"' for l in LANGUAGES),
        "catalogue": "".join(
            f'    "i18n/{l}/{package}.ftl",\n' for l in LANGUAGES
        ),
        "applet_width": str(APPLET_WIDTH),
        "applet_files": (
            "- `applet/main.rs`: its panel applet, a component of its own.\n"
            if applet
            else ""
        ),
        "has_applet": "  has_applet = true\n" if applet else "",
        "permissions": (
            '    permissions: [(name: "panel.applet", reason: "Show an applet in the panel")],\n'
            if applet
            else ""
        ),
        "applet": (
            f'    applet: (component: "meta/{package}_applet.cm", width: {APPLET_WIDTH}),\n'
            if applet
            else ""
        ),
    }
    files = {
        "BUILD.gn": read(TEMPLATES, "app", "BUILD.gn.in"),
        "app.ron": read(TEMPLATES, "app", "app.ron.in"),
        "README.md": read(TEMPLATES, "app", "README.md.in"),
        "icon.svg": read(TEMPLATES, "app", "icon.svg"),
        "Cargo.toml": read(TEMPLATES, "app", "Cargo.toml.in"),
        "i18n.toml": read(CAMELLIA, "camellia_l10n", "i18n.toml"),
        f"meta/{package}.cml": read(TEMPLATES, "app", "app.cml.in"),
        "src/main.rs": read(TEMPLATES, "app", "main.rs.in"),
        "src/app.rs": upstream("src/app.rs"),
        "src/config.rs": upstream("src/config.rs"),
        "src/i18n.rs": upstream("src/i18n.rs"),
        f"i18n/en/{package}.ftl": upstream("i18n/en/cosmic_app_template.ftl"),
    }
    for language in LANGUAGES:
        if language != "en":
            files[f"i18n/{language}/{package}.ftl"] = read(
                TEMPLATES, "app", "i18n", f"{language}.ftl"
            )
    if applet:
        files["applet/main.rs"] = read(TEMPLATES, "applet", "main.rs.in")
        files[f"meta/{package}_applet.cml"] = read(
            TEMPLATES, "applet", "applet.cml.in"
        )
    return {path: fill(text, values) for path, text in files.items()}


def write(files, out):
    """Writes the files, in Camellia's style, whatever style upstream has."""
    paths = []
    for path, text in files.items():
        path = os.path.join(os.path.abspath(out), path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
        paths.append(path)
    fmt.main(paths)


def package_name(app_id):
    """`org.example.MyWeather` as `my_weather`."""
    last = app_id.rsplit(".", 1)[-1]
    return (
        re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", last).replace("-", "_").lower()
    )


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Start a Camellia application."
    )
    parser.add_argument(
        "id", help="its app id, such as org.camelliadesktop.Weather"
    )
    parser.add_argument("name", help="its name, as people read it")
    parser.add_argument("--summary", default="An application for Camellia")
    parser.add_argument(
        "--package", help="default: the id's last part, my_weather"
    )
    parser.add_argument(
        "--applet", action="store_true", help="and a panel applet"
    )
    parser.add_argument("--license", default="BSD-3-Clause", help="an SPDX id")
    parser.add_argument("--repository", default="https://camelliadesktop.org")
    parser.add_argument(
        "--out", help="the folder to write (default: in the tree)"
    )
    args = parser.parse_args(argv)

    # camellia_apps::is_app_id: the store refuses any other.
    if not re.fullmatch(
        r"org\.camelliadesktop(\.[A-Za-z][A-Za-z0-9_-]*)+", args.id
    ):
        parser.error(
            f"{args.id!r} is not an app id: org.camelliadesktop.Weather"
        )
    for text in (args.name, args.summary, args.license, args.repository):
        # `$` is GN's; the rest end a string or a line in some file written.
        if re.search(r'["\\{}$\x00-\x1f\x7f]', text):
            parser.error(
                f"{text!r} has a quote, a brace, a backslash, a dollar sign or"
                " a control character in it"
            )
    package = args.package or package_name(args.id)
    if not re.fullmatch(r"[a-z][a-z0-9_]*", package):
        parser.error(
            f"{package!r} is not a package name; give one with --package"
        )

    out = args.out or os.path.join(CAMELLIA, package)
    if not args.out and os.path.exists(out):
        parser.error(f"{out} exists")
    if not os.path.exists(os.path.join(UPSTREAM, "src", "app.rs")):
        sys.exit(
            "cosmic_app_template is not checked out: git submodule update --init"
        )
    try:
        files = generate(
            args.id,
            args.name,
            args.summary,
            package,
            args.applet,
            args.license,
            args.repository,
        )
    except TemplateError as e:
        sys.exit(f"new_app: {e}")
    write(files, out)
    if not args.out:
        print(
            f"""{out} is written. To build it and put it in the image:
  1. BUILD.gn: add "{package}" to the applications' deps
  2. base_packages.gni: add "//src/camellia/{package}:{package}" to the cache list
  3. fx build
To offer it in the Store as well: camellia_catalog/BUILD.gn."""
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
