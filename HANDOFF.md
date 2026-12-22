# Where things stand (22 Dec 2026)

**Tern 0.2.0 is released** and nothing is in progress. The tree is clean and
matches `master`. Start a feature or a fix from here.

- Tern: https://github.com/Starmarine06/tern/releases/tag/v0.2.0
- Blinkseek 2.0.0 (the dock's Search): https://github.com/Starmarine06/Spotlight/releases/tag/v2.0.0

## Layout
- `crates/tern-files` the file manager (`tern.exe` once installed)
- `crates/tern-shell` the dock (`tern-shell.exe`)
- `crates/tern-win` Windows pieces both share (registry, sign-in tasks, hotkey)
- `crates/tern-core`, `crates/tern-ui` shared logic and look
- `crates/tern-probe` a test program, not shipped
- `packaging/` the installer (`tern.iss`) and `build-setup.ps1`
- PLAN.md, PARITY.md, SHELL-PLAN.md: what is built and what is next

## Build, test, release
- `cargo build --release`, then `cargo test`. **Quit the dock before testing**:
  its tray test fails while a dock is running.
- `packaging\build-setup.ps1` builds `dist\TernSetup.exe`. It builds Tern, then
  downloads the newest Spotlight release, checks its SHA-256 and bundles it.
  Needs Inno Setup 6 and the GitHub CLI.
- Release: bump the version in the crates, commit, tag `vX.Y.Z`, push, then
  `gh release create` with `TernSetup.exe` and `TernSetup.exe.sha256`.
- Blinkseek's own installer is built from the Spotlight repo
  (`packaging\blinkseek.iss`). Build it with a target folder on C:, since X: is tight.

## How it starts
The dock and the Win+E listener start from logon scheduled tasks (`TernDock`,
`TernHotkey`, made by `tern_win::logon`), not the Run key, which Windows works
through one program at a time about 30 s apart. The Run value is only the
fallback if a task can't be made. The listener exits unless Tern owns Win+E.

To go back to Explorer: `tern-shell.exe --restore`, then
`tern.exe --restore-explorer` (or double-click
`%LOCALAPPDATA%\Tern\restore-explorer.reg`). The uninstaller does both.

## Not checked by hand
See [TESTING.md](TESTING.md). In short: a real sign-out for the sign-in tasks,
the tab glide, the uninstaller, a fresh install on a PC without Blinkseek, and
the dock's Windows key tap, app menus, volume, clock, full screen games and
colour picker.

## Known gaps
- Dock: main screen only, no blur, no icon magnification, no language switcher,
  no notifications list. PowerToys' tray icon does not reach it. A tray icon that
  appears while Start is open can be missed.
- Opening Start puts Windows' taskbar in a higher layer until a window is clicked.
- Some programs start `explorer.exe` directly and still open Explorer.
- Space-preview works only inside Tern. An SVG shows as its markup when Windows has no picture for it, and an animated GIF shows only its first frame.
- Blinkseek has no Store listing yet, so without it the dock asks once and
  falls back to Windows Search. Swap the link in `dock.rs` once there is one.
- The installer is unsigned, so SmartScreen warns.
- One address bar test and one right-click menu test have each failed once
  under load; both pass on rerun.
- X: has about 2 GB free. `cargo clean` frees most of it.
