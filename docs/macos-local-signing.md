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

Native signing, repeated-build Keychain authorization and self-signed certificate
compatibility with the installed Tauri bundler must be validated on macOS.
The Linux execution environment cannot perform those checks.

References:
- https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements
- https://support.apple.com/guide/keychain-access/kyca8916/mac
- https://v2.tauri.app/distribute/sign/macos/
