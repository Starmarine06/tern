# Where things stand (14 Dec 2026)

The installed copy on C: is current, so just use Windows as normal and Tern opens.

"Show in folder" now selects the file. Checked with Tern closed and already open,
using the same Windows call browsers use. **Not committed yet.**

## Please try by hand
1. Download something in your browser, then "Show in folder". Do it with Tern
   closed, then again with that folder already open.
2. The same from another app (VS Code "Reveal in File Explorer", Discord, Steam).
   Some apps start explorer.exe directly; those will still open Explorer.
3. Press Win+E. Tern should open and Start should not pop up.
4. Drag a tab out into its own window. Try the window buttons and snap layouts.
5. Plug in a phone or camera and open it under This PC.
6. Open a mapped network drive and the Network page.
7. Right-button drag a file onto a folder.
8. Look at a OneDrive folder for the online-only and kept marks.

To go back to Explorer: run tern.exe --restore-explorer, or double-click
%LOCALAPPDATA%\Tern\restore-explorer.reg.

## Known
- X: is nearly full (under 5 GB free).
- One address bar test and one right-click menu test have each failed once under
  load; both pass on rerun. The first now waits properly.

## Grouping by date
The list groups by date modified, with headings that fold. On by default in
Downloads; the view menu and the column header menu have "Group by date" for any
folder. The installed copy does not have it yet.

## Dock
`tern-shell --dock` puts the dock in place of the taskbar. A copy is installed
beside Tern in `%LOCALAPPDATA%\Programs\Tern`. It starts at sign-in unless
unticked in its menu (the `TernDock` value under the user's Run key); `--restore`
also unticks it. Not yet checked across a real sign-out.

Animations (`motion.rs`, off from the dock's menu): icons grow under the
pointer, a launching app's icon hops until its window appears, and the tray
panel fades up. The 15 ms frame timer runs only while something moves. The hop
has not been watched by hand.
Right-click the dock for colour, transparency, size and quit; the mouse wheel
over it resizes. A tap of the Windows key opens Blinkseek. To get out: quit from
the menu, `tern-shell --quit`, or `tern-shell --restore`. Killing it also brings
the taskbar back (checked). Colour and size are kept in `%APPDATA%\Tern\dock.txt`.

Checked on this PC: the look, resizing and the space it keeps free, the tray
panel, RadialActions' menu from it, Search opening Blinkseek, restore after a
force kill. Not checked by hand: the Windows key tap, app clicks and their menus,
volume, clock, full screen games, the colour picker.

Known gaps: main screen only; no blur behind; no icon magnification; no language
switcher; PowerToys did not send its tray icon to the dock; a program that
updates its icon while Explorer's tray is in front is missed until it updates
again.

Without Blinkseek the dock asks once whether to look for it in the Microsoft
Store, and Search opens Windows' own. No Store listing was found on 14 Dec 2026;
swap the search link in `dock.rs` for the product page once there is one. The
releases on the Spotlight repository are the old 1.3.1, not Blinkseek 2.0.

A restart could leave both bars holding screen space: the last run's watchdog
restored the taskbar after the new dock had hidden it. A new watchdog now waits
for the old one. To check: quit the dock, start it again the moment the process
ends, and the work area should be short by the dock's height only.

Window previews (`preview.rs`) are their own window, since the dock's
see-through ones can't hold DWM thumbnails. They open after 0.4 s on an icon. A
minimised window shows the program's icon. Checked: opening, the close button,
and restoring a minimised window by clicking. Not checked: several windows of
one program side by side.

## Not done
See PARITY.md ("Needed") and SHELL-PLAN.md (taskbar, desktop, Start).
