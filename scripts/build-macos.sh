#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

usage() {
    printf 'Usage: %s [--fast|--release]\n' "$0"
    printf '  --fast     Incremental, parallel release build for local testing (default).\n'
    printf '  --release  Use the workspace release profile for distribution.\n'
}

[[ $# -le 1 ]] || { usage >&2; exit 2; }
case "${1:---fast}" in
    --fast) mode=fast ;;
    --release) mode=release ;;
    --help|-h) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
esac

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

# An ad-hoc signature identifies a particular build, which can cause repeated
# Keychain authorization after rebuilding. Reuse an explicitly chosen identity
# or the dedicated local certificate. Never create or trust a certificate here.
if [[ -z "${APPLE_SIGNING_IDENTITY:-}" ]]; then
    local_identities="$(security find-identity -v -p codesigning |
        awk '$2 ~ /^[[:xdigit:]]+$/ && length($2) == 40 && $0 ~ /"NiceDB Local Signing"[[:space:]]*$/ {print $2}')" ||
        die 'Unable to list local signing identities.'
    if [[ "$local_identities" == *
# Cargo release profile or cross-platform release builds.
if [[ "$mode" == fast ]]; then
    export CARGO_PROFILE_RELEASE_LTO=off
    export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
    export CARGO_PROFILE_RELEASE_INCREMENTAL=true
    printf '\nFast release build: LTO off, 16 codegen units, incremental compilation.\n'
else
    printf '\nFull release build: workspace Cargo profile.\n'
fi

printf '\nBuilding the interface...\n'
cd "$ROOT/app/ui"
./node_modules/.bin/vite build

printf '\nBuilding macOS application and DMG...\n'
cd "$ROOT/app/src-tauri"
../ui/node_modules/.bin/tauri build --bundles app,dmg \
    --config '{"build":{"beforeBuildCommand":""},"bundle":{"active":true,"category":"DeveloperTool"}}'

APP="$CARGO_TARGET_DIR/release/bundle/macos/NiceDB.app"
codesign --verify --strict "$APP"
printf '\nApplication signing requirement:\n'
codesign -d -r- "$APP"

printf '\nApplication: %s\nDMG directory: %s\n' \
    "$CARGO_TARGET_DIR/release/bundle/macos/NiceDB.app" \
    "$CARGO_TARGET_DIR/release/bundle/dmg"
\n'* ]]; then
        die 'Multiple NiceDB Local Signing identities found. Set APPLE_SIGNING_IDENTITY to the intended certificate hash.'
    elif [[ -n "$local_identities" ]]; then
        export APPLE_SIGNING_IDENTITY="$local_identities"
    else
        export APPLE_SIGNING_IDENTITY="-"
    fi
fi
if [[ "$APPLE_SIGNING_IDENTITY" == "-" ]]; then
    printf '\nWarning: ad-hoc signing may require Keychain authorization after each rebuild.\n' >&2
    printf 'See docs/macos-local-signing.md to configure a persistent local identity.\n' >&2
else
    printf '\nUsing persistent signing identity: %s\n' "$APPLE_SIGNING_IDENTITY"
fi

# Scope faster settings to local macOS packaging; do not change the upstream
# Cargo release profile or cross-platform release builds.
if [[ "$mode" == fast ]]; then
    export CARGO_PROFILE_RELEASE_LTO=off
    export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
    export CARGO_PROFILE_RELEASE_INCREMENTAL=true
    printf '\nFast release build: LTO off, 16 codegen units, incremental compilation.\n'
else
    printf '\nFull release build: workspace Cargo profile.\n'
fi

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
