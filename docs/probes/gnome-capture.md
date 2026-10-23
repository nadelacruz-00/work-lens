dialogs=pending frames=pending leaks=pending
tauri_dev=pending
browser_focus_latency_ms=pending

# GNOME capture probe

Line 1 of this file is the result of the GNOME run described below. The other two lines are manual checks on this machine. This page has the meaning of each field, the procedure for the live run, and a checklist of things that can only be verified on a real GNOME Wayland session.

## Fields

### dialogs

Number of permission dialogs GNOME shows during a capture session. Measured by running the probe in a fresh login session and counting the portal or screencast prompts that appear before the first frame arrives, then again on a second run to confirm whether consent is remembered.

### frames

Number of frames the probe wrote (`frames=<n>` in its summary line). With the procedure below, expect about one frame per focus change plus one per minute.

### leaks

Growth of gnome-shell's resident memory over the 30-minute run, in MB (RSS at the end minus RSS at the start, steps 4 and 7 below). A steady climb across repeated runs is a leak in the extension; a one-off rise of a few MB is not.

### tauri_dev

Whether `npm run tauri dev` starts the app and opens the main window on this machine (pass or fail, with a note on any WebKitGTK or Wayland issue). Measured manually once the WebKitGTK headers are installed, by launching it and confirming the WorkLens heading renders.

### browser_focus_latency_ms

Delay, in milliseconds, between focusing a browser tab and the browser extension reporting it to the native host. Measured manually by switching tabs repeatedly with timestamps logged on both sides and taking the median of at least 20 switches.

## Procedure

This is a check you run yourself on a real GNOME Wayland session. Nothing in the test suite does this. It tells you whether the WorkLens GNOME Shell extension installs, whether capture works with no permission dialog, how long a capture takes, and whether the extension leaks memory.

Prerequisites: GNOME Shell 46 to 50 on Wayland, the repository checked out, and a Rust toolchain.

### 1. Install the extension

From the repository root:

```
extensions/gnome-shell/pack.sh
gnome-extensions install --force extensions/gnome-shell/dist/worklens@nadelacruz-00.github.io.shell-extension.zip
```

If `pack.sh` prints a different zip path, use that one. Then log out and log back in. On Wayland, GNOME Shell only discovers a newly installed extension at login. After logging in:

```
gnome-extensions enable worklens@nadelacruz-00.github.io
gnome-extensions info worklens@nadelacruz-00.github.io
```

`info` should show `State: ACTIVE`. If it shows `ERROR`, run `journalctl -b /usr/bin/gnome-shell | tail -50`, copy the lines that mention WorkLens, and stop here.

### 2. Build the probe

```
cargo build -p worklens-cli --release
```

### 3. Record the environment

```
uname -r
gnome-shell --version
gnome-extensions info worklens@nadelacruz-00.github.io | grep -i version
echo "$XDG_SESSION_TYPE"
```

`XDG_SESSION_TYPE` must print `wayland`.

### 4. Note gnome-shell's memory at the start

```
ps -o rss= -p "$(pidof gnome-shell)"
```

Write the number down (kilobytes).

### 5. Run the probe for 30 minutes

```
target/release/worklens probe gnome --minutes 30
```

The probe uses the real session bus and the real pair file, which is what you want here. It writes JPEGs to `$XDG_RUNTIME_DIR/worklens-probe/` (mode 0700, frames 0600, named by counter and time only). To write somewhere else add `--out <dir>`. It captures 1.5 s after each focus change and every 60 s.

While it runs, count how many permission or screen-sharing dialogs GNOME shows. The expected count is zero. Then, during the 30 minutes:

- Switch between at least five different applications, and switch browser tabs a few times.
- Lock the screen once (Super+L), wait a few seconds, and unlock it.
- Suspend once (`systemctl suspend`), wake the machine, and unlock.

The probe keeps running through both. The lock and the suspend will show up as errors or as `gone`; that is fine, but write down what you did and when.

### 6. Read the summary

When the 30 minutes are up, the probe prints one line:

```
frames=<n> capture_ms_p50=<n> capture_ms_p95=<n> errors=<n> gone=<n>
```

followed by one `error.<Kind>=<n>` line per kind of failure. `Hidden` means the extension refused to capture by policy (a hidden app, the lock screen, a window with no class); `NoFocus` means nothing was focused (desktop or overview). Those are expected around lock and during app switches to hidden apps. `Backend` includes captures that broke inside GNOME Shell (an API or JPEG encoder error); for those the journal has a `WorkLens: capture failed: ...` line (`journalctl -b /usr/bin/gnome-shell | grep WorkLens`). Anything else (`Timeout`, `AccessDenied`, `Backend`, `NotPaired`) is worth a note.

