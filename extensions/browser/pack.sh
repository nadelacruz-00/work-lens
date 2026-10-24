#!/usr/bin/env bash
# Builds dist/worklens-chromium.zip and dist/worklens-firefox.xpi from the
# unpacked builds in dist/chromium and dist/firefox. Needs `npm ci` first.
# Packs only; it never installs the extension into a browser.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$here"

node_modules/.bin/tsc -p tsconfig.worker.json
node_modules/.bin/tsc -p tsconfig.page.json
node_modules/.bin/tsc -p tsconfig.json
node scripts/build.mjs
node scripts/extension-id.mjs

pack() { # <unpacked dir> <archive>
    rm -f "$2"
    # Files at the archive root, sorted, no extra attributes.
    (cd "$1" && find . -type f -printf '%P\n' | LC_ALL=C sort | zip -q -X -@ "$here/$2")
    echo "packed: $here/$2"
}

pack dist/chromium dist/worklens-chromium.zip
pack dist/firefox dist/worklens-firefox.xpi
