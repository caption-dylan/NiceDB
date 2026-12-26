#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

usage() {
    printf 'Usage: %s [--fast|--release] [--install|--authorize] [--identity HASH] [--notary-profile PROFILE] [--no-notarize|--unsigned]\n' "$0"
    printf '  --fast              Incremental release build (default).\n'
    printf '  --release           Use the workspace release profile.\n'
    printf '  --install           Confirm installation to /Applications and launch.\n'
    printf '  --authorize         Legacy: install and run old per-item Keychain authorization.\n'
    printf '  --identity HASH     Developer ID Application or local signing identity.\n'
    printf '  --notary-profile N  notarytool Keychain profile (default: AC_NOTARY).\n'
    printf '  --no-notarize       Sign the app but skip Apple notarization.\n'
    printf '  --unsigned          Build with an ad-hoc signature.\n'
}

mode=fast
mode_set=false
authorize=false
install=false
notarize=true
identity_arg=""
notary_profile="${NOTARY_PROFILE:-AC_NOTARY}"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --fast|--release)
            [[ "$mode_set" == false ]] || die 'Choose only one build mode.'
            mode="${1#--}"; mode_set=true ;;
        --install) install=true ;;
        --authorize) authorize=true; install=true ;;
        --identity)
            [[ $# -ge 2 ]] || die '--identity requires a certificate hash.'
            identity_arg="$2"; shift ;;
        --notary-profile)
            [[ $# -ge 2 ]] || die '--notary-profile requires a profile name.'
            notary_profile="$2"; shift ;;
        --no-notarize) notarize=false ;;
        --unsigned) identity_arg="-"; notarize=false ;;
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

# Prefer a Developer ID Application identity for distribution. If none is
# installed, retain the existing NiceDB Local Signing / ad-hoc workflow.
if [[ -n "$identity_arg" ]]; then
    APPLE_SIGNING_IDENTITY="$identity_arg"
elif [[ -z "${APPLE_SIGNING_IDENTITY:-}" ]]; then
    identities="$(security find-identity -v -p codesigning)" ||
        die 'Unable to list signing identities.'
    developer_ids="$(awk '$2 ~ /^[[:xdigit:]]+$/ && length($2) == 40 && /"Developer ID Application:/ {print $2}' <<<"$identities")"
    if [[ -n "$developer_ids" ]]; then
        [[ "$developer_ids" != *$'\n'* ]] || die 'Multiple Developer ID Application identities found. Set APPLE_SIGNING_IDENTITY explicitly.'
        APPLE_SIGNING_IDENTITY="$developer_ids"
    else
        local_ids="$(awk '$2 ~ /^[[:xdigit:]]+$/ && length($2) == 40 && /"NiceDB Local Signing"[[:space:]]*$/ {print $2}' <<<"$identities")"
        [[ "$local_ids" != *$'\n'* ]] || die 'Multiple NiceDB Local Signing identities found. Set APPLE_SIGNING_IDENTITY explicitly.'
        APPLE_SIGNING_IDENTITY="${local_ids:--}"
    fi
fi
export APPLE_SIGNING_IDENTITY
if [[ "$APPLE_SIGNING_IDENTITY" == "-" ]]; then
    [[ "$authorize" == false ]] || die '--authorize requires a persistent signing certificate.'
    [[ "$notarize" == false ]] || printf '\nWarning: no Developer ID identity found; Apple notarization is skipped for this ad-hoc build.\n' >&2
    printf 'See docs/macos-local-signing.md to configure a persistent local identity.\n' >&2
    export ND_NOTARIZE=false
else
    identity_details="$(security find-identity -v -p codesigning | grep -F -- "$APPLE_SIGNING_IDENTITY" || true)"
    [[ -n "$identity_details" ]] || die "Signing identity not found: $APPLE_SIGNING_IDENTITY"
    printf '\nUsing signing identity: %s\n' "$APPLE_SIGNING_IDENTITY"
    if grep -q 'Developer ID Application:' <<<"$identity_details"; then
        if [[ "$notarize" == true ]]; then
            [[ -n "$notary_profile" ]] || die 'Set NOTARY_PROFILE or pass --notary-profile.'
            xcrun notarytool history --keychain-profile "$notary_profile" >/dev/null ||
                die "Cannot access notarytool profile: $notary_profile"
            export ND_NOTARIZE=true ND_NOTARY_PROFILE="$notary_profile"
            printf 'Apple notarization enabled (Keychain profile: %s).\n' "$notary_profile"
        else
            export ND_NOTARIZE=false
        fi
    else
        [[ "$notarize" == false ]] || printf 'Warning: selected identity is not a Developer ID Application certificate; notarization is skipped.\n' >&2
        export ND_NOTARIZE=false
    fi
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

printf '\nBuilding macOS application (DMG will be created after signing)...\n'
cd "$ROOT/app/src-tauri"
../ui/node_modules/.bin/tauri build --bundles app \
    --config '{"build":{"beforeBuildCommand":""},"bundle":{"active":true,"category":"DeveloperTool"}}'

APP="$CARGO_TARGET_DIR/release/bundle/macos/NiceDB.app"
codesign --verify --deep --strict --verbose=2 "$APP"
printf '\nApplication signing requirement:\n'
codesign -d -r- "$APP"

DMG_DIR="$CARGO_TARGET_DIR/release/bundle/dmg"
mkdir -p "$DMG_DIR"
DMG="$DMG_DIR/NiceDB.dmg"
rm -f "$DMG"

command -v ditto >/dev/null 2>&1 || die 'ditto is required for DMG packaging.'
command -v hdiutil >/dev/null 2>&1 || die 'hdiutil is required for DMG packaging.'
command -v xcrun >/dev/null 2>&1 || die 'Xcode command line tools are required.'

# Check free space before creating any temporary image. The previous Tauri
# app,dmg flow mounted an intermediate image and copied the entire app into it,
# then the notarization flow built a second image. Build only the .app above
# and create exactly one final DMG here.
app_bytes="$(du -sk "$APP" | awk '{print $1 * 1024}')"
available_bytes="$(df -Pk "$CARGO_TARGET_DIR" | awk 'END {print $4 * 1024}')"
required_bytes="$((app_bytes * 2 + 536870912))"
printf '\nPackaging disk space: app %s bytes, available %s bytes.\n' "$app_bytes" "$available_bytes"
(( available_bytes >= required_bytes )) ||
    die "Insufficient free space for DMG packaging. Need approximately $((required_bytes / 1024 / 1024)) MiB free on the volume containing $CARGO_TARGET_DIR; free space and retry."

work="$(mktemp -d "$CARGO_TARGET_DIR/.nicedb-package.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT

submit_notary() {
    local artifact="$1" label="$2" status
    printf '\nSubmitting %s for Apple notarization...\n' "$label"
    xcrun notarytool submit "$artifact" --keychain-profile "$ND_NOTARY_PROFILE" --wait --output-format json > "$work/notary.json"
    cat "$work/notary.json"
    status="$(/usr/bin/plutil -extract status raw -o - "$work/notary.json")"
    [[ "$status" == Accepted ]] || die "$label notarization was not accepted (status: $status)."
}

if [[ "${ND_NOTARIZE:-false}" == true ]]; then
    # Notarize and staple the app before packaging it. Remove the upload ZIP
    # immediately after acceptance to avoid retaining a second full copy.
    ditto -c -k --sequesterRsrc --keepParent "$APP" "$work/NiceDB-notarize.zip"
    submit_notary "$work/NiceDB-notarize.zip" 'NiceDB.app'
    xcrun stapler staple "$APP"
    xcrun stapler validate "$APP"
    spctl --assess --type execute --verbose=2 "$APP"
    rm -f "$work/NiceDB-notarize.zip"
fi

# APFS clone avoids physically duplicating the full application in the DMG
# staging directory. The staging directory is on the same volume as the app.
mkdir "$work/dmg"
cp -cR "$APP" "$work/dmg/NiceDB.app" ||
    die 'Unable to create an APFS clone for DMG staging. Ensure the build volume is APFS and has sufficient free space.'
ln -s /Applications "$work/dmg/Applications"
hdiutil create -volname "NiceDB" -srcfolder "$work/dmg" -format UDZO "$work/NiceDB.dmg"
if [[ "$APPLE_SIGNING_IDENTITY" != "-" ]]; then
    codesign --force --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$work/NiceDB.dmg"
fi

if [[ "${ND_NOTARIZE:-false}" == true ]]; then
    submit_notary "$work/NiceDB.dmg" 'NiceDB.dmg'
    xcrun stapler staple "$work/NiceDB.dmg"
    xcrun stapler validate "$work/NiceDB.dmg"
    spctl --assess --type open --context context:primary-signature --verbose=2 "$work/NiceDB.dmg"
fi

hdiutil verify "$work/NiceDB.dmg"
mv -f "$work/NiceDB.dmg" "$DMG"
printf '\nDMG created: %s\n' "$DMG"
if [[ "${ND_NOTARIZE:-false}" == true ]]; then
    printf 'Apple notarization and stapling completed.\n'
elif [[ "$APPLE_SIGNING_IDENTITY" != "-" ]]; then
    printf 'Signed build complete; notarization was skipped.\n'
fi

printf '\nApplication: %s\nDMG directory: %s\n' \
    "$APP" \
    "$DMG_DIR"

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
\n'* ]] || die 'Multiple Developer ID Application identities found. Set APPLE_SIGNING_IDENTITY explicitly.'
        APPLE_SIGNING_IDENTITY="$developer_ids"
    else
        local_ids="$(awk '$2 ~ /^[[:xdigit:]]+$/ && length($2) == 40 && /"NiceDB Local Signing"[[:space:]]*$/ {print $2}' <<<"$identities")"
        [[ "$local_ids" != *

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
\n'* ]] || die 'Multiple NiceDB Local Signing identities found. Set APPLE_SIGNING_IDENTITY explicitly.'
        APPLE_SIGNING_IDENTITY="${local_ids:--}"
    fi
fi
export APPLE_SIGNING_IDENTITY
if [[ "$APPLE_SIGNING_IDENTITY" == "-" ]]; then
    [[ "$authorize" == false ]] || die '--authorize requires a persistent signing certificate.'
    [[ "$notarize" == false ]] || printf '\nWarning: no Developer ID identity found; Apple notarization is skipped for this ad-hoc build.\n' >&2
    printf 'See docs/macos-local-signing.md to configure a persistent local identity.\n' >&2
else
    identity_details="$(security find-identity -v -p codesigning | grep -F -- "$APPLE_SIGNING_IDENTITY" || true)"
    [[ -n "$identity_details" ]] || die "Signing identity not found: $APPLE_SIGNING_IDENTITY"
    printf '\nUsing signing identity: %s\n' "$APPLE_SIGNING_IDENTITY"
    if grep -q 'Developer ID Application:' <<<"$identity_details"; then
        if [[ "$notarize" == true ]]; then
            [[ -n "$notary_profile" ]] || die 'Set NOTARY_PROFILE or pass --notary-profile.'
            xcrun notarytool history --keychain-profile "$notary_profile" >/dev/null ||
                die "Cannot access notarytool profile: $notary_profile"
            export ND_NOTARIZE=true ND_NOTARY_PROFILE="$notary_profile"
            printf 'Apple notarization enabled (Keychain profile: %s).\n' "$notary_profile"
        fi
    else
        [[ "$notarize" == false ]] || {
            printf 'Warning: selected identity is not a Developer ID Application certificate; notarization is skipped.\n' >&2
        }
        export ND_NOTARIZE=false
    fi
fi
if [[ "$APPLE_SIGNING_IDENTITY" == "-" ]]; then
    export ND_NOTARIZE=false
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
