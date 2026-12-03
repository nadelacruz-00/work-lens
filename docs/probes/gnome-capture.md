dialogs=pending frames=pending leaks=pending

> **Linux record (GNOME on Wayland, before the macOS port).** The steps and results below are for the removed GNOME backend. For macOS, use `docs/probes/macos-manual.md`.

tauri_dev=pass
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

Delay, in milliseconds, between focusing a browser tab and the browser extension reporting it to the native host. Measured with `worklens probe browser` while switching windows for 5 minutes, and again after 10 minutes idle; the value recorded is the p95, not the median. The procedure and the results template are in [browser-latency.md](browser-latency.md).

## Procedure

This is a check you run yourself on a real GNOME Wayland session. Nothing in the test suite does this. It tells you whether the WorkLens GNOME Shell extension installs, whether capture works with no permission dialog, how long a capture takes, and whether the extension leaks memory.

Prerequisites: GNOME Shell 46 to 50 on Wayland, the repository checked out, a Rust toolchain, `zip` (used by `pack.sh`) and `glib-compile-schemas` (package `libglib2.0-bin` or `glib2`).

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
ps -o rss= -p "$(pgrep -u "$USER" -x gnome-shell)"
```

Write the number down (kilobytes).

### 5. Run the probe for 30 minutes

```
target/release/worklens probe gnome --minutes 30
```

`pgrep -u "$USER"` picks your own gnome-shell; `pidof` can also return the login screen's.

The probe uses the real session bus and the real pair file, which is what you want here. It writes JPEGs to `$XDG_RUNTIME_DIR/worklens-probe/` (mode 0700, frames 0600, named by counter and time only). To write somewhere else add `--out <dir>`. It captures 1.5 s after each focus change and every 60 s.

Its first line on the terminal must read `worklens: link status Paired`. If it says anything else (`ExtensionGone`, `NotPaired`, `ExtensionTooOld { .. }`), press Ctrl-C and fix that first (step 1, then `journalctl -b /usr/bin/gnome-shell | grep WorkLens`) instead of waiting 30 minutes. Ctrl-C at any time stops the run and still prints the summary (exit code 130).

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

followed by one `error.<Kind>=<n>` line per kind of failure. `Hidden` means the extension refused to capture by policy (a hidden app, the lock screen, a window with no class); `NoFocus` means nothing was focused (desktop or overview), or focus had already moved on from the window named by the probe's last focus event (the probe asks for that window with `CaptureWindow`). Those are expected around lock and during app switches to hidden apps. `Backend` includes captures that broke inside GNOME Shell (an API or JPEG encoder error); for those the journal has a `WorkLens: capture failed: ...` line (`journalctl -b /usr/bin/gnome-shell | grep WorkLens`). Anything else (`Timeout`, `AccessDenied`, `Backend`, `NotPaired`) is worth a note.

### 7. Note gnome-shell's memory at the end

```
ps -o rss= -p "$(pgrep -u "$USER" -x gnome-shell)"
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

These are the things the extension's author could only check against GNOME Shell's source, not run. Go through them in the same login session after the 30-minute run. Mark each as pass, fail, or not applicable, with a note on anything surprising.

Tools:

- **The probe with extra flags** (run from the repository root). These flags are hidden from `--help` because they exist for this checklist:
  - `--print-events` prints one line per event the app receives, kinds only (never titles, classes or process ids): `event Focus hidden=false`, `event Focus hidden=true reason=app` (reason `self`, `app` or `no_class`), `event Focus none` (nothing focused), `event Session Locked|Unlocked|Idle|Active`, `event ExtensionGone`, `event ExtensionBack`, `event Link Paired|NotPaired|TooOld ...`, and `tray PauseResume|StopSummarize|Open|Quit` for panel menu clicks.
  - `--include-cursor`, `--scale <10-100>` and `--quality <30-95>` change every capture (defaults: no cursor, 60, 70).
  - `--pick` asks for one window pick when the probe starts and prints `pick <class>` or `pick error <Kind>`; the run goes on meanwhile.
  - `--status idle|recording|paused|degraded` with an optional `--label <text>` (recording and paused only) sets the panel status once when the probe starts.
  - `--interval-ms <ms>` changes the periodic capture interval (default 60000).
