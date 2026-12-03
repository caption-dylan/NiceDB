# macOS first-click handling

The macOS-specific Tauri configuration now enables `acceptFirstMouse` so an
inactive NiceDB window can receive the mouse click that activates it, rather
than requiring another click. This is native WebView behavior, not synthetic
click dispatch. It does not remove existing disabled states, confirmations,
or production write guards. Other platform window configurations are unchanged.

Theme-change splash replays no longer intercept pointer input. The existing
window-level skip handler dismisses a replay on input while the original event
continues to its real target. Initial startup splash behavior is unchanged.

## Native regression checks (pending)

- Switch to another app, then click a visible NiceDB connection or ordinary
  toolbar button once; verify the intended action occurs once.
- Repeat while the app is already focused, using mouse and trackpad, and in
  each theme. Check tree rows, query tabs, editor, result cells and context menus.
- Switch themes and immediately click another ordinary control; verify the
  replay dismisses and the intended control receives the original click.
- Check keyboard focus and shortcuts, title-bar dragging and double-click,
  window resize, modal dialogs, and disabled controls.
- Verify database writes still follow the existing confirmation and unlock
  rules, including production connections. Do not use live production data
  for interaction regression tests.

No native reproduction or runtime tests have been completed in the current
execution environment. These changes target two identified paths; they do not
establish that every intermittent click issue has the same cause.

Reference: https://v2.tauri.app/reference/config/#acceptfirstmouse
