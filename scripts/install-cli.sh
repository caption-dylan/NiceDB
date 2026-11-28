#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Honour an installed Rust toolchain, otherwise use this checkout's local toolchain.
if ! command -v cargo >/dev/null 2>&1 && [[ -x "$ROOT/.cache/cargo/bin/cargo" ]]; then
  export CARGO_HOME="$ROOT/.cache/cargo"
  export RUSTUP_HOME="$ROOT/.cache/rustup"
  export PATH="$CARGO_HOME/bin:$PATH"
fi
command -v cargo >/dev/null 2>&1 || { printf 'Rust toolchain from rust-toolchain.toml is required.\n' >&2; exit 1; }
cd "$ROOT"
# Install outside the toolchain cache, including when using the checkout-local Rust.
if [[ $# -gt 1 ]]; then printf 'Usage: %s [installation-root]\n' "$0" >&2; exit 2; fi
CLI_INSTALL_ROOT="${1:-$HOME/.local}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
cargo install --locked --path crates/nd-cli --root "$CLI_INSTALL_ROOT"
printf 'Installed: %s/bin/nicedb-cli\n' "$CLI_INSTALL_ROOT"
case ":$PATH:" in
  *":$CLI_INSTALL_ROOT/bin:"*) ;;
  *) printf 'Add %s/bin to your PATH.\n' "$CLI_INSTALL_ROOT" >&2 ;;
esac
