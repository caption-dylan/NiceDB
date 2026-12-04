#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'USAGE'
Usage: bash scripts/authorize-macos-keychain.sh [--dry-run|--apply] [--app PATH]
  --dry-run   Inspect only (default).
  --apply     Add the verified NiceDB app to matching password read ACLs.
  --app PATH  Installed NiceDB.app (default /Applications/NiceDB.app).
Set APPLE_SIGNING_IDENTITY to the 40-digit certificate hash if using a
certificate other than NiceDB Local Signing. No passwords are accepted.
USAGE
}
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
mode=--dry-run
app=/Applications/NiceDB.app
while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run|--apply) mode="$1"; shift ;;
        --app) [[ $# -ge 2 ]] || die '--app requires a path'; app="$2"; shift 2 ;;
        --help|-h) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done
[[ "$(uname -s)" == Darwin ]] || die 'This script requires macOS.'
[[ "$(id -u)" != 0 ]] || die 'Run as the logged-in user, not root.'
[[ -d "$app" ]] || die 'Install the signed NiceDB.app first.'
app="$(cd "$app" && pwd -P)"
[[ "$app" == *.app ]] || die 'Expected a macOS app bundle.'
/usr/bin/codesign --verify --strict "$app" || die 'Invalid application signature.'
/usr/bin/codesign --verify --strict -R='identifier "app.nicedb.desktop"' "$app" ||
    die 'Unexpected signed bundle identifier.'
identities="$(/usr/bin/security find-identity -v -p codesigning)" ||
    die 'Cannot enumerate valid signing identities.'
identity="${APPLE_SIGNING_IDENTITY:-}"
if [[ -z "$identity" ]]; then
    identity="$(printf '%s\n' "$identities" |
        awk '$2 ~ /^[[:xdigit:]]+$/ && length($2) == 40 && $0 ~ /"NiceDB Local Signing"[[:space:]]*$/ {print $2}')"
fi
[[ "$identity" =~ ^[[:xdigit:]]{40}$ ]] ||
    die 'Use one valid persistent certificate; set APPLE_SIGNING_IDENTITY to its 40-digit hash.'
identity="$(printf '%s' "$identity" | tr '[:lower:]' '[:upper:]')"
printf '%s\n' "$identities" | awk -v hash="$identity" 'toupper($2) == hash {found=1} END {exit !found}' ||
    die 'The selected signing identity is not valid locally.'

umask 077
tmp="$(mktemp -d "${TMPDIR:-/tmp}/nicedb-keychain.XXXXXXXX")"
trap 'rm -rf -- "$tmp"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
# Extract only the public leaf certificate, never a key or password.
(cd "$tmp"; /usr/bin/codesign -d --extract-certificates "$app") ||
    die 'Cannot extract application signing certificate.'
[[ -f "$tmp/codesign0" ]] || die 'Ad-hoc signatures are not accepted.'
actual="$(/usr/bin/openssl dgst -sha1 "$tmp/codesign0" | awk '{print toupper($NF)}')"
[[ "$actual" == "$identity" ]] || die 'Installed app is not signed by the selected certificate.'

/usr/bin/xcrun --find clang >/dev/null || die 'Install Xcode Command Line Tools.'
cat > "$tmp/authorize.m" <<'OBJC'
#import <Foundation/Foundation.h>
#import <Security/Security.h>

// File-based login keychain only. No secret data is requested or written.
static void report(const char *stage, OSStatus status) {
    fprintf(stderr, "%s: OSStatus %d\n", stage, (int)status);
}

