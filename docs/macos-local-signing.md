# macOS local signing and Keychain access

NiceDB uses the operating system Keychain for database, SSH and other saved
credentials. The Keychain service and bundle identifier remain
`app.nicedb.desktop`. Each credential is a separate entry.

An ad-hoc signature (`-`) identifies a specific build. When the binary changes,
macOS can ask to authorize the new application again, including separate prompts
for separate credentials. Always Allow for a previous ad-hoc build does not
guarantee access for future builds.

## Reuse a signing identity

If you already have a suitable signing identity, list it:

```sh
security find-identity -v -p codesigning
```

Use the SHA-1 certificate identifier from the output (not a password):

```sh
APPLE_SIGNING_IDENTITY="<40-character certificate hash>" bash scripts/build-macos.sh
```

For a stable local-only identity, create a Code Signing certificate once using
Keychain Access > Certificate Assistant > Create a Certificate. Name it
`NiceDB Local Signing`, choose Self Signed Root and Code Signing, and keep the
certificate and private key in your login keychain. If needed, configure trust
for Code Signing only after verifying it is your own certificate. Do not trust
arbitrary certificates or change the trust of unrelated entries. Confirm the
identity appears in the valid list from the security command above.

The build script automatically selects that exact certificate name if it is
the only valid match. Otherwise specify an identity explicitly; ambiguous
matches are rejected. With no matching identity, the existing ad-hoc build
remains available with a warning. An explicit `APPLE_SIGNING_IDENTITY=-` also
selects ad-hoc signing.

The same identity is used in fast and full release modes. Do not regenerate the
certificate every build. A self-signed identity is for local use, not a
Developer ID signature or notarization for public distribution. For public
distribution use the appropriate Apple signing and notarization workflow.

Install and open the rebuilt NiceDB.app, preferably at the same path as before.
Review each existing Keychain item's first authorization prompt and choose
Always Allow only for the intended trusted NiceDB build. Do not delete entries
or authorize all applications. Separate entries may still require initial
authorization, and a locked keychain may still prompt. Standalone CLI binaries
also have their own signing identity; this script does not sign or authorize
those separately.

After two successive builds with the same certificate, compare:

```sh
codesign -d -r- /Applications/NiceDB.app
codesign --verify --strict /Applications/NiceDB.app
```

The designated requirement should stay compatible across builds, and a credential
previously authorized for that identity should not require authorization solely
because the binary changed, but self-signed apps without a Team ID may still
have build-specific CDHash partitions. The normal build does not modify ACLs,
trust settings or credentials. Use the opt-in authorization workflow below.

## Batch authorization for existing login-keychain credentials

After installing the persistently signed app at its usual path, quit NiceDB
and its CLI. Run the preview first:

```sh
bash scripts/authorize-macos-keychain.sh --dry-run
bash scripts/authorize-macos-keychain.sh --apply
```

For a different signing certificate, export its exact 40-digit fingerprint
as `APPLE_SIGNING_IDENTITY` (the same certificate used for the build).
For a different installation path, pass `--app "/path/to/NiceDB.app"`.
The helper needs Xcode Command Line Tools (`xcode-select --install`), including
clang and Python 3.

The script checks the signed bundle identifier and the public leaf certificate
against a valid local signing identity; ad-hoc builds are refused. It searches
only generic-password records with the exact service `app.nicedb.desktop` in
the logged-in user's file-based login keychain. It requests item references,
not password data, and appends only the verified app to a decrypt ACL.
For the common mixed-operation ACL, it separates the decrypt permission into
its own entry, retaining the previous trusted apps and prompt flags on both
entries. All remaining operations keep their original trusted apps. The split
is prepared in memory and saved only after both authorization changes succeed.
Unsupported ACLs are reported and skipped without stopping the other items;
owner and wildcard ACLs are never changed.

A path match alone is not sufficient: Apple's implementation of
`SecTrustedApplicationCopyData` returns the stored path, and old ad-hoc
ACL entries at the same path can still require an obsolete CDHash. The helper
now uses `SecTrustedApplicationValidateWithPath` to test the actual stored
requirement against the verified app. A stale same-path entry is preserved,
but no longer counts as authorization; the verified current app is appended
with the existing decrypt-only policy. Each changed ACL is read back and
validated, and all matching ACLs are checked again after partition updates.
This is a deprecated private Security SPI resolved at runtime; if unavailable,
the helper stops instead of treating equal paths as matching identities.
This validation checks the on-disk identity, not an actual password read. The V3 partition helper separately
reads only the matching records using Security Framework item references,
account attributes and partition ACL descriptions (never requests secret data).
It decodes the native hex-encoded partition property list, matches the exact
service and unique generic-password account, and
appends the verified current CDHash to each existing partition list. It retains
all existing partition IDs rather than assigning a common list. Missing or
unrecognized partition metadata stops the operation instead of guessing.
It does not change ownership, trust settings or private-key permissions.
The ACL helper is compiled in a private temporary directory and removed on exit.