### 7. Note gnome-shell's memory at the end

```
ps -o rss= -p "$(pidof gnome-shell)"
```

`leaks` is this number minus the one from step 4, in MB (divide kilobytes by 1024).

### 8. Look at a few frames

Open three or four of the JPEGs in `$XDG_RUNTIME_DIR/worklens-probe/`. Each should show only the focused window, at 60% of its size, with no other windows or panel. Then delete them: `rm -r "$XDG_RUNTIME_DIR/worklens-probe"`.

### 9. Record the result

Put this on line 1 of this file, replacing the `pending` values:

```
dialogs=<count seen> frames=<n> leaks=<gnome-shell RSS delta in MB>
```

Under the results, add a short block with: the kernel (`uname -r`), the GNOME Shell version, the extension version, the full summary line (this gives `capture_ms`), and your notes from the checklist below. Failures in the checklist go in as notes; they are the input for fixes.

## Live-verification checklist

These are the things the extension's author could only check against GNOME Shell's source, not run. Go through them in the same login session after the 30-minute run. Mark each as pass, fail, or not applicable, with a note on anything surprising. Useful tools: Looking Glass (Alt+F2, type `lg`, Enter), `dbus-monitor --session "interface='org.gnome.Shell.Extensions.WorkLens'"`, and `journalctl -f /usr/bin/gnome-shell`.

Checked against GNOME Shell 50.1 only; GNOME 46 to 49 are untested. Where the extension reaches into GNOME Shell (capture, idle monitor, lock, panel), the APIs were confirmed to exist with the expected shape on 50.1.

