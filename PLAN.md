# Tern (working name, not trademark-checked)

A full Windows shell replacement in Rust, meant for public release.
Complaints it has to fix: slow, bad search, dated layout, missing power tools.

## Order
1. File window. Done: listing, sort, filter, breadcrumbs, sidebar, light and dark, keyboard.
2. Shell risk test. Done 2026-12-14 (test-shell/baseline.txt, noshell.txt).
   Without explorer.exe: Calculator and Settings never open; no tray; Win, Win+E, Win+V,
   Win+Shift+S, Alt+Tab and volume keys fail. Classic apps, file dialog and Win+A work.
   Decided: keep explorer.exe running and hide its taskbar and desktop.
   Taskbar hide/restore prototype works (crates/tern-shell), including after a force kill.
   Untested: what the Win key does while hidden; more than one monitor.
3. File work. Done: cut, copy, paste, delete, rename, new, right-click menu, live refresh.
   Also done: drag and drop, undo/redo, drag-select, preview, own menu, Home, Gallery,
   Settings, fast copy (3000 x 4 KB: 1.8 s against Windows' 9.5 s).
   Still to do: see PARITY.md (file icons, views, search, tabs).
   Done since: tabs and real file icons.
   Done since: This PC, Recycle Bin, zip browsing, views, columns, content search.
4. Search. Done without admin: a name index built by walking the drives, saved to
   %LOCALAPPDATA%\\Tern\\index.bin. 2.9M items: first build 606 s (cold disk), 10 s warm,
   load 70 ms, 98 MB, queries 16-75 ms. Possible later: read the NTFS file table (needs
   admin) to cut the first build.
5. Power tools: bulk rename, folder sizes.
6. Taskbar, desktop and Start: see SHELL-PLAN.md.
7. Tray, hide desktop icons, Win-key shortcuts.
8. Installer that starts Tern at sign-in, with one-click restore. The shell setting stays Explorer.

## Rules
- Build, temp and scratch files stay on X:. Do not write to C: during development.
- Never change the Windows shell setting; Explorer stays the shell.
- Never hide anything without a watchdog that restores it.
- Recovery: tern-shell.exe --restore

## Layout
- crates/tern-core: listing, sorting, filtering, selection rules. No UI.
- crates/tern-win: file operations, file clipboard, Explorer's right-click menu.
- crates/tern-files: the file window (egui, glow).
- crates/tern-ui: shared theme, Windows fonts and icons.
- crates/tern-shell: hides and restores Explorer's taskbar.
- crates/tern-probe: the shell test program. Runs only as the terntest account.

## Measured (release build, System32, 4871 items)
- List time 5.1 ms (warm cache)
- Memory about 95-100 MB working set
- Exe 6.5 MB
