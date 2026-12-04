#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

usage() {
    printf 'Usage: %s [--fast|--release] [--install|--authorize]\n' "$0"
    printf '  --fast     Incremental, parallel release build for local testing (default).\n'
    printf '  --release  Use the workspace release profile for distribution.\n'
    printf '  --install    Confirm installation to /Applications and launch (recommended).\n'
    printf '  --authorize  Legacy: install and run old per-item Keychain authorization.\n'
}

mode=fast
mode_set=false
authorize=false
install=false
while [[ $# -gt 0 ]]; do
    case "$1" in
        --fast|--release)
            [[ "$mode_set" == false ]] || die 'Choose only one build mode.'
            mode="${1#--}"; mode_set=true ;;
        --install) install=true ;;
        --authorize) authorize=true; install=true ;;
        --help|-h) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
    shift
done
if [[ "$install" == true ]]; then
    [[ -t 0 && -t 2 ]] || die 'Installation requires an interactive terminal.'
    [[ "$(id -u)" != 0 ]] || die 'Do not run installation as root.'
fi
if [[ "$authorize" == true ]]; then
    printf 'Warning: --authorize is a legacy option; the encrypted vault uses ordinary Keychain prompts. Prefer --install.\n' >&2
fi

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
    if [[ "$local_identities" == *$'\n'* ]]; then
        die 'Multiple NiceDB Local Signing identities found. Set APPLE_SIGNING_IDENTITY to the intended certificate hash.'
    elif [[ -n "$local_identities" ]]; then
        export APPLE_SIGNING_IDENTITY="$local_identities"
    else
        export APPLE_SIGNING_IDENTITY="-"
    fi
fi
if [[ "$APPLE_SIGNING_IDENTITY" == "-" ]]; then
    [[ "$authorize" == false ]] || die '--authorize requires a persistent signing certificate.'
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

if [[ "$install" == true ]]; then
    installed=/Applications/NiceDB.app
    printf '\nThe following optional step replaces %s with the new build.\n' "$installed"
    printf 'Quit NiceDB and nicedb-cli before continuing. No sudo will be used.\n'
    read -r -p 'Type INSTALL to replace the application: ' answer
    [[ "$answer" == INSTALL ]] || die 'Installation cancelled; build artifacts retained.'
    if /usr/bin/pgrep -x nicedb >/dev/null || /usr/bin/pgrep -x nicedb-cli >/dev/null; then
        die 'NiceDB or its CLI is still running; quit it before installing.'
    fi
    [[ ! -L "$installed" ]] || die 'Refusing to replace a symlink.'
    [[ ! -e "$installed" || -d "$installed" ]] || die 'Unexpected installation target.'
    # Stage on the same filesystem. Retain the previous app until the new
    # bundle is verified and moved successfully; never remove user data.
    stage="$(mktemp -d /Applications/.NiceDB-install.XXXXXXXX)" ||
        die 'Cannot write to /Applications; install manually and run authorization.'
    /usr/bin/ditto "$APP" "$stage/NiceDB.app" ||
        die "Copy failed; staging directory retained: $stage"
    /usr/bin/codesign --verify --strict "$stage/NiceDB.app" ||
        die "Staged signature invalid; staging directory retained: $stage"
    # The new vault needs no private ACL editing. Keep the legacy option
    # available for explicit recovery of old Keychain entries only.
    if [[ "$authorize" == true ]]; then
        bash "$ROOT/scripts/authorize-macos-keychain.sh" --dry-run --app "$stage/NiceDB.app" ||
            die "Legacy authorization preview failed; staging directory retained: $stage"
    fi
    if [[ -e "$installed" ]]; then
        mv "$installed" "$stage/previous.app" || die "Cannot move previous app: $stage"
    fi
    if ! mv "$stage/NiceDB.app" "$installed"; then
        if [[ -d "$stage/previous.app" && ! -e "$installed" ]]; then
            mv "$stage/previous.app" "$installed" || true
        fi
        die "Installation failed; inspect backup in $stage"
    fi
    if [[ "$authorize" == true ]]; then
        if ! bash "$ROOT/scripts/authorize-macos-keychain.sh" --apply --app "$installed"; then
            die "App installed, but legacy authorization incomplete. Previous app (if any): $stage/previous.app. Retry manually."
        fi
    fi
    rm -rf -- "$stage"
    /usr/bin/open "$installed"
fi
