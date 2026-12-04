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
because the binary changed. No credentials are copied to files, no ACLs or trust
settings are modified by the script, and existing credentials are not migrated.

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
The helper needs Xcode Command Line Tools (`xcode-select --install`).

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
owner and wildcard ACLs are never changed. It does not change partition
lists, ownership, trust settings or private-key permissions. It never accepts
a keychain password as a shell argument. The helper is compiled in a private
temporary directory and removed on exit.

Preview is non-mutating and disables keychain interaction in the helper.
Apply requires typing YES in an interactive terminal and may trigger native
macOS authorization for individual ACL changes; it cannot guarantee a single
password prompt. If a write is rejected or fails, the script stops and reports
remaining items; earlier successful changes are retained. Skipped items and
actual failures are counted separately, with a nonzero exit status for either.
Re-run preview
afterward. No matching items may indicate a different keychain or backend;
the script intentionally does not search other keychains. CLI access is not
granted. The existing build script remains unchanged.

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
