# Browser latency probe

> **Linux record (GNOME on Wayland, before the macOS port).** The steps and results below are for the removed GNOME backend. For macOS, use `docs/probes/macos-manual.md`.

The privacy gate trusts a browser event (the active tab's URL and title) only when it arrives within 500 ms of the window focus. This page measures how long events really take from the extension to the app, in Chromium and in Zen/Firefox, including after the browser has been idle long enough for its extension worker to go to sleep. The result is `browser_focus_latency_ms`, line 3 of [gnome-capture.md](gnome-capture.md).

## Fields

### browser_focus_latency_ms

The 95th percentile (nearest rank) of `host_ts_minus_ext_ts`, in milliseconds, over the live messages of the run: the delay between the extension's timestamp on a focus or blur and the moment the app's listener received it. Messages a host replays from its buffer when it connects are not live (they waited for the connection, not for the pipeline) and are left out. Record the worst browser's p95.

The probe starts its clock at the extension's timestamp, so it does not see the browser's own delay between the OS focus change and the extension's `onFocusChanged`/`onActivated` event, which the gate does pay (its wait starts at the shell focus). The real margin is therefore somewhat smaller than `500 - p95`. To estimate the browser's share, run `worklens probe gnome --minutes 10 --print-events` in a second terminal during the run and compare its focus times with the browser lines, or simply keep a margin of 100 ms or more.

### Retune rule

If p95 is above 500 ms, the gate window is too tight for that browser: retune the gate window: `WAIT_MS` (500 ms) and `SKEW_MS` (100 ms) in `crates/core/src/events/gate.rs` (raise `WAIT_MS` just above the measured p95 and re-run), and do not ship the old value.

## What the probe does

`worklens probe browser --seconds <n>` binds the app's event socket (`$XDG_RUNTIME_DIR/worklens/events.sock`) itself and listens, so the app must not be running. If the app owns the socket the probe exits with code 1 and a message; it never removes or takes over another instance's socket.

A browser's native host retries the socket every 5 s, so it connects up to 5 s after the probe starts. On stderr the probe notes each host that connects, with how many buffered events it is about to replay, and each that leaves:

```
worklens: host connected: browser=<family> replaying=<n>
worklens: host disconnected
```

Right after connecting, the host asks the extension to resync, and the extension re-reports its current tab with a fresh timestamp: that is the first live line, a fresh baseline that also shows the whole pipeline works. On stdout the probe prints one line per message. A live message:

```
host_ts_minus_ext_ts=<ms> kind=<focus|blur> browser=<family>
```

a replayed one (an event from before the host connected, flushed from its buffer; no latency):

```
replayed kind=<focus|blur> browser=<family>
```

and at the end a summary line, whose percentiles cover live messages only:

```
messages=<live> replayed=<n> latency_ms_p50=<n> latency_ms_p95=<n>
```

Lines carry no URL, title, profile name or token. `host_ts` is the time the probe received the message; a negative latency (the clocks disagree) counts as 0 in the summary. Ctrl-C ends the run early, prints the summary and exits 130.

The probe reads the raw events, so pairing approval is not needed to measure latency. Until the app's Privacy view for approving a browser profile exists, this is the only flow: the extension sends events once the profile is named and marked as work (step 4), and the probe receives them without any approval.

## Procedure

Do this once per browser, on the machine with the real browsers. Quit the WorkLens app first.

1. Build and install the host:

   ```
   cargo build --release -p worklens-cli
   target/release/worklens browser-helper install
   target/release/worklens browser-helper status
   ```

   `status` must say `installed` for the browser under test. This writes `~/.local/bin/worklens-browser-host` and one manifest per detected browser.

2. Build the extension:

   ```
   cd extensions/browser
   COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2 ci
   COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2 run build
   ```

3. Load it.
   - Chromium: open `chrome://extensions`, switch on Developer mode, choose "Load unpacked" and pick `extensions/browser/dist/chromium`. The id must be the one in `extensions/browser/EXTENSION_ID`.
   - Zen or Firefox: open `about:debugging#/runtime/this-firefox`, choose "Load Temporary Add-on" and pick `extensions/browser/dist/firefox/manifest.json`. The xpi is unsigned (signing is pending), so a temporary add-on is the only way, and it is gone when the browser quits.

4. Name the profile as work. Open the extension's options page (Chromium: the extension's Details, then Extension options; Firefox/Zen: `about:addons`, WorkLens, Preferences). Enter the profile name `work`, tick "This is my work profile" and Save. The extension sends nothing before this step.

5. Start the probe in a terminal for the 5-minute run, and wait for `host connected` on stderr (up to 5 s; switch to the browser once if it does not come, which starts the host) before doing anything else:

   ```
   target/release/worklens probe browser --seconds 300 | tee browser-latency-<browser>-active.txt
   ```

   The first stdout line after `host connected` is the extension's resync answer. Any `replayed` lines are events from before the probe started; they are not measured.

