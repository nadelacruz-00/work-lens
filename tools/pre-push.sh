#!/usr/bin/env bash
# Pre-push checks: the fixtures leak guard and formatting.
# Install: ln -s ../../tools/pre-push.sh .git/hooks/pre-push
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
cargo test -p worklens-core --test fixtures_denylist
cargo fmt --all -- --check