- **Watching signals.** The extension sends its signals to the paired program only, so the way to watch them is a probe started with `--print-events` in a second terminal, kept running while you do the action. Example: `target/release/worklens probe gnome --minutes 10 --print-events`. Run one probe at a time: a newly started probe takes the pairing over from the previous one. Do not use `dbus-monitor` for these checks: it becomes a bus monitor and sees all traffic on the bus by design, including signals sent to someone else.
- **Calls from an unpaired program.** `gdbus call` opens a new, unpaired connection for every call, which is what items 13 and 21 need.
- Looking Glass (Alt+F2, type `lg`, Enter).
- The journal: `journalctl -f /usr/bin/gnome-shell`, or `journalctl -b /usr/bin/gnome-shell | grep WorkLens` for the whole session.
- The extension's settings: `S=~/.local/share/gnome-shell/extensions/worklens@nadelacruz-00.github.io/schemas`, then `gsettings --schemadir "$S" get org.gnome.shell.extensions.worklens hidden-apps` (if the schema id differs, look it up with `gsettings --schemadir "$S" list-schemas`).

Checked against GNOME Shell 50.1 only; GNOME 46 to 49 are untested. Where the extension reaches into GNOME Shell (capture, idle monitor, lock, panel), the APIs were confirmed to exist with the expected shape on 50.1.

