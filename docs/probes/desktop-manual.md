chrome_wayland=pending chrome_xwayland=pending double_click_maximise=pending edge_resize=pending

> **Linux record (GNOME on Wayland, before the macOS port).** The steps and results below are for the removed GNOME backend. For macOS, use `docs/probes/macos-manual.md`.

close_routing=partial no_tray_modal=pending exit_paths=pending tray=partial own_wm_class=pending second_launch=pending hidden_window_returns=pending
startup=pass dialogs=pending modal_focus=pending layout=pending screenshots=pending suspend_wake=pending suspend_timed_pause=pending lock_unlock=partial
reduced_motion=pending idle_cpu_pct=pending orca=pending inspector_release=pending browser_latency=pending extension_reenable=partial openrouter_link=pending crash_lost_frames=pending
s6b_reinstall=partial s6b_orca=pending s6b_zen_step4=pending s6b_picker=partial s6b_picker_extension_off=pending s6b_unhide=pending s6b_hidden_restart=pending s6b_helper_install=pending s6b_helper_status=pending s6b_copy_html=partial s6b_copy_plain=pending s6b_copy_fallback=pending s6b_export=partial s6b_calendar_today=pending s6b_cap_lower=pending s6b_cap_raise=pending s6b_screenshots=pending

# Desktop shell manual checklist

