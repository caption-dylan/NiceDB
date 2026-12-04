#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'USAGE'
Usage: bash scripts/authorize-macos-keychain.sh [--dry-run|--apply] [--app PATH]
  --dry-run   Inspect only (default).
  --apply     Update read ACLs and append current CDHash to matching partitions.
  --app PATH  Installed NiceDB.app (default /Applications/NiceDB.app).
Set APPLE_SIGNING_IDENTITY to the 40-digit certificate hash if using a
certificate other than NiceDB Local Signing. Password input is interactive only.
USAGE
}
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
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

# Refuse ambiguous multi-architecture hashes instead of guessing a partition.
cdhash="$(/usr/bin/codesign -dv --verbose=4 "$app" 2>&1 | awk -F= '/^CDHash=/{print $2}')" ||
    die 'Cannot read application CDHash.'
[[ "$cdhash" =~ ^[[:xdigit:]]{40}$ ]] || die 'Expected a single application CDHash.'
python="$(/usr/bin/xcrun --find python3)" || die 'Python 3 from Xcode Command Line Tools is required.'
[[ -x "$python" ]] || die 'Python 3 not available.'
/usr/bin/xcrun --find clang >/dev/null || die 'Install Xcode Command Line Tools.'
cat > "$tmp/authorize.m" <<'OBJC'
#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <dlfcn.h>
#import <string.h>
#import <stdlib.h>
#import <unistd.h>

// Explicit user-supplied login Keychain credentials, never argv or environment.
typedef OSStatus (*SetAccessWithPassword)(SecKeychainItemRef, SecAccessRef, UInt32, const void *);
static SetAccessWithPassword setAccessWithPassword;
static unsigned char loginPassword[4096];
static size_t loginPasswordLength;
// Volatile byte stores prevent dead-store elimination without relying on
// explicit_bzero, which is not declared by all macOS SDKs.
static void clearLoginPassword(void) {
    volatile unsigned char *bytes = loginPassword;
    for (size_t i = 0; i < sizeof(loginPassword); ++i) bytes[i] = 0;
    loginPasswordLength = 0;
}

// Private, deprecated Security SPI; resolve at runtime and fail closed if absent.
// Apple's SecTrustedApplicationCopyData implementation returns the path, not
// the stored code requirement. Equal paths are not proof of code identity.
typedef OSStatus (*ValidateTrustedApp)(SecTrustedApplicationRef, const char *);
static ValidateTrustedApp validateTrustedApp;

// File-based login keychain only. No secret data is requested or written.
static void report(const char *stage, OSStatus status) {
    fprintf(stderr, "%s: OSStatus %d\n", stage, (int)status);
}

