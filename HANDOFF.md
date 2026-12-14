# Where things stand (14 Dec 2026)

Run this to test: `X:\tern\target\release\tern-files.exe`

Everything is committed. Tests and lint passed on the last build. Nothing is pushed.

## Added in the last round
- Win+E opens Tern (background listener)
- Each folder keeps its own view and sort
- Editing inside zips; a zip inside a zip stays in Tern
- Network page, phones and cameras (no real device tried)
- Rename many (F2 with several selected), "Who's using this?"
- Address bar: suggestions, history, drop-downs, copy, cursor and select-all
- Fixed: tabs and window buttons hidden at launch, window opening off screen,
  no preview while tearing off a tab

## Please try by hand
- Dragging a tab out, window buttons and snap layouts
- Win+E, and check Start does not pop up with it
- Phones, network drives, right-button drag, OneDrive marks

## Waiting on your OK
- The installed copy on C: is old, so folders opened from Windows and Win+E at
  sign-in still use it (or nothing). Running the new exe with `--make-default`
  updates it. It writes to C:.
- 92 MB of build files on C: (`%LOCALAPPDATA%\tern-target`) could be deleted.
- X: is nearly full (5 GB free). Old build files in `X:\tern\target` can be cleared.

## Not done
See PARITY.md ("Needed") and SHELL-PLAN.md (taskbar, desktop, Start).
