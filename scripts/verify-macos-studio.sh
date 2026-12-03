#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
node scripts/check-macos-studio.mjs
pnpm -C app/ui install --frozen-lockfile
# Generate from Rust/Specta; do not edit the TypeScript binding by hand.
cargo run --locked -p nicedb-app --no-default-features --example export-bindings
pnpm -C app/ui check
pnpm -C app/ui build
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked -p nd-store appearance_tests
printf '\nSource/build checks complete. Native screenshot and interaction acceptance remain separate.\n'
