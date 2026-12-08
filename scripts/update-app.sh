#!/bin/sh
# Pull the latest code, rebuild TuneOx, and install it over the copy in /Applications.
#
#   scripts/update-app.sh              # git pull, then build and install
#   scripts/update-app.sh --no-pull    # build and install what's checked out now
#
# Also installs the `tuneox` CLI (cargo install). Keys come from .keys.env as usual.
set -eu
cd "$(dirname "$0")/.."

[ "${1:-}" = "--no-pull" ] || git pull --ff-only

(cd apps/desktop && bun install --frozen-lockfile && bun run tauri build --bundles app)
cargo install --locked --quiet --path apps/cli

osascript -e 'quit app "TuneOx"' 2>/dev/null || true
rm -rf /Applications/TuneOx.app
ditto target/release/bundle/macos/TuneOx.app /Applications/TuneOx.app

echo "Installed TuneOx $(git rev-parse --short HEAD) ($(git branch --show-current)) to /Applications"
