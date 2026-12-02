#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[[ "$(uname -s)" == Darwin ]] || die 'This script requires macOS.'
command -v node >/dev/null 2>&1 || die 'Node.js 22.12 or newer is required.'

export CARGO_HOME="${CARGO_HOME:-$ROOT/.cache/cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$ROOT/.cache/rustup}"
export PATH="$CARGO_HOME/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
if [[ "$CARGO_TARGET_DIR" != /* ]]; then
    export CARGO_TARGET_DIR="$ROOT/$CARGO_TARGET_DIR"
fi

command -v cargo >/dev/null 2>&1 || die 'Rust is missing. Install the toolchain specified in rust-toolchain.toml.'
[[ -x "$ROOT/app/ui/node_modules/.bin/vite" && -x "$ROOT/app/ui/node_modules/.bin/tauri" ]] ||
    die 'UI dependencies are missing. Run: npm exec --yes --package=pnpm@11.8.0 -- pnpm -C app/ui install --frozen-lockfile'

printf '\nBuilding the interface...\n'
cd "$ROOT/app/ui"
./node_modules/.bin/vite build

printf '\nBuilding macOS application and DMG (ad-hoc signature)...\n'
cd "$ROOT/app/src-tauri"
../ui/node_modules/.bin/tauri build --bundles app,dmg \
    --config '{"build":{"beforeBuildCommand":""},"bundle":{"active":true,"category":"DeveloperTool","macOS":{"signingIdentity":"-"}}}'

printf '\nApplication: %s\nDMG directory: %s\n' \
    "$CARGO_TARGET_DIR/release/bundle/macos/NiceDB.app" \
    "$CARGO_TARGET_DIR/release/bundle/dmg"
