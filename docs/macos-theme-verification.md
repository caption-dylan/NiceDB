# macOS theme verification

Design direction: a steel-toned database workbench. Neutral desktop chrome, a
single selected/active accent, a readable query editor and distinct staged-edit,
production, and keyboard-focus indicators. No simulated window controls, glass
in data rows, additional application state, or changes to data operations.

The theme uses the existing StylePicker and Appearance persistence. All new
style rules are in app/ui/src/styles/macos; shared changes are registration,
translation, adaptive theme-card layout, and the PDF fallback to Listino.

## Required before merging

This draft deliberately does not hand-edit the generated bindings. Regenerate
them from the Rust/Specta builder in a provisioned checkout:

```sh
pnpm -C app/ui install --frozen-lockfile
cargo run --locked -p nicedb-app --no-default-features --example export-bindings
pnpm -C app/ui check
pnpm -C app/ui build
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked -p nd-store appearance_tests
```

The binding generator uses the development protocol without the custom-protocol
feature. If your Tauri build requires embedded assets first, run
`pnpm -C app/ui build` before invoking the generator.
Review the generated diff: it should add the macos Style variant without changing
the independent PdfStyle enum. Do not merge with stale bindings.

## Source-level audit

- Compared public `--nd-*` declarations from the shared contract, controls,
  Listino and Registro tokens against the new theme; all are explicitly covered.
- Checked all six light/dark and palette combinations against four base surfaces:
  318 text/background comparisons, including the primary accent button, met
  4.5:1 (minimum 4.57:1, based on the declared sRGB colors). This is not a
  rendered accessibility audit; blended states and actual controls still need
  visual testing.
- Inspected the theme imports and scoped selectors. No changes to the four
  existing skin files or virtualized grid row-height logic.

## Visual and interaction acceptance (not yet run)

- Run the original app in Tauri on macOS. Switch between all five styles in
  settings and the initial setup wizard. Test all three palettes in light,
  dark and system modes; restart and confirm persistence.
- Inspect narrow and wide windows and the existing 90–150% UI scaling options.
  Verify native traffic lights, drag regions, fullscreen and resizers.
- Open connections, table lists, query results, SQL editor, menus, dialogs,
  production confirmation, staged edits, frozen columns and shortcuts. Check
  disabled, empty, loading and failure states and reduced motion.
- Scroll a large result set, checking virtual row alignment, column resizing,
  selection, editing and copying. Compare against the existing themes.
- Capture actual macOS screenshots before and after a visual audit, and
  resolve any issues before approving the PR.
- A saved macos appearance is not understood by older binaries that predate the
  new Rust enum. Switch to one of the four existing styles before downgrading.

Design guidance reviewed from public versions of frontend-design,
macos-design-skill, apple-design-skill and unslop; these were not installed
in the execution environment. Real rendering and toolchain verification
remain required.

## Interaction regression fixes

- DataView maps the fifth style to the existing compact pager and pending-edit labels. The missing mapping would call undefined when opening a relation in macOS style.
- Grid initial hit testing uses rendered cells and headers; blank space cannot select the last cell. Drag selection and edge scrolling require actual movement, match the initiating pointer, and clean up on cancel, lost button, window blur and unmount. Ctrl-click on macOS is treated as a secondary click.
- Context-menu positioning ignores stale openings and pre-layout scroll notifications, and checks actual window focus before closing on blur. This is a defensive fix; the reported global right-click failure has not been reproduced in native WKWebView.
- Verify single clicks near row/column edges, blank space, frozen columns, 90–150% zoom, deliberate rectangular selection, Shift/Command selection, column sort/reorder, mouse release outside the window, secondary click and Ctrl-click, keyboard menus, nested menus, and reopening the same table. Native visual and runtime tests remain pending.

## Local macOS build performance

The workspace release profile uses full LTO and one code generation unit. This
can make the last nicedb binary compilation particularly expensive.

```sh
# Local iteration, still produces an optimized app and DMG.
bash scripts/build-macos.sh
# Same mode, explicitly.
bash scripts/build-macos.sh --fast
# Distribution build with the unchanged workspace release profile.
bash scripts/build-macos.sh --release
```

Fast mode overrides only the release LTO, codegen units, and incremental
settings for this script's process. It retains the release optimization level,
panic strategy, stripping, signing and bundle locations. It may yield a larger
or somewhat less optimized binary. The first build after changing settings or
switching modes may recompile dependencies; subsequent builds reuse Cargo's
normal target cache. Do not routinely run cargo clean.

For UI-only work, the existing Vite development server and Tauri development
mode avoid repackaging the release binary on every edit. Build durations and
runtime performance still need measurement on the target Mac; no measured
speedup is asserted.
