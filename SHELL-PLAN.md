# Taskbar, desktop and Start: the plan

Explorer stays running underneath. Tern hides what you see of it and draws its own. That was settled by the shell test: without `explorer.exe`, Settings and Store apps never open.

The order is taskbar, desktop, Start. One part of it jumps the queue.

## Test first: the notification area

A taskbar without tray icons is one people uninstall the same evening. Discord, cloud sync, antivirus and audio tools all live there, and other programs send their icons to Explorer's taskbar, not ours.

Two ways to get them:

1. Put a window of our own in front that receives the icon messages and passes them on to Explorer. Other Windows taskbar replacements work this way. It gives a tray that looks like Tern.
2. Keep a button that opens Explorer's own hidden-icons flyout. Cheap, ugly, reliable.

Build a throwaway version of the first before anything else. If icons go missing or clicks don't arrive, ship the second and come back later.

Done when: ten common tray apps show up, left and right click work, and killing Tern leaves Explorer's tray intact.

Result, 14 Dec 2026 (`tern-shell --tray 20`): the first way receives them. 12 icons from 17 messages, all passed on to Explorer, third party apps included. `tern-shell --tray` now draws them in a centred strip and passes clicks back; a test does this with a real icon added through Windows. Still to prove: left and right click on other programs' icons, and by eye that Explorer's tray is whole after killing the process.

## 1. Taskbar

| Step | What it does | Done when |
|---|---|---|
| 1 | A bar that reserves screen space, on top of the existing hide and restore | Maximised windows stop at its edge; restore still works after a force kill |
| 2 | Open windows: list, switch, minimise, close, grouped by app | Matches what Explorer shows, including Store apps |
| 3 | Pinned apps, read from your current taskbar pins | Your pins appear without setting anything up |
| 4 | Clock, volume, network, battery | Updates without polling every second |
| 5 | Window previews on hover, progress bars, badges | Previews are live |
| 6 | Every monitor, mixed scaling, auto-hide, full screen apps | A game in full screen covers the bar |

Quick settings (Win+A) and notifications keep working because Explorer is still there.

## 2. Desktop

Icons only. The wallpaper stays Windows' own.

1. Hide Explorer's icons and put a Tern window at the very back. Restore them on exit, with the same watchdog the taskbar uses.
2. Show your Desktop folder plus the shared one, with Recycle Bin and This PC.
3. Reuse the file window's grid, drag and drop, right-click menu, rename and undo. That code has to move from the file window into a shared library first, which is the real work here.
4. Remember where each icon sits, per monitor and resolution.

Done when: you can live on it for a week without opening Explorer's desktop.

## 3. Start menu

1. List every app, desktop and Store, from Windows' own apps folder.
2. Type to search apps first, then files, using the index Tern already builds.
3. Pinned apps and recent files.
4. Lock, sleep, restart, shut down, sign out.
5. Catch the Win key. The same small keyboard hook can finally give Tern Win+E.

Done when: pressing Win and typing three letters opens the right thing faster than Windows does.

## Risks worth naming

- A keyboard hook can get an unsigned app flagged by antivirus. Budget for code signing before release.
- Windows updates can change how the taskbar hides. Tern has to notice and give Explorer's back.
- Each piece must be switched on separately, so one broken part never costs someone their whole desktop.

## Decisions for you

- Decided: the taskbar sits at the bottom only, for now.
- Decided: icons centred, without labels.
- Decided: the look is `design/taskbar-mockup-dock.png`, a floating rounded dock with a matching status pill. The user can change its colour and how see-through it is.
- Decided: the dock stays visible. The user sets its size. Magnifying icons comes later, with a switch.
- Decided: tapping the Windows key, and the Search button, open Blinkseek.

## Before release

- [ ] Pin and unpin things on the dock. Today it only copies the Windows taskbar's pins.
- [ ] Install Blinkseek from the latest Spotlight release when it is missing. Waiting for a release that holds Blinkseek 2.0.0 or later, as `BlinkseekSetup.exe`, installing into `%LOCALAPPDATA%\Programs\Blinkseek`. Ask before running it, check its SHA-256 against the one GitHub publishes, and ignore versions below 2.0.0.