// 0 = already trusted, 1 = pending/updated, -1 = error, -2 = unsupported.
static int authorize(SecKeychainItemRef item, SecTrustedApplicationRef target, const char *appPath, BOOL apply) {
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
            [decryptACLs addObject:entry];
        }
    }
    if (decryptACLs.count != 1) {
        fprintf(stderr, "Expected exactly one decrypt ACL; skipped.\n");
        return -2;
    }
    SecACLRef acl = (__bridge SecACLRef)decryptACLs[0];
    NSArray *tags = CFBridgingRelease(SecACLCopyAuthorizations(acl));
    if (!tags || ![tags containsObject:(__bridge id)kSecACLAuthorizationDecrypt]) {
        fprintf(stderr, "Cannot inspect decrypt authorization tags.\n");
        return -1;
    }
    // Never alter an owner or wildcard ACL. Keep other operations intact.
    if ([tags containsObject:(__bridge id)kSecACLAuthorizationChangeACL] ||
        [tags containsObject:(__bridge id)kSecACLAuthorizationAny]) {
        fprintf(stderr, "Owner or wildcard decrypt ACL; skipped.\n");
        return -2;
    }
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
        return -2;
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
            return -2;
        }
        CFDataRef rawData = NULL;
        status = SecTrustedApplicationCopyData((__bridge SecTrustedApplicationRef)entry, &rawData);
        NSData *data = CFBridgingRelease(rawData);
        if (status != errSecSuccess || !data) {
            report("Inspect existing trusted app", status);
            return -1;
        }
        if ([data isEqualToData:targetData]) {
            // Validate the stored requirement against the verified current app.
            // A stale grant at the same path must not count as already listed.
            if (validateTrustedApp((__bridge SecTrustedApplicationRef)entry, appPath) == errSecSuccess)
                return 0;
            puts("Stale trusted application identity at the same path.");
        }
    }
    BOOL mixed = tags.count > 1;
    if (!apply) {
        if (mixed) puts("Mixed-operation ACL: eligible for decrypt-only split.");
        return 1;
    }

    // Preserve existing apps, prompt flags, description and every other ACL.
    NSArray *updated = [apps arrayByAddingObject:(__bridge id)target];
    if (mixed) {
        NSMutableArray *remaining = [tags mutableCopy];
        [remaining removeObject:(__bridge id)kSecACLAuthorizationDecrypt];
        if (remaining.count == 0) {
            fprintf(stderr, "Unexpected mixed authorization tags; skipped.\n");
            return -2;
        }

        // Build the split in the detached access object, then persist once.
        // A newly created ACL initially applies to all operations, so never
        // persist until it is narrowed to decrypt and the original is narrowed
        // to its remaining operations. Do not modify the original app list.
        SecACLRef newACL = NULL;
        status = SecACLCreateWithSimpleContents((__bridge SecAccessRef)access,
                    (__bridge CFArrayRef)updated, (__bridge CFStringRef)description,
                    prompt, &newACL);
        if (status != errSecSuccess || !newACL) {
            if (newACL) CFRelease(newACL);
            report("Create decrypt-only ACL", status);
            return -1;
        }
        NSArray *decryptOnly = @[(__bridge id)kSecACLAuthorizationDecrypt];
        status = SecACLUpdateAuthorizations(newACL, (__bridge CFArrayRef)decryptOnly);
        if (status == errSecSuccess)
            status = SecACLUpdateAuthorizations(acl, (__bridge CFArrayRef)remaining);
        CFRelease(newACL);
        if (status != errSecSuccess) {
            report("Split decrypt ACL (not saved)", status);
            return -1;
        }
    } else {
        status = SecACLSetContents(acl, (__bridge CFArrayRef)updated,
                                   (__bridge CFStringRef)description, prompt);
    }
    if (status == errSecSuccess)
        status = setAccessWithPassword(item, (__bridge SecAccessRef)access,
                                       (UInt32)loginPasswordLength, loginPassword);
    if (status != errSecSuccess) {
        report("Save decrypt ACL", status);
        return -1;
    }
    if (mixed) puts("Updated mixed-operation ACL with decrypt-only split.");
    // Read back the persisted grant; successful API return alone is not proof.
    if (authorize(item, target, appPath, NO) != 0) {
        fprintf(stderr, "Persisted decrypt ACL does not validate the current app; stopped.\n");
        return -1;
    }
    puts("Persisted trusted application identity verified.");
    return 1;
}

// Read only the account attribute and the partition ACL description.
static BOOL readPartition(SecKeychainItemRef item, NSMutableDictionary *records) {
    SecKeychainAttribute attribute = { kSecAccountItemAttr, 0, NULL };
    SecKeychainAttributeList attributes = { 1, &attribute };
    OSStatus status = SecKeychainItemCopyContent(item, NULL, &attributes, NULL, NULL);
    if (status != errSecSuccess) { report("Read account metadata", status); return NO; }
    NSString *account = [[NSString alloc] initWithBytes:attribute.data
        length:attribute.length encoding:NSUTF8StringEncoding];
    SecKeychainItemFreeContent(&attributes, NULL);
    if (!account.length || records[account]) {
        fprintf(stderr, "Missing or duplicate NiceDB account.\n");
        return NO;
    }

    SecAccessRef rawAccess = NULL;
    status = SecKeychainItemCopyAccess(item, &rawAccess);
    if (status != errSecSuccess || !rawAccess) {
        report("Read partition access", status); return NO;
    }
    id access = CFBridgingRelease(rawAccess);
    CFArrayRef rawACLs = NULL;
    status = SecAccessCopyACLList((__bridge SecAccessRef)access, &rawACLs);
    if (status != errSecSuccess || !rawACLs) {
        report("Read partition ACL list", status); return NO;
    }
    NSArray *acls = CFBridgingRelease(rawACLs);
    NSString *partition = nil;
    for (id entry in acls) {
        SecACLRef acl = (__bridge SecACLRef)entry;
        NSArray *tags = CFBridgingRelease(SecACLCopyAuthorizations(acl));
        if (!tags) { fprintf(stderr, "Unable to read authorization tags.\n"); return NO; }
        if (![tags containsObject:(__bridge id)kSecACLAuthorizationPartitionID]) continue;
        if (tags.count != 1 || partition) {
            fprintf(stderr, "Ambiguous partition ACL.\n"); return NO;
        }
        CFArrayRef rawApps = NULL;
        CFStringRef rawDescription = NULL;
        SecKeychainPromptSelector prompt = 0;
        status = SecACLCopyContents(acl, &rawApps, &rawDescription, &prompt);
        if (rawApps) CFRelease(rawApps);
        partition = CFBridgingRelease(rawDescription);
        if (status != errSecSuccess || !partition.length) {
            report("Read partition description", status); return NO;
        }
    }
    if (!partition) { fprintf(stderr, "Missing partition ACL.\n"); return NO; }
    records[account] = partition;
    return YES;
}

