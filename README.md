# Tern

A file manager and dock for Windows 11, written in Rust.

Tern is early and unsigned, so Windows SmartScreen may warn about the installer.
Explorer stays your Windows shell. [PARITY.md](PARITY.md) lists what Explorer
does that Tern does not.

## Install

Download `TernSetup.exe` from the [latest release](https://github.com/Starmarine06/tern/releases/latest).
It needs no admin rights and offers two choices: open folders and Win+E in Tern,
and swap the taskbar for the dock. It also installs the latest
[Blinkseek](https://github.com/Starmarine06/Spotlight/releases/latest), which the
dock's Search opens. Uninstalling puts Explorer and the taskbar back.

## Updates

Once a day the dock asks GitHub for the latest release. If there is a newer one
it asks before doing anything, then downloads the installer, checks it against
the SHA-256 published with the release and runs it, keeping your choices. You can
also check from the dock's right-click menu or the file manager's Settings, or
switch the daily check off in the menu. Nothing else is sent anywhere. Version
0.2.0 and older can't update themselves: run the new installer over them.

## File manager

- Tabs, several views, sorting, and Downloads grouped by date
- Search by name or contents, with filters for type, size and date
- Previews for pictures, text, PDF, Office, Markdown, video and audio
- Quick look: press Space to see a file or folder large, arrows for the next
- Shortcuts are named without `.lnk`, and can be dragged to the dock
- Right-click: run as administrator, create a shortcut, open its target
- Zip files opened like folders, bulk rename, undo and redo
- Network drives, the Recycle Bin, and "Who's using this?" for locked files and folders, which opens by
  itself when a delete fails
- Can open folders, "Show in folder" and Win+E in place of Explorer

## Dock

- Takes the taskbar's place on any side of the screen, centred
- Its own Start menu, task view, calendar, notifications and Wi-Fi list
- Quick settings with sliders, an output picker and buttons you choose
- A theme editor: colour pickers for background, accent and text, solidness,
  size and corners, saved themes you can import and export. The file manager
  follows the same theme
- Pinned and running apps, tray icons, network, volume, battery and clock
- Pin from the right-click menu or by dropping a file, folder or program on the
  dock; drag pins to reorder them. The taskbar's File Explorer pin becomes Tern
- A click on the blank space beside or inside the dock shows the desktop
- Icons that grow under the pointer
- Live previews of a program's windows when you rest on its icon; click one to
  switch to it, or close it there
- A tap of the Windows key opens [Blinkseek](https://github.com/Starmarine06/Spotlight)
  if it is installed, or Windows Search if not

It does not yet show a language switcher, and it uses the main monitor only.

## Build and run

You need Windows 11 and a current [Rust toolchain](https://rustup.rs).

```
cargo build --release
```

The programs are in `target\release`. `packaging\build-setup.ps1` builds `dist\TernSetup.exe`
(needs Inno Setup 6 and the GitHub CLI).

| Command | What it does |
| --- | --- |
| `tern-files.exe` | Opens the file manager |
| `tern-files.exe --make-default` | Installs it and opens folders with it |
| `tern-files.exe --restore-explorer` | Hands folders back to Explorer |
| `tern-shell.exe` or `--dock` | Starts the dock, and starts it at sign-in from then on |
| `tern-shell.exe --quit` | Closes the dock |
| `tern-shell.exe --restore` | Brings back the taskbar and stops starting at sign-in |

If anything goes wrong with the taskbar, run `tern-shell.exe --restore`.

## Licence

[MIT](LICENSE)