1. **Capture scale.** At `scale_percent` 60 the JPEG is 60% of the window's physical pixel size. Check at 100% and at 200% (HiDPI) monitor scaling, with the frames of the 30-minute run (60%) and with `target/release/worklens probe gnome --minutes 1 --scale 100` (full size). GNOME's own docs call that argument "the texture scale"; the extension passes the resource scale and downsizes itself.
2. **Capture cost.** Capture is expected to cost one full-size image encode inside GNOME Shell. Use `capture_ms` from the summary and the journal lines `WorkLens: capture <bytes> B in <ms> ms` (one per capture, logged by default: `journalctl -b /usr/bin/gnome-shell | grep 'WorkLens: capture'`) to judge whether it stutters the desktop.
3. **Transparency.** The pixbuf is RGBA and the JPEG is flattened onto white. Check that windows with client-side shadows or transparent margins look acceptable, and that JPEG encoding works at all on your distribution (gdk-pixbuf with glycin or the classic loaders).
4. **Cursor.** Run `target/release/worklens probe gnome --minutes 2 --include-cursor --scale 100`, keep the pointer over the focused window for a minute, then move it off the window for a minute. With the pointer over the window, the cursor tip in the JPEG lands where the pointer was; with it outside, no cursor is drawn. Check at 100% and at HiDPI scaling.
5. **Unusual windows.** Capturing a minimised window, a window on another workspace, or a fullscreen game gives a refusal (`error.Hidden`) or a failed capture (`error.Backend`, with a `WorkLens: capture failed: ...` journal line), never a crash of gnome-shell.
6. **WorkLens window class.** Open the WorkLens app window, then in Looking Glass run `global.display.focus_window.get_wm_class()`. It must be exactly `com.nadelacruz.worklens`, otherwise the window is not hidden automatically. If it prints something else, write down the actual value; the app window class has to be changed to match.
7. **Windows with no class.** With a probe running `--print-events`: with nothing focused (desktop, or the overview) it prints `event Focus none`, and captures count as `error.NoFocus`. A focused window that has no class (some XWayland or transient windows) prints `event Focus hidden=true reason=no_class`, and captures count as `error.Hidden`.
8. **Focus tracking.** With `target/release/worklens probe gnome --minutes 10 --print-events` running in a second terminal: a browser tab switch prints a new `event Focus hidden=false` line. Two identical consecutive focus states are collapsed into one line. Switching between two hidden apps (add two classes to `hidden-apps` first, with item 12's picker or `gsettings --schemadir "$S" set ...`) prints nothing after the first `event Focus hidden=true reason=app`.
9. **Lock.** With `target/release/worklens probe gnome --minutes 10 --print-events --interval-ms 5000` running (a capture every 5 s): locking prints `event Session Locked` once and unlocking prints `event Session Unlocked` once, followed by an `event Focus ...` line. The extension stays enabled while locked. The panel icon is hidden and its menu closed on the lock screen. Captures while locked count as `error.Hidden`. Then stop it and run `target/release/worklens probe gnome --minutes 1 --pick`; when the "Click the window to hide" notification shows, lock the screen without clicking a window, then unlock: the probe prints `pick error Timeout`.
10. **Idle.** Set the threshold to 1 minute (`gsettings --schemadir "$S" set org.gnome.shell.extensions.worklens idle-threshold-minutes 1`) and run `target/release/worklens probe gnome --minutes 10 --print-events`. `event Session Idle` is printed after a minute without input and `event Session Active` on the first input afterwards, every idle period, not just the first. Changing the setting takes effect without disabling the extension.
11. **Panel.** Run `target/release/worklens probe gnome --minutes 2 --print-events --status paused --label "Probe paused"`. The icon is recoloured to match light and dark themes. The status line in the menu reads "Probe paused" and is greyed out. The pause item reads "Resume". Clicking each menu item prints `tray PauseResume`, `tray StopSummarize`, `tray Open` and `tray Quit` (the probe does not act on them). Repeat with `--status recording --label "Probe recording"` (the item reads "Pause"), `--status idle` and `--status degraded`, and check the icon of each. When the probe exits the panel says "WorkLens is not running".
12. **Window picker.** Run `target/release/worklens probe gnome --minutes 1 --pick`. The notification "Click the window to hide" shows. Clicking another window prints `pick <its class>`, and the class is added to `hidden-apps` (see item 23). Clicking the WorkLens window, or a window with no class, keeps waiting. Run it again and click nothing: after 30 s it prints `pick error Timeout`. Run it again and, while it waits, start a second `target/release/worklens probe gnome --minutes 1 --pick` in another terminal: the first prints `pick error Timeout`. Remove the test classes from `hidden-apps` afterwards.
13. **Pairing.** Pairing works with the 0600 pair file (the probe's `worklens: link status Paired`). With a probe running, check from another terminal that an unpaired program is refused (each `gdbus call` is a new, unpaired connection):

    ```
    gdbus call --session --dest org.gnome.Shell.Extensions.WorkLens --object-path /org/gnome/Shell/Extensions/WorkLens --method org.gnome.Shell.Extensions.WorkLens.Pair wrong-token
    gdbus call --session --dest org.gnome.Shell.Extensions.WorkLens --object-path /org/gnome/Shell/Extensions/WorkLens --method org.gnome.Shell.Extensions.WorkLens.CaptureFocused wrong-token false 60 70
    gdbus call --session --dest org.gnome.Shell.Extensions.WorkLens --object-path /org/gnome/Shell/Extensions/WorkLens --method org.gnome.Shell.Extensions.WorkLens.CaptureWindow wrong-token 0 false 60 70
    gdbus call --session --dest org.gnome.Shell.Extensions.WorkLens --object-path /org/gnome/Shell/Extensions/WorkLens --method org.gnome.Shell.Extensions.WorkLens.PickWindow wrong-token
    gdbus call --session --dest org.gnome.Shell.Extensions.WorkLens --object-path /org/gnome/Shell/Extensions/WorkLens --method org.gnome.Shell.Extensions.WorkLens.SetStatus wrong-token idle ''
    ```

    `Pair` returns `(false,)` (wrong token). The other four fail with `org.gnome.Shell.Extensions.WorkLens.Error.AccessDenied`, and the journal shows a warning for each with the caller's bus name (`:1.<n>`) and no token. When the probe exits, the pairing is released and the panel says "WorkLens is not running". With `target/release/worklens probe gnome --minutes 5 --print-events` running, `gnome-extensions disable worklens@nadelacruz-00.github.io` then `enable` prints `event ExtensionGone`, then `event ExtensionBack` and `event Link Paired` (the probe paired again). Meanwhile `gdbus monitor --session --dest org.gnome.Shell.Extensions.WorkLens`, an unpaired client, sees no `FocusChanged` (details in item 21; `dbus-monitor` sees everything by design and is no test of this).
14. **Pair file location.** The pair file is `$XDG_DATA_HOME/gnome-shell/worklens/pair` (default `~/.local/share/gnome-shell/worklens/pair`), mode 0600, in a directory with mode 0700 (`stat -c '%a %n' <path>`). The app and the extension must agree on the same path.
15. **Owner check.** The app refuses to pair if `org.gnome.Shell.Extensions.WorkLens` is not owned by gnome-shell's own connection. To see it: `gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.GetNameOwner org.gnome.Shell.Extensions.WorkLens` should return the same unique name as for `org.gnome.Shell`.
16. **Settings schema.** The installed extension loads its settings (no schema error in the journal) on the GNOME version you run. The zip carries a compiled schema because GNOME 50 needs it and `gnome-extensions pack` does not ship one.
17. **Bus name.** The extension owns `org.gnome.Shell.Extensions.WorkLens` without forcing it. If another program already holds the name, the journal shows a warning and the extension does not take the name over.
18. **No screenshot shield.** `Main.screenShield` can be null in some sessions (the extension guards for it). Not something you can force; note it only if you see a related error.
19. **Capture cost at 4K.** With a 3840x2160 window focused, run `target/release/worklens probe gnome --minutes 2` (defaults 60/70), then `target/release/worklens probe gnome --minutes 2 --scale 100 --quality 95`, switching focus to the window a few times in each run. Read the time per capture from the `WorkLens: capture <bytes> B in <ms> ms` journal lines and from `capture_ms` in each summary. Note any frame drop or stutter while it runs.
20. **Cursor scale on HiDPI.** At 200% (and 125% or 150% if available), run `target/release/worklens probe gnome --minutes 1 --include-cursor --scale 100` with the pointer over the focused window, and check the size and tip position of the cursor in the JPEGs.
21. **Signals reach the app only.** With `target/release/worklens probe gnome --minutes 5 --print-events` running, start `gdbus monitor --session --dest org.gnome.Shell.Extensions.WorkLens` in another terminal and switch between windows. The probe prints `event Focus ...` lines; `gdbus monitor`, an ordinary unpaired client, shows no `FocusChanged` (nor any other WorkLens signal). `dbus-monitor` is not a valid check here: it becomes a bus monitor and sees all traffic by design.
22. **Re-announce after pairing.** Run `sleep 20; target/release/worklens probe gnome --minutes 2 --print-events`, lock the screen within the 20 s, wait a minute, then unlock. Right after `event Link Paired`, the output shows `event Session Locked` and `event Session Active` (or `Idle`), and no focus line until the unlock. For idle: with the threshold at 1 minute (item 10), run `sleep 90; target/release/worklens probe gnome --minutes 2 --print-events` and touch nothing for the 90 s: `event Session Idle` follows `event Link Paired`.
23. **Picker hides the app.** Run `target/release/worklens probe gnome --minutes 2 --pick --print-events` and click a test app. The probe prints `pick <class>`; the class appears in `gsettings --schemadir "$S" get org.gnome.shell.extensions.worklens hidden-apps`. Focusing that app again prints `event Focus hidden=true reason=app`. Then run `sleep 15; target/release/worklens probe gnome --minutes 1 --pick` and lock the screen within the 15 s: the pick is refused on the lock screen and prints `pick error Hidden`. Remove the test class from `hidden-apps` afterwards.
24. **Title debounce.** With a probe running `--print-events`: title changes are sent after the title has been stable for 1 s (trailing debounce). A window whose title changes continuously, for example a terminal running `watch -n0.1 date` with title updates, prints nothing until it pauses for 1 s. Alt-tab still prints an `event Focus` line immediately.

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
