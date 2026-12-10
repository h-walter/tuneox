#!/bin/sh
# Pull the latest code, rebuild TuneOx, and install it over the copy in /Applications.
#
#   scripts/update-app.sh              # git pull, then build and install
#   scripts/update-app.sh --no-pull    # build and install what's checked out now
#
# Also installs the `tuneox` CLI (cargo install). Keys come from .keys.env as usual.
set -eu
cd "$(dirname "$0")/.."

# tauri builds with this set (its default minimum macOS); the C crates'
# build scripts (aws-lc-sys, openssl-sys, libsqlite3-sys) watch it, so the
# CLI must use the same value or each build throws away the other's cache.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-10.13}"
# The desktop crate relinks on every run (tauri embeds the fresh frontend);
# release's fat LTO with one codegen unit makes that ~80 s, thin LTO ~20 s.
# Release builds in CI keep the full profile.
export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-thin}"
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}"

[ "${1:-}" = "--no-pull" ] || git pull --ff-only

(cd apps/desktop && bun install --frozen-lockfile && bun run tauri build --bundles app)
cargo install --locked --quiet --path apps/cli

osascript -e 'quit app "TuneOx"' 2>/dev/null || true
rm -rf /Applications/TuneOx.app
ditto target/release/bundle/macos/TuneOx.app /Applications/TuneOx.app

echo "Installed TuneOx $(git rev-parse --short HEAD) ($(git branch --show-current)) to /Applications"