// 0 = already trusted, 1 = pending/updated, -1 = unsupported or failed.
static int authorize(SecKeychainItemRef item, SecTrustedApplicationRef target, BOOL apply) {
    SecAccessRef rawAccess = NULL;
    OSStatus status = SecKeychainItemCopyAccess(item, &rawAccess);
    if (status != errSecSuccess || !rawAccess) {
        report("Copy access", status);
        return -1;
    }
    id access = CFBridgingRelease(rawAccess);
    CFArrayRef rawACLs = NULL;
    status = SecAccessCopyACLList((__bridge SecAccessRef)access, &rawACLs);
    if (status != errSecSuccess || !rawACLs) {
        report("Copy ACL list", status);
        return -1;
    }
    NSArray *acls = CFBridgingRelease(rawACLs);
    NSMutableArray *decryptACLs = [NSMutableArray array];
    for (id entry in acls) {
        NSArray *tags = CFBridgingRelease(SecACLCopyAuthorizations((__bridge SecACLRef)entry));
        if ([tags containsObject:(__bridge id)kSecACLAuthorizationDecrypt]) {
            // Never widen permissions on a mixed-operation ACL.
            if (tags.count != 1) {
                fprintf(stderr, "Mixed-operation decrypt ACL; skipped.\n");
                return -1;
            }
            [decryptACLs addObject:entry];
        }
    }
    if (decryptACLs.count != 1) {
        fprintf(stderr, "Expected exactly one decrypt ACL; skipped.\n");
        return -1;
    }
    SecACLRef acl = (__bridge SecACLRef)decryptACLs[0];
    CFArrayRef rawApps = NULL;
    CFStringRef rawDescription = NULL;
    SecKeychainPromptSelector prompt = 0;
    status = SecACLCopyContents(acl, &rawApps, &rawDescription, &prompt);
    NSArray *apps = CFBridgingRelease(rawApps);
    NSString *description = CFBridgingRelease(rawDescription);
    if (status != errSecSuccess || !description) {
        report("Copy decrypt ACL", status);
        return -1;
    }
    // NULL means unrestricted, not an empty trusted-app list. Do not alter it.
    if (!apps) {
        fprintf(stderr, "Unrestricted existing ACL; left unchanged.\n");
        return -1;
    }
    CFDataRef rawTargetData = NULL;
    status = SecTrustedApplicationCopyData(target, &rawTargetData);
    NSData *targetData = CFBridgingRelease(rawTargetData);
    if (status != errSecSuccess || !targetData) {
        report("Copy trusted app identity", status);
        return -1;
    }
    for (id entry in apps) {
        if (CFGetTypeID((__bridge CFTypeRef)entry) != SecTrustedApplicationGetTypeID()) {
            fprintf(stderr, "Unsupported trusted app entry; skipped.\n");
            return -1;
        }
        CFDataRef rawData = NULL;
        status = SecTrustedApplicationCopyData((__bridge SecTrustedApplicationRef)entry, &rawData);
        NSData *data = CFBridgingRelease(rawData);
        if (status != errSecSuccess || !data) {
            report("Inspect existing trusted app", status);
            return -1;
        }
        if ([data isEqualToData:targetData]) return 0;
    }
    if (!apply) return 1;

    // Preserve existing apps, prompt flags, description and every other ACL.
    NSArray *updated = [apps arrayByAddingObject:(__bridge id)target];
    status = SecACLSetContents(acl, (__bridge CFArrayRef)updated,
                               (__bridge CFStringRef)description, prompt);
    if (status == errSecSuccess)
        status = SecKeychainItemSetAccess(item, (__bridge SecAccessRef)access);
    if (status != errSecSuccess) {
        report("Save decrypt ACL", status);
        return -1;
    }
    return 1;
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc != 3) return 2;
        BOOL apply = strcmp(argv[1], "--apply") == 0;
        if (!apply && strcmp(argv[1], "--dry-run") != 0) return 2;
        if (!apply) {
            OSStatus status = SecKeychainSetUserInteractionAllowed(false);
            if (status != errSecSuccess) { report("Disable interaction for preview", status); return 1; }
        }
        NSString *login = [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Keychains/login.keychain-db"];
        SecKeychainRef rawKeychain = NULL;
        OSStatus status = SecKeychainOpen(login.fileSystemRepresentation, &rawKeychain);
        if (status != errSecSuccess || !rawKeychain) { report("Open login keychain", status); return 1; }
        id keychain = CFBridgingRelease(rawKeychain);
        SecKeychainStatus state = 0;
        status = SecKeychainGetStatus((__bridge SecKeychainRef)keychain, &state);
        if (status != errSecSuccess || !(state & kSecUnlockStateStatus)) {
            fprintf(stderr, "Unlock the login keychain in Keychain Access, then retry.\n");
            return 1;
        }
        SecTrustedApplicationRef rawTarget = NULL;
        status = SecTrustedApplicationCreateFromPath(argv[2], &rawTarget);
        if (status != errSecSuccess || !rawTarget) { report("Create trusted app", status); return 1; }
        id target = CFBridgingRelease(rawTarget);
        NSDictionary *query = @{
            (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
            (__bridge id)kSecAttrService: @"app.nicedb.desktop",
            (__bridge id)kSecMatchSearchList: @[keychain],
            (__bridge id)kSecMatchLimit: (__bridge id)kSecMatchLimitAll,
            (__bridge id)kSecReturnRef: @YES
        };
        CFTypeRef rawItems = NULL;
        status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &rawItems);
        if (status == errSecItemNotFound) { puts("No matching login-keychain items."); return 0; }
        if (status != errSecSuccess || !rawItems) { report("Find NiceDB items", status); return 1; }
        id result = CFBridgingRelease(rawItems);
        if (![result isKindOfClass:[NSArray class]]) { fprintf(stderr, "Unexpected query result.\n"); return 1; }
        NSArray *items = result;
        NSUInteger existing = 0, changed = 0, failed = 0, processed = 0;
        printf("Matching items: %lu\n", (unsigned long)items.count);
        for (id entry in items) {
            processed++;
            int outcome = -1;
            if (CFGetTypeID((__bridge CFTypeRef)entry) == SecKeychainItemGetTypeID())
                outcome = authorize((__bridge SecKeychainItemRef)entry, (__bridge SecTrustedApplicationRef)target, apply);
            if (outcome == 0) existing++;
            else if (outcome == 1) changed++;
            else {
                failed++;
                // Do not continue prompting after a rejected/failed write.
                if (apply) break;
            }
        }
        printf("Already listed: %lu; %s: %lu; failed/skipped: %lu; unprocessed: %lu\n",
               (unsigned long)existing, apply ? "Updated" : "Pending",
               (unsigned long)changed, (unsigned long)failed, (unsigned long)(items.count - processed));
        return failed ? 1 : 0;
    }
}
OBJC
/usr/bin/xcrun clang -fobjc-arc -Wall -Wextra -Wno-deprecated-declarations \
    -framework Foundation -framework Security "$tmp/authorize.m" -o "$tmp/authorize"
printf 'App: %s\nCertificate: %s\nMode: %s\n' "$app" "$identity" "$mode"
if [[ "$mode" == --apply ]]; then
    [[ -t 0 ]] || die '--apply requires an interactive terminal.'
    printf 'Only NiceDB password read permissions will change. macOS may ask for approval.\n'
    read -r -p 'Type YES to proceed: ' answer
    [[ "$answer" == YES ]] || die 'Cancelled.'
    /usr/bin/codesign --verify --strict "$app" || die 'App changed since verification.'
fi
"$tmp/authorize" "$mode" "$app"