Lines 1 to 5 of this file are the results of the checks below. Each one needs a real GNOME session, a screen, the WorkLens GNOME Shell extension and a browser, so none of it runs in the test suite (the tests cover the same logic against fakes). Replace each `pending` with `pass`, `fail` or a value, and put notes under [Results](#results). `partial` means the main promise held but some sub-checks of that step were not done yet; the notes say which.

Related probes, run in the same session:

- [gnome-capture.md](gnome-capture.md): the extension, capture and the panel against the probe. Its line 2, `tauri_dev=`, is recorded from step 1 below.
- [browser-latency.md](browser-latency.md): browser event latency, run as section 10 below.

## Before you start

Prerequisites: GNOME Shell on Wayland, the WorkLens extension installed, enabled and showing `State: ACTIVE` (gnome-capture.md, step 1), the WebKitGTK and Tauri build dependencies, and a Rust toolchain. Commands run from the repository root unless a step says otherwise. `npm` below means `COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2`.

Quickest: `scripts/dev-up.sh` builds and starts everything for a debug run (see the README); the steps below build the release app instead. Make sure `rustc --version` is 1.95 or newer (rustup's `~/.cargo/bin` first on `PATH`).

Build once:

```
cargo build -p worklens-cli --release
cd apps/desktop
COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2 ci
COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2 run tauri build -- --no-bundle
cd ../..
```

The release app is `target/release/worklens-desktop` (if your build names it differently, `ls target/release` and use the WorkLens binary). The debug app is started with `npm run tauri dev` in `apps/desktop`.

**Throwaway data directory.** The dialog checks in section 2, and only those, run WorkLens with a throwaway data directory: a new directory under `/tmp`, passed as `XDG_DATA_HOME=/tmp/<name>`, that you delete at the end of the step. That keeps them away from your real WorkLens data in `~/.local/share/worklens`. Every other section uses your normal data directory (no `XDG_DATA_HOME`): the app also finds the extension's pair file under `XDG_DATA_HOME`, so with a throwaway one it cannot pair and stays degraded. Quit WorkLens before starting a second copy: only one instance runs per login (it holds a socket in `$XDG_RUNTIME_DIR/worklens`).

To find the app's process: `pid=$(pgrep -n -x worklens-desktop)`. The webview runs in child processes: `pgrep -d, -P "$pid"`.

## 1. Startup and window creation

1. In `apps/desktop`, run `COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2 run tauri dev`. One window titled WorkLens opens at about 1440 by 900, with no system title bar: the WorkLens header (status pill, date, cost pill, gear, minimise and close glyphs) is the top of the window. No maximise glyph. Record `tauri_dev=pass` (or `fail` with the error) on line 2 of gnome-capture.md, and `startup=` here.
2. The status pill reads "Connecting extension…" for up to 2 seconds, then "Idle".
3. Shut it down with the close glyph (idle: the app quits; see section 4).

## 2. Pre-webview dialogs

Each of these shows a small native dialog before any WorkLens window exists, and the process exits when you dismiss it (the dialog's own callback exits). Record `dialogs=` as pass only if all three behave.

1. **Already running.** A second launch asks the first to show its window and exits; the dialog is only the fallback when the first does not answer. Record `second_launch=` for a to c, and `dialogs=` (with steps 2 and 3) for c.

   a. Start `target/release/worklens-desktop` and wait for its window. Minimise it, then in another terminal run `target/release/worklens-desktop; echo "exit=$?"`. The first window comes back to the front, focused; the terminal prints "WorkLens is already running." and `exit=0`; no dialog and no second window.
   b. Start a recording in the first window and close it (it hides to the panel). Run `target/release/worklens-desktop; echo "exit=$?"` again: the hidden window shows again, still recording; `exit=0`. Stop & Summarize, then quit it from the window.
   c. **Fallback dialog.** With nothing recording, start the first instance again, then freeze it so it cannot answer: `kill -STOP "$(pgrep -n -x worklens-desktop)"`. Run `target/release/worklens-desktop; echo "exit=$?"`: after about 2 seconds the dialog "WorkLens is already running." shows. Click OK: `exit=0`. While it is frozen, GNOME may offer "WorkLens is not responding" with Force Quit or Wait: pick Wait. Unfreeze the first with `kill -CONT "$(pgrep -n -x worklens-desktop)"`: it then handles the queued show request and brings its window to the front, which is expected. Quit it.
2. **Couldn't start.** With WorkLens not running, in a throwaway data directory whose `worklens` folder cannot be opened:

   ```
   mkdir -p /tmp/wl-locked/worklens
   chmod 000 /tmp/wl-locked/worklens
   XDG_DATA_HOME=/tmp/wl-locked target/release/worklens-desktop; echo "exit=$?"
   chmod 700 /tmp/wl-locked/worklens && rm -r /tmp/wl-locked
   ```

   The dialog starts with "WorkLens couldn't start:" followed by the reason. After OK the terminal prints `exit=1`.
3. **Database too new.** With WorkLens not running (needs the `sqlite3` command), in a throwaway data directory (never your real database):

   ```
   XDG_DATA_HOME=/tmp/wl-new target/release/worklens-desktop
   ```

   Quit it with the close glyph once its window shows (this creates the database), then:

   ```
   sqlite3 /tmp/wl-new/worklens/worklens.db 'PRAGMA user_version = 99;'
   XDG_DATA_HOME=/tmp/wl-new target/release/worklens-desktop; echo "exit=$?"
   rm -r /tmp/wl-new
   ```

   The dialog reads "Update WorkLens or restore worklens.db.bak-" followed by a number. After OK the terminal prints `exit=1`.

## 3. Window chrome

Do this whole section twice: on Wayland (the default) and on Xwayland, by starting the app with `GDK_BACKEND=x11 target/release/worklens-desktop`. Record `chrome_wayland=` and `chrome_xwayland=`.

1. **Drag.** Press and drag on an empty part of the header: the window moves. Also drag starting on the date text, on the status pill text and on the cost pill text: each moves the window. Pressing a glyph (gear, minimise, close) never starts a drag.
2. **Double-click maximise.** Double-click an empty part of the header: the window maximises; double-click again: it restores. Record `double_click_maximise=`. If it does not toggle on this WebKitGTK, record `fail` and the WebKitGTK version (`pkg-config --modversion webkit2gtk-4.1`): the fix is a double-click handler on the header calling `toggleMaximize()`.
3. **Edge resize.** The app calls `getCurrentWindow().startResizeDragging(direction)` (`@tauri-apps/api` 2.12.4; directions `North`, `South`, `East`, `West`, `NorthEast`, `NorthWest`, `SouthEast`, `SouthWest`) from 6 px zones on the window's edges and corners. Hover each of the four edges and four corners: the cursor changes to the matching resize arrow, and dragging resizes from that edge or corner. The window never goes below 1024 by 700. Record `edge_resize=` (note any zone that does not work, and whether it differs between Wayland and Xwayland).
4. **Super+drag.** Hold Super and drag anywhere in the window: GNOME moves it. Super+Up and Super+Left/Right tile it as for any window.
5. **Minimise.** The minimise glyph minimises; the window comes back from the dash or Alt+Tab.

## 4. Close routing and exit paths

The first-close toast shows once per machine; WorkLens remembers it in its settings. If you have already seen it, you can re-arm it by editing your real database (needs the `sqlite3` command).

> **Warning:** this edits your real WorkLens database. Quit WorkLens first (`pgrep -x worklens-desktop` must print nothing), back the database up, and only then run the update. If anything looks wrong afterwards, quit WorkLens and copy the backup back over `worklens.db`.

```
pgrep -x worklens-desktop || echo "not running: OK"
cp ~/.local/share/worklens/worklens.db ~/.local/share/worklens/worklens.db.manual-backup
sqlite3 ~/.local/share/worklens/worklens.db "UPDATE settings SET value = json_set(value, '$.closeToastShown', json('false')) WHERE key = 'app';"
```

Then start `target/release/worklens-desktop`. When the section is done you can delete `worklens.db.manual-backup`. Record `close_routing=` for steps 1 to 4.

1. **While recording, first close.** Start a recording (Ctrl+Shift+S). Press the close glyph. A toast "WorkLens keeps recording in the background" appears, and about 1.5 seconds later the window hides. The panel icon still shows recording, and its menu's first line reads "WorkLens · Recording" and the elapsed time. `pgrep -x worklens-desktop` still prints a process id.
2. **Reopen, close again.** Open the panel menu and pick "Open WorkLens": the window comes back, focused. Close it again with Alt+F4: it hides at once, no toast. Open it again and press Ctrl+W: it hides at once. Glyph, Alt+F4 and Ctrl+W behave the same.
3. **While summarising.** Reopen the window, record a few minutes of work, then Stop & Summarize (Ctrl+Shift+S) and close the window while the status pill reads "Summarising": the window hides; the draft still arrives (reopen and look).
4. **While idle.** With nothing recording (status pill "Idle"), close the window with the glyph, then start the app again and use Alt+F4, then again with Ctrl+W: each time the process ends (`pgrep -x worklens-desktop` prints nothing) and the panel says WorkLens is not running.
5. **No tray: the modal.** Start a recording, then `gnome-extensions disable worklens@nadelacruz-00.github.io`. The status bar reads "Extension not running" and the status pill "Degraded". Close the window (glyph): a dialog "Stop session and quit?" appears, with the text "Recording stops now. Frames not yet summarised stay encrypted until you open WorkLens again." and the buttons "Keep recording" and "Stop and quit". "Keep recording" closes the dialog and the window stays. Close again and pick "Stop and quit": the app exits. Run `gnome-extensions enable worklens@nadelacruz-00.github.io` afterwards. On the next launch a "frames waiting encrypted" notice may show; that is expected. Record `no_tray_modal=`.
6. **Other exits.** Each of these must end the recording cleanly, with no "Frames from … were lost" notice on the next launch. An exit waits at most 10 seconds for the session to close; a second SIGTERM or Ctrl+C while it is still closing ends the process at once (exit code 130). Record `exit_paths=`.
   - The panel menu's Quit while recording.
   - `kill -TERM "$(pgrep -n -x worklens-desktop)"` while recording.
   - Ctrl+C in the terminal running `npm run tauri dev`, while recording.
   - Logging out of GNOME while recording.

## 5. GNOME tray against the real app

The probe exercised the panel with a fake status (gnome-capture.md item 11). Here the app drives it. Record `tray=`.

1. **Menu.** Click the WorkLens panel icon. The menu has five items, top to bottom: the status line (greyed out), Pause or Resume, Stop & Summarize, Open WorkLens, Quit.
2. **Idle.** With nothing recording: the idle icon.
3. **Recording.** Start a recording: the recording icon; the status line reads "WorkLens · Recording 0m", then "WorkLens · Recording 1m" a minute later (it changes at most once a minute, a few seconds after the minute turns).
4. **Paused.** Pick Pause in the menu: the paused icon, "WorkLens · Paused", and the item now reads Resume. The app's status pill reads "Paused". Pick Resume: back to recording; switch to a browser tab and check the browser activity is recorded again.
5. **Degraded.**

   > **Warning:** locking the login keyring locks it for every app in your session, not just WorkLens: browsers, mail and chat clients that keep passwords there may ask for your login password or stop syncing until you unlock it. Make sure you know your login password, and unlock the keyring as soon as this step is done.

   While recording, lock the login keyring (Passwords and Keys, right-click Login, Lock): the status bar reads "Keystore locked; capture paused" and the panel shows the degraded icon. Unlock it again (right-click Login, Unlock, enter your login password): back to the recording icon within a few seconds.
6. **Summarising.** Pick Stop & Summarize: the status line reads "WorkLens · Summarising" until the draft arrives, then the idle icon.
7. **Open.** Hide the window (close while recording), then pick Open WorkLens: it shows and takes focus.
   **The tray going away.** Hide the window again (close while recording), then `gnome-extensions disable worklens@nadelacruz-00.github.io`: the panel icon goes and, within a second or two, the WorkLens window shows again on its own, with "Extension not running" in the status bar and the status pill reading "Degraded". Closing it now asks "Stop session and quit?" (pick "Keep recording"). Run `gnome-extensions enable worklens@nadelacruz-00.github.io`. Record `hidden_window_returns=`.
8. **Quit.** Pick Quit while recording: the app exits.
9. **CPU while hidden.** Start a recording, hide the window, then for 5 minutes:

   ```
   if pid=$(pgrep -n -x worklens-desktop); then kids=$(pgrep -d, -P "$pid"); top -d 5 -p "$pid${kids:+,$kids}"; else echo "WorkLens is not running"; fi
   ```

   (The webview runs in child processes; when there are none the command watches the app process alone. Quit `top` with `q`.) Every WorkLens process stays under 1 % CPU on average (the status dot stops pulsing while hidden). Record the highest average as `idle_cpu_pct=`.

## 6. WorkLens's own window is never recorded

WorkLens must hide its own window from its timeline and its captures, matched by its window class (Wayland app id). Record `own_wm_class=`.

1. Start the app and click into its window. Then open Looking Glass (Alt+F2, type `lg`, Enter) and run `global.display.focus_window.get_wm_class()` (Looking Glass does not take the window focus, so this names the WorkLens window). It must print exactly `com.nadelacruz.worklens`. If it prints anything else, record the real value here: the extension only hides windows of class `com.nadelacruz.worklens`, so otherwise WorkLens appears in its own timeline and screenshots.
2. Quit WorkLens, start it again, then start `target/release/worklens probe gnome --minutes 2 --print-events` in a terminal (the probe takes over the pairing from the app; restart the app afterwards). Click into the WorkLens window: the probe prints `event Focus hidden=true reason=self`.

## 7. Modal focus

Use the "Stop session and quit?" dialog from section 4 step 5 (extension disabled, recording). Record `modal_focus=`.

1. **Focus returns to the opener.** Press Tab until the "Costs" item in the side navigation has the focus ring, then press Ctrl+W. The dialog opens. Press Escape: the dialog closes and the focus ring is back on "Costs".
2. **Tab and Escape with focus on the page.** Open the dialog, then click on an empty part of the dialog's card so nothing inside has focus. Tab moves focus to a dialog button, and repeated Tab and Shift+Tab stay inside the dialog. Escape closes it.
3. **Backdrop click.** Open the dialog, Tab to "Stop and quit", then click the dimmed backdrop: the dialog stays and the focus stays on its button.
4. **Background unreachable.** With the dialog open, Tab through all of it: focus never reaches the header glyphs, the side navigation or the page. Clicking the header glyphs or the navigation does nothing.

## 8. Layout and screenshots

Size the window exactly from Looking Glass (focus WorkLens, Alt+F2, `lg`, Enter):

```
global.display.focus_window.move_resize_frame(true, 40, 40, 1440, 900)
```

Repeat with 1150 and 1024 as the width. Record `layout=` and `screenshots=`.

1. **Status bar under the header.** With a notice showing (for example the extension disabled: "Extension not running"), the status bar sits directly under the header, full width, above the navigation and the page.
2. **1440 px.** The side navigation shows names (Live Workspace, Privacy, Costs, Calendar) and the version at the bottom.
3. **1150 px.** The navigation is the 56 px icon rail; hovering an icon shows its name.
4. **1024 px.** The icon rail, and the page content stacks into one column.
5. **Screenshots.** Take one window screenshot at each of 1440, 1150 and 1024 px (Alt+Print Screen, or the screenshot tool's window mode), with a recording running and no private content visible. Attach the three to the S6a pull request.

## 9. Motion, accessibility and the inspector

1. **Reduced motion.** While recording, the status dot in the header pulses slowly. Turn on Settings, Accessibility, Reduce Animation (or `gsettings set org.gnome.desktop.interface enable-animations false`): the dot stops pulsing and stays solid, without restarting the app. Turn it back on (`gsettings set org.gnome.desktop.interface enable-animations true`): the pulse returns. Record `reduced_motion=`; a `fail` means WebKitGTK does not pass the setting to `prefers-reduced-motion`.
2. **Orca.** Start Orca (Super+Alt+S). Disable the extension (`gnome-extensions disable worklens@nadelacruz-00.github.io`): Orca reads "Extension not running" without the focus moving. Enable it again: the bar clears. Stop Orca with Super+Alt+S. Record `orca=`.
3. **Inspector only in debug builds.** In `npm run tauri dev` (debug), Ctrl+Shift+C or the context menu's Inspect Element opens the web inspector. In `target/release/worklens-desktop` (release), Ctrl+Shift+C does not open an inspector (it is the Copy for Email shortcut there) and the context menu has no Inspect Element. Record `inspector_release=`.

## 10. Browser latency

The browser probe needs the app's event socket, so it runs with WorkLens not running. Record `browser_latency=` here and the measured value on line 3 of gnome-capture.md.

1. Quit WorkLens (`pgrep -x worklens-desktop` prints nothing).
2. Follow [browser-latency.md](browser-latency.md) from the top, in Chromium and in Zen/Firefox, including its idle run.
3. Write the worst browser's p95 as `browser_focus_latency_ms=<value>` on line 3 of [gnome-capture.md](gnome-capture.md), and `pass` (p95 at most 500 ms) or `fail` as `browser_latency=` on line 4 of this file. A `fail` follows browser-latency.md's retune rule.

## 11. Sleep, lock, extension restart and crash in a real session

These are the promises the tests check only against fakes: work time restarts after a suspend, an unlock or an extension restart without you switching windows, the panel shows the right state after the extension comes back, and a crash is reported. Use your normal data directory and a recording of real work.

To read the timeline, open another terminal and set these once (the CLI was built in [Before you start](#before-you-start); the offset is your local time zone in minutes):

```
db=~/.local/share/worklens/worklens.db
tz=$(date +%z); off=$(( ${tz:0:1}1 * (10#${tz:1:2} * 60 + 10#${tz:3:2}) ))
target/release/worklens day --db "$db" --tz-offset-minutes "$off" | tail -n 5
```

The last command prints today's last rows, one `HH:MM–HH:MM  app  title` line each; run it whenever a step says "read the timeline".

**Delayed commands.** Several steps below run a command and then check that work time restarts *without* you switching windows. If you run the command in a terminal and then click into the editor, that click is itself a window switch and the step passes without testing anything. So each such command is started with a 10-second delay: run it in the terminal, then click into the editor straight away and keep your hands off the keyboard and mouse until the step says otherwise. The editor is focused when the command fires.

1. **Suspend while recording.**

   > **Warning:** this suspends the whole machine. Save your work in other apps first; network connections, calls and downloads in other apps drop while it sleeps.

   Start a recording and work in one window (an editor) for 2 minutes. Note the time, then in a terminal run `sleep 10; systemctl suspend` and click into the editor at once (see Delayed commands). Wait at least 2 minutes after it suspends, wake the machine, and unlock if asked. Do not touch the keyboard focus: stay in the same editor window, and do not Alt+Tab. Wait 1 minute, then read the timeline: the editor's row before the suspend ends at the suspend time, and a new editor row starts at the wake (or the unlock) and runs to now. A gap with no new row until you switch windows is a `fail`. Record `suspend_wake=`.
2. **Suspend across a timed pause.** (The same warning applies.) The timed-pause buttons arrive with the next update, so this step starts the pause from the web inspector of the debug build. Quit the release app, start `COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2 run tauri dev` in `apps/desktop`, start a recording and open the inspector (right-click, Inspect Element). In its Console run:

   ```
   window.__TAURI_INTERNALS__.invoke("pause_session", { untilMs: Date.now() + 60000 })
   ```

   The panel reads "WorkLens · Paused until HH:MM", one minute from now. In a terminal run `sleep 10; systemctl suspend` and click into the editor at once (see Delayed commands), and wake the machine at least 2 minutes after it suspends, so the pause ended while it slept. Stay in the editor without switching windows. Within a few seconds of the wake the status pill reads "Recording" and the panel shows the recording icon; after 1 minute the timeline shows a new editor row starting at the wake. Record `suspend_timed_pause=`.
3. **Lock and unlock.** While recording in the editor, lock the screen (Super+L), wait 2 minutes, unlock, and stay in the editor. After 1 minute the timeline shows the editor row ending at the lock and a new one starting at the unlock, without a window switch. Record `lock_unlock=`.
4. **Extension disabled and enabled while recording.**

   > **Warning:** while the extension is disabled the WorkLens panel icon is gone and nothing is recorded. Enable it again at the end of this step.

   Start a recording in the editor and hide the WorkLens window (close glyph). Then, in a terminal, run this and click into the editor at once (see Delayed commands):

   ```
   sleep 10; gnome-extensions disable worklens@nadelacruz-00.github.io
   ```

   - The WorkLens window shows again on its own (it was hidden to a panel icon that is gone), with "Extension not running" in the status bar and "Degraded" in the status pill. This window coming forward is expected.
   - In the terminal, run this and click into the editor at once (the same editor window as before):

   ```
   sleep 10; gnome-extensions enable worklens@nadelacruz-00.github.io
   ```

   - Keep your hands off the keyboard and mouse. Within a few seconds of the enable the status bar clears and the pill reads "Recording" again (glance at it without clicking).
   - The panel icon is back and shows recording (not idle). Do not open its menu yet.
   - Wait 1 minute without touching anything, then read the timeline: the editor row before the disable ends at the disable, and a new editor row starts at the enable. A new row only after you click somewhere is a `fail`.
   - Now open the panel menu: its first line reads "WorkLens · Recording" and the elapsed time.
   - Then pick Pause in the panel menu, disable and enable the extension again: the icon comes back as paused, with "WorkLens · Paused", and not idle. Pick Resume.

   Record `extension_reenable=` (all of the above).
5. **The "Open OpenRouter" link.** The link is on the "OpenRouter credits exhausted" notice, which shows when OpenRouter answers that the account has no credits. It needs an API key of an OpenRouter account with no credits left.

   > **Warning:** this replaces the API key WorkLens uses. Keep your real key at hand (in your password manager or the OpenRouter dashboard) to put it back at the end.

   Quit WorkLens. Store the empty account's key (`secret-tool` asks for it; nothing is echoed):

   ```
   secret-tool store --label='WorkLens OpenRouter API key' application com.nadelacruz.worklens item openrouter-api-key
   ```

   Start the app, record 2 minutes and Stop & Summarize. The status bar reads "OpenRouter credits exhausted · capture paused" with an "Open OpenRouter" button. Press it: your default browser opens `https://openrouter.ai/settings/credits`. Record `openrouter_link=`. Quit WorkLens and store your real key again with the same `secret-tool store` command.
6. **A crash while recording.**

   > **Warning:** this kills WorkLens without letting it save: the frames it held in memory (the last minutes of screenshots) are lost on purpose. Your timeline rows are kept.

   Start a recording, work in the editor for 3 minutes, note the time, then run `kill -9 "$(pgrep -n -x worklens-desktop)"`. Start `target/release/worklens-desktop` again. The status bar reads "Frames from HH:MM–HH:MM were lost; your events were kept", the range ending about when you killed it. Its "Dismiss" button clears it. Record `crash_lost_frames=`.

## 12. Desktop views (S6b)

These are the S6b promises the tests check only against fakes: the real sidecar, the real clipboard, the GTK file chooser, the GNOME extension's hidden-apps list and a screen reader. Use your normal data directory, a work profile in a supported browser and a recording of real work. Record each result on line 5 at the top.

To read the timeline for step 12, use the `worklens day` command from [section 11](#11-sleep-lock-extension-restart-and-crash-in-a-real-session) (the same `db`, `tz` and `off` variables).

**Delayed commands.** The same convention as section 11 applies: any step that runs a command and then checks that work time carries on *without* you switching windows starts the command with `sleep 10;` and you click into the editor straight away, because clicking into the editor from the terminal is itself a window switch.

1. **Reinstall the extension zip (interface 2) and log out and in.** Run `extensions/gnome-shell/pack.sh`, install the zip it prints (gnome-capture.md, step 1), then log out and back in; GNOME Wayland loads new extensions only at login. Start the release app and open Privacy: the hidden apps list is there (not "Needs the WorkLens GNOME extension.") and changing Settings, Capture, "Idle after" takes effect live (the extension reports the new threshold without a restart). Do this before the other steps in this section. Record `s6b_reinstall=`.
2. **Orca on the Live Workspace.** Start Orca (Super+Alt+S) and open Live Workspace.
   - Status bar: with the extension disabled (`gnome-extensions disable worklens@nadelacruz-00.github.io`), Orca reads "Extension not running" without the focus moving; enable it and the bar clears.
   - Evidence line: while recording, switch between a visible window, a hidden app and a browser window without a work profile. Orca reads the new "Last capture HH:MM · app" or "Hidden · reason" line each time, without interrupting what it is reading.
   - Batch progress: record two minutes, press Stop & Summarize. Orca reads "Summarising · batch N of M" as the count changes.
   - Feed: arrow through the activity list. A run of hidden windows is read as "N hidden windows, <app>", not as separate rows.
   - Press Tab through the page: the order is the header, the navigation, the session card, the offline task card, the feed, then the studio rail (reviewing mode: the studio, the session card, the timeline strip). Every control shows the accent focus ring.
   Stop Orca with Super+Alt+S. Record `s6b_orca=`.
3. **Zen work profile.** In Zen, open the WorkLens extension's options, name the profile and tick "This is my work profile". Within one 5 s poll, step 4 of the first-run checklist ("Name your work profile in Zen") turns green without you doing anything in WorkLens, and the pairing row appears under step 5. Record `s6b_zen_step4=`.
4. **The window picker.** In Privacy, press "Choose window to hide" and pick a window (for example the terminal).
   - While the picker is up, the status bar reads "Pick a window on screen…".
   - On return, a toast reads "<app> hidden" and the app is in the Hidden apps list; new windows of that app show as "Hidden app" rows in the feed (and its events stay out of the next report).
   - Record `s6b_picker=`.
5. **The picker with the extension disabled mid-pick.** Press "Choose window to hide", and while the picker is up run this in a terminal and click into the picker window at once (see Delayed commands):

   ```
   sleep 10; gnome-extensions disable worklens@nadelacruz-00.github.io
   ```

   Expect an error toast or inline error, and no "<app> hidden" toast. Enable the extension again afterwards. Record `s6b_picker_extension_off=`.
6. **Unhide reaches the extension.** Press Unhide on the app from step 4. It leaves the list, and `gsettings --schemadir ~/.local/share/gnome-shell/extensions/worklens@nadelacruz-00.github.io/schemas get org.gnome.shell.extensions.worklens hidden-apps` no longer lists it (it listed it after step 4). Windows of that app are recorded again. Record `s6b_unhide=`.
7. **Restart with a hidden browser.** Hide a browser in the picker (Zen, for example). Quit WorkLens, start it again and, before the extension has reconnected (do it within a few seconds, or start it with the extension disabled and enable it after), switch to a Zen tab with a distinctive title. After the extension reconnects, read the timeline (`worklens day`): that tab's title does not appear in any row, and the feed shows it as a "Hidden app" row. Record `s6b_hidden_restart=`.
8. **Install helper from Privacy and from Settings.** With the browser helper not installed (remove `~/.local/bin/worklens` and the browsers' `NativeMessagingHosts/*worklens*` manifests yourself first, or use a second user), press "Install helper" in Privacy: the strip changes to "Helper connected · <browser>" once the browser extension connects, and in a terminal `worklens browser-helper status --json` lists the browsers as installed. Repeat from Settings, Browser helper, on a browser reported as outdated ("Reinstall (helper outdated)"). Record `s6b_helper_install=` and `s6b_helper_status=`.
9. **Copy for Email into a mail client.** With a draft showing, press "Copy for Email" and paste into a mail client's compose window: headings and bullets keep their formatting (HTML). Paste into a plain-text editor: the text keeps the headings and dashes. The toast reads "Copied · saved as today's final" and the draft header shows "Finalized HH:MM · Unmark". Run this once on a Wayland session **with** a clipboard manager running and once **without** one. Record `s6b_copy_html=` and `s6b_copy_plain=`.
10. **Copy with no clipboard manager.** With no clipboard manager on a Wayland session (stop it, or use a clean session), press "Copy for Email": the "Couldn't reach the clipboard; copy from here" panel shows the report text selected, the draft is not marked final, and "Mark as sent" still works. Record `s6b_copy_fallback=`.
11. **Export Markdown through the GTK file chooser.** Press "Export Markdown": the GTK save dialog opens named `worklens-<day>.md`. Type a name without an extension: the saved file gets `.md` appended. Choose an existing file: the dialog asks before overwriting. After saving, the toast reads "Exported · saved as today's final". Record `s6b_export=`.
12. **Calendar today against `worklens day`.** Start a recording and work for 10 minutes. Open Calendar: today's column counts the running session (its open work block grows), and today's tracked hours match the sum of `worklens day` rows for today (read the timeline, section 11) to within a minute. Record `s6b_calendar_today=`.
13. **Spending cap.** In Costs, note this month's spend, and lower the cap below it (for example to $0.01) and press Save. While recording, capture pauses and the status bar reads "Spending cap reached · recording paused" with "Raise cap"; the evidence line reads "Capture paused · spending cap reached". Raise the cap above the spend: the bar clears and capture resumes. A capture pause for another reason (for example pause the session, or a locked keystore) is untouched by either change. Record `s6b_cap_lower=` and `s6b_cap_raise=`.
14. **Screenshots.** Take one window screenshot of each screen (Live Workspace in recording and reviewing mode, Privacy, Costs, Calendar, Settings) at 1440 and at 1024 px wide (Alt+Print Screen), with no private content visible, and attach them to the S6b pull request. Record `s6b_screenshots=`.

## Results

Fill in lines 1 to 5 at the top, then copy this table and the environment block into your notes (or below), one row per check. Result is `pass`, `fail` or `n/a`.

```
date:
uname -r:
gnome-shell --version:
webkit2gtk version (pkg-config --modversion webkit2gtk-4.1):
extension version (gnome-extensions info worklens@nadelacruz-00.github.io | grep -i version):
WorkLens commit (git rev-parse --short HEAD):
```

| Section | Check | Wayland | Xwayland | Note |
|---------|-------|---------|----------|------|
| 1 | `npm run tauri dev` starts and opens the window (`tauri_dev=` on gnome-capture.md line 2) |  | n/a |  |
| 1 | Window opens without system title bar |  | n/a |  |
| 2 | Second launch shows the running window, exit 0, no dialog |  | n/a |  |
| 2 | Second launch shows the hidden recording window |  | n/a |  |
| 2 | Frozen first instance: "already running" dialog, exit 0 |  | n/a |  |
| 2 | Couldn't start, exit 1 |  | n/a |  |
| 2 | Database too new, exit 1 |  | n/a |  |
| 3 | Drag (empty header, date, pills) |  |  |  |
| 3 | Glyphs never drag |  |  |  |
| 3 | Double-click maximise and restore |  |  |  |
| 3 | Edge resize, 4 edges and 4 corners |  |  |  |
| 3 | Super+drag and tiling |  |  |  |
| 3 | Minimise |  |  |  |
| 4 | Recording: first close toasts, then hides |  | n/a |  |
| 4 | Recording: glyph, Alt+F4, Ctrl+W hide at once |  | n/a |  |
| 4 | Summarising: close hides, draft arrives |  | n/a |  |
| 4 | Idle: glyph, Alt+F4, Ctrl+W quit |  | n/a |  |
| 4 | No extension: modal, Keep recording, Stop and quit |  | n/a |  |
| 4 | Tray Quit, SIGTERM, Ctrl+C, logout: no lost frames |  | n/a |  |
| 5 | Menu has five items |  | n/a |  |
| 5 | Icons: idle, recording, paused, degraded |  | n/a |  |
| 5 | Labels: Recording time, Paused, Summarising |  | n/a |  |
| 5 | Pause, Resume, Stop & Summarize, Open, Quit act |  | n/a |  |
| 5 | Hidden while recording: CPU under 1 % for 5 min |  | n/a |  |
| 5 | Hidden window comes back when the extension is disabled |  | n/a |  |
| 6 | wm_class is exactly com.nadelacruz.worklens |  | n/a |  |
| 6 | If not: the real wm_class printed (write it in Note; WorkLens will record itself until fixed) | n/a | n/a |  |
| 6 | Probe prints reason=self for the WorkLens window |  | n/a |  |
| 7 | Focus returns to the opener |  | n/a |  |
| 7 | Tab and Escape with nothing focused in the dialog |  | n/a |  |
| 7 | Backdrop click keeps focus in the dialog |  | n/a |  |
| 7 | Background unreachable while the dialog is open |  | n/a |  |
| 8 | Status bar directly under the header |  | n/a |  |
| 8 | 1440 full navigation, 1150 rail, 1024 rail and stacked |  | n/a |  |
| 8 | Three screenshots attached to the PR |  | n/a |  |
| 9 | Reduce Animation stops the pulse |  | n/a |  |
| 9 | Orca reads the status bar |  | n/a |  |
| 9 | Inspector only in the debug build |  | n/a |  |
| 10 | Browser latency p95 at most 500 ms (value on gnome-capture.md line 3) |  | n/a |  |
| 11 | Suspend while recording: new row at wake, no alt-tab |  | n/a |  |
| 11 | Suspend across a 1-minute timed pause: recording and a new row at wake |  | n/a |  |
| 11 | Lock and unlock: new row at unlock, no alt-tab |  | n/a |  |
| 11 | Extension disable: window shows, banner; enable: banner clears |  | n/a |  |
| 11 | Extension enable: same window resumes on the timeline |  | n/a |  |
| 11 | Extension enable: panel icon recording (and paused) again, not idle |  | n/a |  |
| 11 | "Open OpenRouter" opens the credits page |  | n/a |  |
| 11 | kill -9 then relaunch: "Frames from HH:MM–HH:MM were lost" |  | n/a |  |
| 12 | Reinstall the extension zip (interface 2) and log out and in; Privacy lists hidden apps and idle threshold changes apply live |  | n/a |  |
| 12 | Orca: status bar, evidence line, batch progress, folded hidden rows, tab order |  | n/a |  |
| 12 | Zen work profile named: checklist step 4 green within one 5 s poll |  | n/a |  |
| 12 | Picker: status bar while picking, "<app> hidden" toast, row hidden from now on |  | n/a |  |
| 12 | Extension disabled mid-pick: error, no "hidden" toast |  | n/a |  |
| 12 | Unhide reaches the extension's GSettings |  | n/a |  |
| 12 | Restart with a hidden browser before the extension reconnects: its tab titles stay out |  | n/a |  |
| 12 | Install helper from Privacy and from Settings; `worklens browser-helper status --json` |  | n/a |  |
| 12 | Copy for Email: HTML in a mail client, text in a plain editor, with and without a clipboard manager |  | n/a |  |
| 12 | Copy with no clipboard manager: fallback panel, not finalized, Mark as sent works |  | n/a |  |
| 12 | Export Markdown: GTK dialog, extension appended, overwrite prompt |  | n/a |  |
| 12 | Calendar today during a recording matches `worklens day` |  | n/a |  |
| 12 | Spending cap lowered below spend pauses capture; raised resumes; other pauses untouched |  | n/a |  |
| 12 | One screenshot per screen at 1440 and 1024 px for the S6b PR |  | n/a |  |

### Run 1: 2026-10-28 (first real session)

```
date: 2026-10-28
uname -r: 7.3.0-rc5-sm8750-themojoman-lab-43-pr-dual-pump (aarch64, Qualcomm GPU)
gnome-shell --version: (not recorded)
webkit2gtk version (pkg-config --modversion webkit2gtk-4.1): 2.52.6
extension version (gnome-extensions info worklens@nadelacruz-00.github.io | grep -i version): 0.1.0, State: ACTIVE
WorkLens commit (git rev-parse --short HEAD): efaa0c9 (v2/s8-release)
```

Started with `scripts/dev-up.sh` (Vite dev server plus `cargo run -p worklens-desktop`, debug build), normal data directory, Chromium work profile approved.

| Section | Check | Wayland | Note |
|---------|-------|---------|------|
| 1 | The app starts and opens the window | pass | Via the Vite dev server and `cargo run`, not `npm run tauri dev`. |
| 4 | Recording: close hides the window; the panel icon brings it back | partial | First-close toast, Alt+F4, Ctrl+W and the idle quit not checked yet. |
| 5 | Open WorkLens from the panel icon | partial | Menu items, icons, labels, Pause and Resume not checked yet. |
| 11 | Lock for a minute while recording: capture pauses and resumes, no crash | partial | The 2-minute lock and the row split at unlock not checked yet. |
| 11 | Extension disabled mid-session: "Extension not running", "Degraded"; enabled again: pairs again by itself | partial | Timeline continuity, panel icon state and the paused case not checked yet. |
| 12 | Reinstall the extension zip and log out and in; Privacy lists hidden apps | partial | The live idle threshold change not checked yet. |
| 12 | Picker: "<app> hidden" toast, app in Hidden apps, later rows "Hidden app" with no title | partial | The status bar while picking not checked yet. |
| 12 | Copy for Email into a mail client keeps headings and bullets; header gains "Finalized HH:MM · Unmark"; Unmark works | partial | Paste into a plain-text editor not checked yet. |
| 12 | Export Markdown through the save dialog | partial | Extension appended and the overwrite prompt not checked yet. |

Also passed in this run, outside the numbered steps:

- Start recording: the evidence line showed "Last capture HH:MM · <app>" within a minute; the feed filled; browser rows carried tab titles only for the approved profile.
- An offline task appeared in the feed straight away.
- Stop & Summarize showed "Summarising · batch k of n", then a draft. Client view: no clock times, every project of 15 minutes or more listed. Personal view: per-project durations plus Hidden and Away. The hidden app's title appeared nowhere.
- Regenerate twice quickly left one new draft; Copy was disabled while it ran.
- An edited Yesterday's Ref was used by the next Regenerate.
- Costs showed the month's spend with Recording and Summary rows.
- Settings → Diagnostics: counters rose; "Export diagnostics bundle" saved a zip.

Found while setting up (fixed or documented):

- A system Rust older than 1.95 on `PATH` fails the build: put `~/.cargo/bin` first (see the README).
- Starting the app with a different `XDG_DATA_HOME` from the GNOME session makes pairing fail ("Pairing failed; reinstall extension"), because the app and the extension then read different pair files. Use the normal data directory outside section 2.
- The desktop app crashed at start (segfault) on several launches right after the extension was first enabled. It started normally on later launches and the cause was not found; if it happens again, record a backtrace with `gdb -batch -ex run -ex 'thread apply all bt 25' --args target/debug/worklens-desktop`.
