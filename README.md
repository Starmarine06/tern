# Tern

A file manager and dock for Windows 11, written in Rust.

Tern is early and unsigned. Explorer stays your Windows shell, and there is no
installer yet. [PARITY.md](PARITY.md) lists what Explorer does that Tern does
not.

## File manager

- Tabs, several views, sorting, and Downloads grouped by date
- Search by name or contents, with filters for type, size and date
- Previews for pictures, text, PDF, Office, Markdown, video and audio
- Zip files opened like folders, bulk rename, undo and redo
- Network drives, the Recycle Bin, and "Who's using this?" for locked files
- Can open folders, "Show in folder" and Win+E in place of Explorer

## Dock

- Takes the taskbar's place at the bottom of the screen, centred
- Pinned and running apps, tray icons, network, volume, battery and clock
- Icons that grow under the pointer
- Live previews of a program's windows when you rest on its icon; click one to
  switch to it, or close it there
- Your choice of colour, transparency and size (right-click the dock)
- A tap of the Windows key opens [Blinkseek](https://github.com/Starmarine06/Spotlight)
  if it is installed, or Windows Search if not

It does not yet show notifications or a language switcher, and it uses the main
monitor only.

## Build and run

You need Windows 11 and a current [Rust toolchain](https://rustup.rs).

```
cargo build --release
```

The programs are in `target\release`.

| Command | What it does |
| --- | --- |
| `tern-files.exe` | Opens the file manager |
| `tern-files.exe --make-default` | Installs it and opens folders with it |
| `tern-files.exe --restore-explorer` | Hands folders back to Explorer |
| `tern-shell.exe --dock` | Starts the dock, and starts it at sign-in from then on |
| `tern-shell.exe --quit` | Closes the dock |
| `tern-shell.exe --restore` | Brings back the taskbar and stops starting at sign-in |

If anything goes wrong with the taskbar, run `tern-shell.exe --restore`.

## Licence

[MIT](LICENSE)