static int snapshot(NSArray *items) {
    NSMutableDictionary *records = [NSMutableDictionary dictionary];
    NSUInteger index = 0;
    for (id entry in items) {
        fprintf(stderr, "\rReading NiceDB partition metadata: %lu/%lu",
            (unsigned long)++index, (unsigned long)items.count);
        fflush(stderr);
        if (CFGetTypeID((__bridge CFTypeRef)entry) != SecKeychainItemGetTypeID() ||
            !readPartition((__bridge SecKeychainItemRef)entry, records)) {
            fprintf(stderr, "\nPartition metadata scan failed at item %lu.\n", (unsigned long)index);
            return 1;
        }
    }
    if (items.count) fputc('\n', stderr);
    NSData *json = [NSJSONSerialization dataWithJSONObject:records options:0 error:NULL];
    if (!json) { fprintf(stderr, "Cannot serialize partition metadata.\n"); return 1; }
    fwrite(json.bytes, 1, json.length, stdout);
    return ferror(stdout) ? 1 : 0;
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc != 3) return 2;
        BOOL apply = strcmp(argv[1], "--apply") == 0;
        BOOL inspect = strcmp(argv[1], "--snapshot") == 0;
        BOOL verify = strcmp(argv[1], "--verify-acl") == 0;
        BOOL statusOnly = strcmp(argv[1], "--status") == 0;
        BOOL unlock = strcmp(argv[1], "--unlock") == 0;
        if (!apply && !inspect && !verify && !statusOnly && !unlock &&
            strcmp(argv[1], "--dry-run") != 0) return 2;
        // Do not fall back to per-item dialogs in any mode.
        OSStatus interaction = SecKeychainSetUserInteractionAllowed(false);
        if (interaction != errSecSuccess) { report("Disable Keychain interaction", interaction); return 1; }
        if (apply) {
            setAccessWithPassword = (SetAccessWithPassword)dlsym(RTLD_DEFAULT, "SecKeychainItemSetAccessWithPassword");
            if (!setAccessWithPassword) {
                fprintf(stderr, "Password-based ACL API unavailable; stopped without changing ACLs.\n");
                return 1;
            }
        }
        if (apply || unlock) {
            if (isatty(STDIN_FILENO) || atexit(clearLoginPassword) != 0) {
                fprintf(stderr, "Expected private password input pipe.\n"); return 1;
            }
            loginPasswordLength = fread(loginPassword, 1, sizeof(loginPassword), stdin);
            if (ferror(stdin) || !feof(stdin) || loginPasswordLength == 0 ||
                memchr(loginPassword, 0, loginPasswordLength)) {
                fprintf(stderr, "Invalid password input.\n"); return 1;
            }
        }
        NSString *login = [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Keychains/login.keychain-db"];
        SecKeychainRef rawKeychain = NULL;
        OSStatus status = SecKeychainOpen(login.fileSystemRepresentation, &rawKeychain);
        if (status != errSecSuccess || !rawKeychain) { report("Open login keychain", status); return 1; }
        id keychain = CFBridgingRelease(rawKeychain);
        SecKeychainStatus state = 0;
        status = SecKeychainGetStatus((__bridge SecKeychainRef)keychain, &state);
        if (status != errSecSuccess) {
            report("Query login Keychain status", status);
            return 1;
        }
        if (unlock) {
            if (!(state & kSecUnlockStateStatus)) {
                status = SecKeychainUnlock((__bridge SecKeychainRef)keychain,
                    (UInt32)loginPasswordLength, loginPassword, true);
                if (status != errSecSuccess) { report("Unlock login Keychain", status); return 1; }
                state = 0;
                status = SecKeychainGetStatus((__bridge SecKeychainRef)keychain, &state);
                if (status != errSecSuccess) { report("Verify unlock status", status); return 1; }
                if (!(state & kSecUnlockStateStatus)) {
                    fprintf(stderr, "Login Keychain remains locked.\n"); return 1;
                }
            }
            puts("Login Keychain unlocked.");
            return 0;
        }
        if (!(state & kSecUnlockStateStatus)) {
            fprintf(stderr, "Login Keychain is locked. Run --apply to unlock interactively, or unlock manually before preview.\n");
            return 4;
        }
        if (statusOnly) return 0;
        if (!inspect) {
            validateTrustedApp = (ValidateTrustedApp)dlsym(RTLD_DEFAULT, "SecTrustedApplicationValidateWithPath");
            if (!validateTrustedApp) {
                fprintf(stderr, "Native trusted-app validation API unavailable; refusing to infer trust from paths.\n");
                return 1;
            }
        }
        SecTrustedApplicationRef rawTarget = NULL;
        status = SecTrustedApplicationCreateFromPath(argv[2], &rawTarget);
        if (status != errSecSuccess || !rawTarget) { report("Create trusted app", status); return 1; }
        id target = CFBridgingRelease(rawTarget);
        if (!inspect && validateTrustedApp((__bridge SecTrustedApplicationRef)target, argv[2]) != errSecSuccess) {
            fprintf(stderr, "New trusted-app identity does not validate the current app.\n");
            return 1;
        }
        NSDictionary *query = @{
            (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
            (__bridge id)kSecAttrService: @"app.nicedb.desktop",
            (__bridge id)kSecMatchSearchList: @[keychain],
            (__bridge id)kSecMatchLimit: (__bridge id)kSecMatchLimitAll,
            (__bridge id)kSecReturnRef: @YES
        };
        CFTypeRef rawItems = NULL;
        status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &rawItems);
        if (status == errSecItemNotFound) { if (inspect) return snapshot(@[]); puts("No matching login-keychain items."); return 0; }
        if (status != errSecSuccess || !rawItems) { report("Find NiceDB items", status); return 1; }
        id result = CFBridgingRelease(rawItems);
        if (![result isKindOfClass:[NSArray class]]) { fprintf(stderr, "Unexpected query result.\n"); return 1; }
        NSArray *items = result;
        if (inspect) return snapshot(items);
        NSUInteger existing = 0, changed = 0, failed = 0, skipped = 0, processed = 0;
        printf("Matching items: %lu\n", (unsigned long)items.count);
        for (id entry in items) {
            processed++;
            printf("Item %lu/%lu\n", (unsigned long)processed, (unsigned long)items.count);
            fflush(stdout);
            int outcome = -1;
            if (CFGetTypeID((__bridge CFTypeRef)entry) == SecKeychainItemGetTypeID())
                outcome = authorize((__bridge SecKeychainItemRef)entry, (__bridge SecTrustedApplicationRef)target, argv[2], apply);
            if (outcome == 0) existing++;
            else if (outcome == 1) changed++;
            else if (outcome == -2) skipped++;
            else {
                failed++;
                // Do not continue prompting after a rejected/failed write.
                if (apply) break;
            }
        }
        printf("Already listed: %lu; %s: %lu; skipped: %lu; failed: %lu; unprocessed: %lu\n",
               (unsigned long)existing, apply ? "Updated" : "Pending",
               (unsigned long)changed, (unsigned long)skipped, (unsigned long)failed,
               (unsigned long)(items.count - processed));
        if (verify && changed) {
            fprintf(stderr, "Final ACL verification failed: %lu items still require authorization.\n", (unsigned long)changed);
        }
        if (failed || skipped) return 1;
        return verify && changed ? 3 : 0;
    }
}
OBJC
/usr/bin/xcrun clang -fobjc-arc -Wall -Wextra -Wno-deprecated-declarations \
    -framework Foundation -framework Security "$tmp/authorize.m" -o "$tmp/authorize"
printf 'App: %s\nCertificate: %s\nCDHash: %s\nMode: %s\n' "$app" "$identity" "$cdhash" "$mode"
if [[ "$mode" == --apply ]]; then
    [[ -t 0 ]] || die '--apply requires an interactive terminal.'
    printf 'Only NiceDB read ACLs and partition lists will change. Enter your login Keychain password once when prompted.\n'
    read -r -p 'Type YES to proceed: ' answer
    [[ "$answer" == YES ]] || die 'Cancelled.'
    /usr/bin/codesign --verify --strict "$app" || die 'App changed since verification.'
fi
if [[ "$mode" == --dry-run ]]; then
    "$python" -I "$ROOT/scripts/macos-keychain-partitions.py" --dry-run "$app" "$cdhash" "$tmp/authorize"
    "$tmp/authorize" --dry-run "$app"
else
    "$python" -I "$ROOT/scripts/macos-keychain-partitions.py" --apply "$app" "$cdhash" "$tmp/authorize"
    printf '\nVerifying persisted trusted application identities after partition updates...\n'
    "$tmp/authorize" --verify-acl "$app"
    printf 'ACL and partition metadata verified. Test actual NiceDB access.\n'
fi