6. For the rest of the 5 minutes, keep switching: click between at least two browser windows and a non-browser window, switch tabs, and open and close a tab. Aim for at least 30 focus/blur events. Do not touch the extension options.

7. Note the summary line. Then the idle case, inside one long run so the host stays connected and nothing is buffered:

   ```
   target/release/worklens probe browser --seconds 900 | tee browser-latency-<browser>-after-idle.txt
   ```

   Wait for `host connected`, focus the browser once, then move the focus to the terminal (or another non-browser window) and leave the browser untouched for 10 minutes. Then focus the browser window as the first action, and stop the probe with Ctrl-C a few seconds later. The last live `kind=focus` line is the after-idle measurement; it is the number that matters most. What "idle" means differs by browser:

   - **Chromium (and Brave, Chrome).** The MV3 service worker does not sleep while its native port is open (Chrome 105 and later), and the extension keeps the port open while the profile is a work profile. This run therefore measures the extension idle with the native port open, not a cold worker start.
   - **Firefox and Zen.** The background is a non-persistent event page that Firefox may suspend when idle. If it does, the port closes and the host exits: the probe prints `host disconnected` during the idle period, and on the first focus the page wakes, reconnects, a new host connects (`host connected`) and the focus arrives as a live line. That line then includes the wake and the host start, which is the cold case the gate has to tolerate. Note whether `host disconnected` appeared, and after how many minutes.

8. Record `browser_focus_latency_ms=<p95>` (the larger of the active run's p95 and the after-idle measurement) on line 3 of `docs/probes/gnome-capture.md` and fill in the results below. If p95 is above 500 ms, apply the retune rule above.

9. Repeat for the other browser. When finished: `target/release/worklens browser-helper uninstall`, and remove the extension from each browser.

## Verify

Things the automated tests could not check; tick each one and note what you saw.

- [ ] Zen's native-messaging path. The installer writes `~/.zen/native-messaging-hosts/`, which is unverified (only community evidence). Run the procedure in Zen: if no events arrive but `status` says `installed`, find the directory Zen really reads and fix the installer.
- [ ] The browser name the wrapper passes. The probe's `browser=<family>` must be `zen` in Zen, `firefox` in Firefox, `chromium` in Chromium and `brave` in Brave. The gate only lets an event authorise a window of the same family.
- [ ] Window-title suffixes of LibreWolf, Waterfox, Floorp and Firefox Developer Edition: note the exact title suffix each shows (for example ` - LibreWolf`, with the dash it uses), so the title matcher can be checked against them.
- [ ] A private window sends a blur: focus a private/incognito window and see `kind=blur`, not a focus with its URL.
- [ ] A devtools window sends a blur: focus a detached devtools window and see `kind=blur`.
- [ ] Chromium-family window titles with two or more profiles. Create a second profile in Chromium (and Brave, and Chrome where installed), open a window in each, and read each window's title in Looking Glass (`global.display.focus_window.get_title()`). Does Chromium add a profile segment (for example `Docs - Work - Chromium`)? Ruling S3 tolerates one extra segment only for the Firefox family, so a Chromium profile segment would deny every work window: if you see one, report it with the exact format.
- [ ] Incognito/private window titles. Note the exact title of a private window in each browser (for example ` - Chromium (Incognito)` or ` — Mozilla Firefox Private Browsing`), so the title matcher can be checked against it.
- [ ] A PWA in a non-default profile. Install a site as an app (Chromium: "Install page as app") from the second profile, open it, and read its class in Looking Glass (`global.display.focus_window.get_wm_class()`). It should look like `chrome-<32 letters>-Profile_1` (or `chromium-…`, `brave-…`); the gate treats that shape as a PWA with no browser family (fail closed). Record the exact class.
- [ ] `web-ext lint` on the Firefox build: `npx web-ext lint --source-dir extensions/browser/dist/firefox`; record any errors or warnings.

## Results

```
date:
machine / kernel:
app commit:

chromium version:
  active run:      messages=  replayed=  latency_ms_p50=  latency_ms_p95=
  after-idle run:  first focus after idle (ms)=   host disconnected during idle: yes / no
zen version:
  active run:      messages=  replayed=  latency_ms_p50=  latency_ms_p95=
  after-idle run:  first focus after idle (ms)=   host disconnected during idle: yes / no (after   min)

browser_focus_latency_ms=
retune needed (p95 > 500 ms): yes / no

verify checklist notes:
  zen native-messaging path:
  browser names seen:
  title suffixes (librewolf / waterfox / floorp / firefox developer edition):
  chromium-family titles with two profiles (chromium / brave / chrome):
  private window titles:
  pwa class in a non-default profile:
  private window:
  devtools window:
  web-ext lint:
```