1. **Capture scale.** At `scale_percent` 60 the JPEG is 60% of the window's physical pixel size. Check at 100% and at 200% (HiDPI) monitor scaling. GNOME's own docs call that argument "the texture scale"; the extension passes the resource scale and downsizes itself.
2. **Capture cost.** Capture is expected to cost one full-size image encode inside GNOME Shell. Use `capture_ms` from the summary and the `capture N B in X ms` lines in the journal (`journalctl -f /usr/bin/gnome-shell`) to judge whether it stutters the desktop.
3. **Transparency.** The pixbuf is RGBA and the JPEG is flattened onto white. Check that windows with client-side shadows or transparent margins look acceptable, and that JPEG encoding works at all on your distribution (gdk-pixbuf with glycin or the classic loaders).
4. **Cursor.** With `include_cursor` true, the cursor tip in the JPEG lands where the pointer was, at 100% and at HiDPI scaling. No cursor is drawn when the pointer is outside the window.
5. **Unusual windows.** Capturing a minimised window, a window on another workspace, or a fullscreen game gives a refusal (`Hidden`), never a crash of gnome-shell.
6. **WorkLens window class.** Open the WorkLens app window, then in Looking Glass run `global.display.focus_window.get_wm_class()`. It must be exactly `com.nadelacruz.worklens`, otherwise the window is not hidden automatically. If it prints something else, write down the actual value; the app window class has to be changed to match.
7. **Windows with no class.** With nothing focused (desktop, or the overview) the extension reports a focus change with every field null and `hidden` false, and capture says `NoFocus`. A focused window that has no class (some XWayland or transient windows) is reported with `hidden` true, and capture refuses it (`Hidden`).
8. **Focus tracking.** A browser tab switch produces a new focus event. Two identical consecutive events are collapsed into one. Switching between two hidden apps produces nothing.
9. **Lock.** `Locked` is sent once on lock and `Unlocked` once on unlock, and a fresh focus event follows the unlock. The extension stays enabled while locked. The panel icon is hidden and its menu closed on the lock screen. Capture refuses (`Hidden`) while locked. A window pick in progress at the moment of locking ends with a timeout.
10. **Idle.** `Idle` is sent after `idle-threshold-minutes` without input (set it to 1 for the test) and `Active` on the first input afterwards, every idle period, not just the first. Changing the setting takes effect without disabling the extension.
11. **Panel.** The icon is recoloured to match light and dark themes. The status line in the menu is greyed out. The pause item reads "Resume" while paused. Each menu item sends a `MenuAction` (`pause_resume`, `stop_summarize`, `open`, `quit`), visible in `dbus-monitor`.
12. **Window picker.** Starting a pick shows the notification "Click the window to hide". Clicking another window returns its class. Clicking the WorkLens window, or a window with no class, keeps waiting. After 30 s with no click the pick ends with a timeout. Starting a second pick ends the first with a timeout.
13. **Pairing.** Pairing works with the 0600 pair file, and a wrong token is refused. A second program on the bus gets `AccessDenied` on capture, pick and status calls, and the journal shows a warning with its bus name and no token. When the app exits, the pairing is released and the panel says "WorkLens is not running". Disabling and re-enabling the extension requires pairing again. `dbus-monitor` run as an ordinary unpaired client sees no `FocusChanged` signals.
14. **Pair file location.** The pair file is `$XDG_DATA_HOME/gnome-shell/worklens/pair` (default `~/.local/share/gnome-shell/worklens/pair`), mode 0600, in a directory with mode 0700 (`stat -c '%a %n' <path>`). The app and the extension must agree on the same path.
15. **Owner check.** The app refuses to pair if `org.gnome.Shell.Extensions.WorkLens` is not owned by gnome-shell's own connection. To see it: `gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.GetNameOwner org.gnome.Shell.Extensions.WorkLens` should return the same unique name as for `org.gnome.Shell`.
16. **Settings schema.** The installed extension loads its settings (no schema error in the journal) on the GNOME version you run. The zip carries a compiled schema because GNOME 50 needs it and `gnome-extensions pack` does not ship one.
17. **Bus name.** The extension owns `org.gnome.Shell.Extensions.WorkLens` without forcing it. If another program already holds the name, the journal shows a warning and the extension does not take the name over.
18. **No screenshot shield.** `Main.screenShield` can be null in some sessions (the extension guards for it). Not something you can force; note it only if you see a related error.
19. **Capture cost at 4K.** With a 3840x2160 window, measure capture plus encode time at the defaults (60/70) and at 100/95, from the `capture N B in X ms` journal line. Note any frame drop or stutter while it runs.
20. **Cursor scale on HiDPI.** With `include_cursor` true at 200% (and 125% or 150% if available), check the size and tip position of the cursor in the JPEG.
21. **Signals reach the app only.** Same check as in item 13: `dbus-monitor` as another client must not see `FocusChanged` without eavesdropping.
22. **Re-announce after pairing.** If the app pairs while the screen is locked or the session is idle, it receives `Locked` or `Idle` right after the pairing reply.
23. **Picker hides the app.** The picked class appears in the extension's `hidden-apps` setting (`gsettings --schemadir ~/.local/share/gnome-shell/extensions/worklens@nadelacruz-00.github.io/schemas get org.gnome.shell.extensions.worklens hidden-apps`; if the schema id differs, look it up with `gsettings --schemadir <that dir> list-schemas`). The next focus event for that app is hidden. A pick on the lock screen is refused (`Hidden`).
24. **Title debounce.** Title changes are sent after the title has been stable for 1 s (trailing debounce). A window whose title changes continuously, for example a terminal running `watch -n0.1 date` with title updates, produces nothing until it pauses for 1 s. Alt-tab still produces an event immediately.

## Checklist results

Copy this table into your notes and fill it in. Result is `pass`, `fail` or `n/a`.

| # | Item | Result | Note |
|---|------|--------|------|
| 1 | Capture scale |  |  |
| 2 | Capture cost |  |  |
| 3 | Transparency |  |  |
| 4 | Cursor |  |  |
| 5 | Unusual windows |  |  |
| 6 | WorkLens window class |  |  |
| 7 | Windows with no class |  |  |
| 8 | Focus tracking |  |  |
| 9 | Lock |  |  |
| 10 | Idle |  |  |
| 11 | Panel |  |  |
| 12 | Window picker |  |  |
| 13 | Pairing |  |  |
| 14 | Pair file location |  |  |
| 15 | Owner check |  |  |
| 16 | Settings schema |  |  |
| 17 | Bus name |  |  |
| 18 | No screenshot shield |  |  |
| 19 | Capture cost at 4K |  |  |
| 20 | Cursor scale on HiDPI |  |  |
| 21 | Signals reach the app only |  |  |
| 22 | Re-announce after pairing |  |  |
| 23 | Picker hides the app |  |  |
| 24 | Title debounce |  |  |

Environment (fill in once):

```
kernel:
gnome-shell:
extension version:
summary line:
dialogs=  frames=  leaks=
```
