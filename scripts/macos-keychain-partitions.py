"""NiceDB-only partition repair. Never request Keychain secret data."""
import getpass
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


def parse_dump(raw):
    """Fail closed on ambiguous records. Never print account names or metadata."""
    records = {}
    for block in re.split(r"(?m)^keychain:.*$", raw)[1:]:
        if not re.search(r'(?m)^\s*"svce"<blob>="app\.nicedb\.desktop"\s*$', block):
            continue
        if not re.search(r'(?m)^class:\s*"genp"\s*$', block):
            raise ValueError("Unexpected class for NiceDB service")
        accounts = re.findall(r'(?m)^\s*"acct"<blob>=(.*)$', block)
        if len(accounts) != 1:
            raise ValueError("Missing or ambiguous account")
        value = accounts[0].strip()
        if re.fullmatch(r'0x[0-9a-fA-F]+(?:\s+".*")?', value):
            account = bytes.fromhex(value.split()[0][2:]).decode("utf-8")
        elif re.fullmatch(r'"[^"\\]*"', value):
            account = value[1:-1]
        else:
            raise ValueError("Unsupported account encoding")
        if not account or any(ord(c) < 32 or ord(c) == 127 for c in account):
            raise ValueError("Invalid account")
        if account in records:
            raise ValueError("Duplicate account; refusing ambiguous update")
        lines = block.splitlines()
        indices = [i for i, line in enumerate(lines)
                   if re.fullmatch(r"\s*authorizations \(1\): partition_id\s*", line)]
        if len(indices) != 1:
            raise ValueError("Expected exactly one partition ACL per NiceDB item")
        # The native dump can put a password flag between authorization and description.
        tail = []
        for line in lines[indices[0]+1:]:
            if re.search(r"\bauthorizations \(", line) or re.match(r"\s*entry \d+", line):
                break
            match = re.fullmatch(r"\s*description:\s*(.*?)\s*", line)
            if match:
                tail.append(match.group(1))
                break
        if len(tail) != 1:
            raise ValueError("Missing partition description")
        parts = tuple(p.strip() for p in tail[0].split(","))
        if not parts or not all(PARTITION.fullmatch(p) for p in parts):
            raise ValueError("Unsupported partition list; no changes made to this item")
        records[account] = parts
    return records


def snapshot():
    result = subprocess.run([SECURITY, "dump-keychain", "-a", KEYCHAIN],
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            check=True, encoding="utf-8", errors="strict", timeout=60)
    return parse_dump(result.stdout)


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
    subprocess.run([SECURITY, "-i"], input=command.encode("utf-8"),
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                   check=True, timeout=60)


def current_hash(app):
    subprocess.run(["/usr/bin/codesign", "--verify", "--strict", app],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    r = subprocess.run(["/usr/bin/codesign", "-dv", "--verbose=4", app],
                       capture_output=True, check=True, text=True)
    hashes = re.findall(r"(?m)^CDHash=([0-9a-fA-F]{40})$", r.stderr)
    if len(hashes) != 1:
        raise ValueError("Cannot determine current app CDHash")
    return hashes[0].lower()


def main():
    mode, app, cdhash = sys.argv[1:]
    if mode not in ("--dry-run", "--apply") or not HASH.fullmatch(cdhash):
        raise ValueError("Invalid arguments")
    target = "cdhash:" + cdhash.lower()
    if current_hash(app) != cdhash.lower():
        raise ValueError("Application changed since signature verification")
    before = snapshot()
    pending = [a for a, parts in before.items() if target not in
               (p.lower() if p.startswith("cdhash:") else p for p in parts)]
    print(f"Partition items: {len(before)}; matched: {len(before)-len(pending)}; pending: {len(pending)}", flush=True)
    if mode == "--dry-run" or not pending:
        return 0
    if not sys.stdin.isatty() or not sys.stderr.isatty():
        raise ValueError("Apply requires an interactive terminal")
    # Disable core dumps for this process and its children; fail before reading
    # the password if this cannot be set. Never fall back to echoed input.
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with warnings.catch_warnings():
        warnings.simplefilter("error", getpass.GetPassWarning)
        password = getpass.getpass("Login Keychain password (hidden): ")
    if not password:
        raise ValueError("Empty password; cancelled")
    updated = 0
    try:
        quote(password)
        for account in pending:
            if current_hash(app) != cdhash.lower():
                raise ValueError("Application changed during authorization")
            latest = snapshot()
            if latest != before:
                raise ValueError("Keychain records changed concurrently; re-run preview")
            desired = tuple(dict.fromkeys(before[account] + (target,)))
            update(account, desired, password)
            after = snapshot()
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
    final = snapshot()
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