Preview is non-mutating and disables keychain interaction in the helper.
Apply requires typing YES in an interactive terminal. The ACL and partition
preflight determines whether changes are needed; when necessary the coordinator
requests the login Keychain password once with hidden input. The ACL helper
uses `SecKeychainItemSetAccessWithPassword`, a deprecated private Security SPI
resolved at runtime. It receives the password via a private stdin pipe and
passes it to macOS for authorization, not to a GUI automation tool. The helper
clears its password buffer on normal exit. The partition phase reuses the same
input with Apple's `security -i` over private stdin. No password is passed in
process arguments, environment variables, shell history or files.
No subprocess output containing the command is displayed. The password exists
in process memory during the operation; secure erasure is not guaranteed.
The metadata scan disables system interaction in the read-only helper and
reports progress to stderr without account names. It has a 120-second timeout
with a stage-specific diagnostic, and never dumps the full login keychain.
If the login keychain is locked, direct `--apply` asks for the password before
metadata scanning, unlocks using `SecKeychainUnlock`, verifies the unlock, and
reuses that password for the ACL and partition phases. No lock timeout or
keychain settings are changed. `--dry-run` never unlocks automatically;
for previews (including the staged build preview), unlock manually first:

```sh
security unlock-keychain "$HOME/Library/Keychains/login.keychain-db"
```

A failed status query is reported separately with its OSStatus. If the
keychain locks again during the batch, stop and retry rather than weakening
its lock policy.
Partition writes have their own 60-second timeout; after a write timeout,
re-run preview before retrying because a write might already have completed.
Every update is checked against a fresh metadata snapshot, including preservation
of other NiceDB partitions; an unexpected result aborts the batch. The helper
checks the CDHash before each update. Quit NiceDB and its CLI before applying.
The native ACL helper disables UI in all modes and does not fall back to
per-item confirmation. If the private API is unavailable or authentication
fails, it stops rather than attempting unauthenticated writes. Native behavior
still requires macOS testing. If a write is rejected or fails, the script stops and reports
remaining items; earlier successful changes are retained. Skipped items and
actual failures are counted separately, with a nonzero exit status for either.
Re-run preview
afterward. No matching items may indicate a different keychain or backend;
the script intentionally does not search other keychains. CLI access is not
granted; existing CLI partitions are retained. Preview reports ACL and partition
counts separately. A successful metadata check does not guarantee actual secret
access: open NiceDB and test a connection without a password prompt.

## Optional authorization after packaging

```sh
bash scripts/build-macos.sh --fast --authorize
bash scripts/build-macos.sh --release --authorize
```

Without `--authorize`, the existing build-only behavior is unchanged. With it,
use an interactive terminal and a persistent signing certificate (a different
certificate must be selected by its 40-digit fingerprint). After packaging,
quit NiceDB and its CLI, type INSTALL to confirm replacement of
`/Applications/NiceDB.app`, and approve the subsequent authorization step.
The script stages and verifies the app before replacement; it does not use sudo.
The prior app is retained in a staging directory until authorization succeeds.
If installation or authorization fails, inspect the reported staging path and
retry manually. The new application is launched only on success. No database
profiles or credentials are removed. For manual installs or a different path,
run the authorization script directly with `--app`.

On a self-signed build without a Team ID, the CDHash may change on every build;
repeat this optional workflow after each update. The `--authorize` path requires
an unambiguous current architecture CDHash and a writable `/Applications`.

The Security framework's file-keychain ACL APIs are deprecated and this
helper requires native macOS validation before relying on it. Verify with
disposable NiceDB test credentials first, confirm existing authorized apps
are retained, and verify repeated builds with the same certificate. If the
helper cannot authorize an item, use Keychain Access or NiceDB's normal
Always Allow prompt rather than weakening system security.

Native signing, repeated-build Keychain authorization and self-signed certificate
compatibility with the installed Tauri bundler must be validated on macOS.
The Linux execution environment cannot perform those checks.

References:
- https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements
- https://support.apple.com/guide/keychain-access/kyca8916/mac
- https://v2.tauri.app/distribute/sign/macos/
- https://github.com/apple-oss-distributions/Security/blob/main/SecurityTool/macOS/security.c
- https://github.com/apple-oss-distributions/Security/blob/main/OSX/libsecurity_keychain/lib/SecTrustedApplication.cpp
- https://github.com/apple-oss-distributions/Security/blob/main/OSX/libsecurity_keychain/lib/SecTrustedApplicationPriv.h

- https://github.com/apple-oss-distributions/Security/blob/main/OSX/libsecurity_keychain/lib/SecKeychainItemPriv.h
