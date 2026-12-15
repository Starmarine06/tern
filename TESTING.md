# To test

The new build is installed. The dock should start by itself when you sign in.

## First, after switching on
1. The dock is at the bottom and the Windows taskbar is gone.
2. Only one bar holds space: a maximised window reaches down to the dock.
3. If anything is wrong with the bars, run
   `%LOCALAPPDATA%\Programs\Tern\tern-shell.exe --restore`.

## New
1. Search "Tern" in Start. It has the teal folder icon.
2. Shortcuts in Tern have no `.lnk`. F2 on one renames it without the ending.
3. Drag a shortcut, program or folder from Tern onto the dock. It pins there.
4. Press Space on a file. Arrows move on, Enter opens, Space or Esc closes.
   Try a picture (wheel zooms, drag moves, double-click resets), a PDF, a Word
   file, a video (none was tried yet) and a folder.
5. Right-click a program or shortcut: Run as administrator, Create shortcut,
   Open target location.
6. Win+E opens Tern in front of what you were doing.
7. The dock's File Explorer pin is now Tern.

## Dock
1. Start, Search, Task view, `^`, network, volume, battery, clock.
2. Rest on a running program: previews. Click one, or close it there.
3. Right-click an icon, then the empty dock. Try a colour, size and switch.
4. Click the empty space: desktop. Click again: windows come back.
5. Drag pins to reorder them.

## Known gaps
- Space only works inside Tern, not on the desktop or in another program's
  file dialog. PowerToys Peek covers those, so keep it if you use them there.
- SVG files and animated GIFs are not shown properly.
- Some programs start `explorer.exe` directly and still open Explorer.
- A tray icon that appears while Start is open can be missed by the dock.
- No notifications list, language switcher or second monitor on the dock.
