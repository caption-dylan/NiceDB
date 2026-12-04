"""NiceDB-only partition repair. Never request Keychain secret data."""
import getpass
import json
import plistlib
import os
import re
import resource
import subprocess
import sys
import warnings

SECURITY = "/usr/bin/security"
SERVICE = "app.nicedb.desktop"
KEYCHAIN = os.path.expanduser("~/Library/Keychains/login.keychain-db")
PARTITION = re.compile(r"(?:cdhash:[0-9a-fA-F]{40}|teamid:[A-Za-z0-9]*|apple:|apple-tool:|codesign:)")
HASH = re.compile(r"[0-9a-fA-F]{40}")


def decode_snapshot(raw):
    """Decode the native partition ACL description (hex-encoded plist)."""
    source = json.loads(raw)
    if not isinstance(source, dict):
        raise ValueError("Unexpected native metadata")
    records = {}
    for account, description in source.items():
        if not account or any(ord(c) < 32 or ord(c) == 127 for c in account):
            raise ValueError("Invalid account")
        if not isinstance(description, str) or not re.fullmatch(r"[0-9a-fA-F]+", description):
            raise ValueError("Unsupported partition description encoding")
        try:
            plist = plistlib.loads(bytes.fromhex(description))
        except (ValueError, plistlib.InvalidFileException, OverflowError):
            raise ValueError("Invalid partition property list") from None
        if not isinstance(plist, dict) or set(plist) != {"Partitions"}:
            raise ValueError("Unexpected partition property list structure")
        parts = plist["Partitions"]
        if not isinstance(parts, list) or not parts or not all(
                isinstance(p, str) and PARTITION.fullmatch(p) for p in parts):
            raise ValueError("Unsupported partition list; no changes made to this item")
        records[account] = tuple(parts)
    return records


def snapshot(helper, app):
    # Native helper limits queries to the exact NiceDB service and disables UI.
    try:
        result = subprocess.run([helper, "--snapshot", app],
                                stdout=subprocess.PIPE, stdin=subprocess.DEVNULL,
                                check=True, encoding="utf-8", errors="strict", timeout=120)
    except subprocess.TimeoutExpired:
        raise ValueError("NiceDB-only metadata scan timed out after 120s; check the last item shown and unlock login Keychain") from None
    except subprocess.CalledProcessError as exc:
        if exc.returncode == 4:
            raise ValueError("Login Keychain locked during metadata scan; retry --apply or unlock before preview") from None
        raise ValueError("Native NiceDB metadata scan failed; see the preceding diagnostic") from None
    return decode_snapshot(result.stdout)


def quote(value):
    # Apple security's interactive split_line parser accepts double quotes
    # and backslash escapes. Reject line breaks and control characters.
    if any(ord(c) < 32 or ord(c) == 127 for c in value):
        raise ValueError("Control characters cannot be sent to security interactive mode")
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def update(account, partitions, password):
    args = ["set-generic-password-partition-list", "-s", SERVICE, "-a", account,
            "-S", ",".join(partitions), "-k", password, KEYCHAIN]
    command = " ".join(quote(a) for a in args) + "\n"
    if len(command.encode("utf-8")) >= 4096:
        raise ValueError("Command exceeds native interactive input limit")
    # No shell, argv secret, env secret, terminal echo, or output logging.
    # security -i may return success even when a subcommand fails: the caller
    # independently checks the full resulting partition list.
    try:
        subprocess.run([SECURITY, "-i"], input=command.encode("utf-8"),
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       check=True, timeout=60)
    except subprocess.TimeoutExpired:
        raise ValueError("Native partition write timed out after 60s; no further writes attempted; re-run preview") from None


