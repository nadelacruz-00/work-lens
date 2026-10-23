#!/usr/bin/env bash
# Builds dist/worklens@nadelacruz-00.github.io.shell-extension.zip.
# Packs only; it never installs or enables the extension.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$here"

schema=schemas/org.gnome.shell.extensions.worklens.gschema.xml

# Validate (and compile for local inspection; output is gitignored).
glib-compile-schemas --strict schemas/

mkdir -p dist
# Shell-side lib modules only; tests/ is not shipped. dbus.xml is embedded
# as lib/dbus-interface.js, so it is not shipped either.
gnome-extensions pack --force --out-dir=dist \
    --schema="$schema" \
    --extra-source=icons \
    --extra-source=lib \
    .

zip_path="dist/worklens@nadelacruz-00.github.io.shell-extension.zip"
# getSettings() loads schemas/ with Gio.SettingsSchemaSource.new_from_directory,
# which needs gschemas.compiled; recent `gnome-extensions pack` ships only the
# XML, so add the compiled file to keep a plain unzip/CLI install working.
zip -q "$zip_path" schemas/gschemas.compiled

echo "packed: $here/$zip_path"