def current_hash(app):
    subprocess.run(["/usr/bin/codesign", "--verify", "--strict", app],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    r = subprocess.run(["/usr/bin/codesign", "-dv", "--verbose=4", app],
                       capture_output=True, check=True, text=True)
    hashes = re.findall(r"(?m)^CDHash=([0-9a-fA-F]{40})$", r.stderr)
    if len(hashes) != 1:
        raise ValueError("Cannot determine current app CDHash")
    return hashes[0].lower()


def read_password():
    if not sys.stdin.isatty() or not sys.stderr.isatty():
        raise ValueError("Apply requires an interactive terminal")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with warnings.catch_warnings():
        warnings.simplefilter("error", getpass.GetPassWarning)
        password = getpass.getpass("Login Keychain password (hidden): ")
    if not password:
        raise ValueError("Empty password; cancelled")
    encoded = password.encode("utf-8")
    if len(encoded) >= 4096 or b"\x00" in encoded:
        raise ValueError("Unsupported password length or encoding")
    return password


def prepare_keychain(helper, app, mode):
    status = subprocess.run([helper, "--status", app], stdin=subprocess.DEVNULL,
                            timeout=120)
    if status.returncode == 0:
        return None
    if status.returncode != 4:
        raise ValueError("Login Keychain status query failed; see native OSStatus above")
    if mode != "--apply":
        raise ValueError("Login Keychain is locked; unlock manually for read-only preview")
    password = read_password()
    try:
        subprocess.run([helper, "--unlock", app], input=password.encode("utf-8"),
                       check=True, timeout=60)
    except subprocess.TimeoutExpired:
        raise ValueError("Login Keychain unlock timed out") from None
    except subprocess.CalledProcessError:
        raise ValueError("Login Keychain unlock failed; check the password and OSStatus above") from None
    return password


def main():
    mode, app, cdhash, helper = sys.argv[1:]
    if mode not in ("--dry-run", "--apply") or not HASH.fullmatch(cdhash):
        raise ValueError("Invalid arguments")
    target = "cdhash:" + cdhash.lower()
    if current_hash(app) != cdhash.lower():
        raise ValueError("Application changed since signature verification")
    password = prepare_keychain(helper, app, mode)
    before = snapshot(helper, app)
    pending = [a for a, parts in before.items() if target not in
               (p.lower() if p.startswith("cdhash:") else p for p in parts)]
    print(f"Partition items: {len(before)}; matched: {len(before)-len(pending)}; pending: {len(pending)}", flush=True)
    if mode == "--dry-run":
        return 0
    # Code 3 means only stale grants, not a native failure.
    acl = subprocess.run([helper, "--verify-acl", app], stdin=subprocess.DEVNULL,
                         timeout=120)
    if acl.returncode not in (0, 3):
        raise ValueError("ACL preflight failed; no writes attempted")
    if acl.returncode == 0 and not pending:
        print("ACL and partition metadata already match; no further authorization required.")
        return 0
    if password is None:
        password = read_password()
    updated = 0
    try:
        # Validate input before any write. Only the existing partition CLI
        # path requires interactive-command quoting.
        password_bytes = password.encode("utf-8")
        if len(password_bytes) >= 4096 or b"\x00" in password_bytes:
            raise ValueError("Unsupported password length or encoding")
        if pending:
            quote(password)
        if current_hash(app) != cdhash.lower():
            raise ValueError("Application changed during authorization")
        if acl.returncode == 3:
            print("Updating stale ACL identities with authenticated native writes...", flush=True)
            try:
                subprocess.run([helper, "--apply", app], input=password_bytes,
                               check=True, timeout=300)
            except subprocess.TimeoutExpired:
                raise ValueError("ACL write timed out; re-run preview before retrying") from None
            except subprocess.CalledProcessError:
                raise ValueError("ACL write failed; see OSStatus above; no further updates attempted") from None
            finally:
                del password_bytes
            after_acl = snapshot(helper, app)
            if set(after_acl) != set(before) or any(
                    set(after_acl[a]) != set(before[a]) for a in before):
                raise ValueError("ACL phase changed partition metadata unexpectedly; re-run preview")
            before = after_acl
        else:
            del password_bytes
        for account in pending:
            if current_hash(app) != cdhash.lower():
                raise ValueError("Application changed during authorization")
            latest = snapshot(helper, app)
            if latest != before:
                raise ValueError("Keychain records changed concurrently; re-run preview")
            desired = tuple(dict.fromkeys(before[account] + (target,)))
            update(account, desired, password)
            after = snapshot(helper, app)
            expected = dict(before)
            expected[account] = desired
            if set(after) != set(expected) or any(
                    set(after[a]) != set(expected[a]) for a in expected):
                raise ValueError("Partition verification failed; stopped. Check password and re-run preview")
            before = after
            updated += 1
            print(f"Partition update {updated}/{len(pending)}: verified", flush=True)
    finally:
        del password  # No promise of secure erasure of interpreter memory.
        print(f"Partition updates verified: {updated}; remaining: {len(pending)-updated}", flush=True)
    final = snapshot(helper, app)
    if set(final) != set(before) or any(set(final[a]) != set(before[a]) for a in before):
        raise ValueError("Final verification failed")
    print("All matching partition lists contain the current CDHash. Test actual NiceDB access.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, UnicodeError, OSError, subprocess.SubprocessError, getpass.GetPassWarning) as exc:
        # Do not print subprocess exceptions (could contain sensitive input).
        print("Partition repair failed: " + (str(exc) if isinstance(exc, ValueError) and not isinstance(exc, UnicodeError) else type(exc).__name__), file=sys.stderr)
        sys.exit(1)
