# Browser latency probe

The privacy gate trusts a browser event (the active tab's URL and title) only when it arrives within 500 ms of the window focus. This page measures how long events really take from the extension to the app, in Chromium and in Zen/Firefox, including after the browser has been idle long enough for its extension worker to go to sleep. The result is `browser_focus_latency_ms`, line 3 of [gnome-capture.md](gnome-capture.md).

## Fields

### browser_focus_latency_ms

The 95th percentile (nearest rank) of `host_ts_minus_ext_ts`, in milliseconds, over the whole run: the delay between the extension's timestamp on a focus or blur and the moment the app's listener received it. Record the worst browser's p95.

### Retune rule

If p95 is above 500 ms, the gate window is too tight for that browser: retune the gate window: `WAIT_MS` (500 ms) and `SKEW_MS` (100 ms) in `crates/core/src/events/gate.rs` (raise `WAIT_MS` just above the measured p95 and re-run), and do not ship the old value.

## What the probe does

`worklens probe browser --seconds <n>` binds the app's event socket (`$XDG_RUNTIME_DIR/worklens/events.sock`) itself and listens, so the app must not be running. If the app owns the socket the probe exits with code 1 and a message; it never removes or takes over another instance's socket. For each message it prints one line:

```
host_ts_minus_ext_ts=<ms> kind=<focus|blur> browser=<family>
```

then a summary line:

```
messages=<n> latency_ms_p50=<n> latency_ms_p95=<n>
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

5. Start the probe in a terminal for the 5-minute run:

   ```
   target/release/worklens probe browser --seconds 300 | tee browser-latency-<browser>-active.txt
   ```

6. For the whole 5 minutes, keep switching: click between at least two browser windows and a non-browser window, switch tabs, and open and close a tab. Aim for at least 30 focus/blur events. Do not touch the extension options.

7. Note the summary line. Then the idle case: leave the browser untouched for 10 minutes with the probe not running (the extension's worker is asleep after that), then start a second run and focus the browser window as the first action:

   ```
   target/release/worklens probe browser --seconds 120 | tee browser-latency-<browser>-after-idle.txt
   ```

   The first event after starting the probe is the cold-start measurement; it is the number that matters most.

8. Record `browser_focus_latency_ms=<p95>` (the larger p95 of the two runs) on line 3 of `docs/probes/gnome-capture.md` and fill in the results below. If p95 is above 500 ms, apply the retune rule above.

9. Repeat for the other browser. When finished: `target/release/worklens browser-helper uninstall`, and remove the extension from each browser.

## Verify

Things the automated tests could not check; tick each one and note what you saw.

- [ ] Zen's native-messaging path. The installer writes `~/.zen/native-messaging-hosts/`, which is unverified (only community evidence). Run the procedure in Zen: if no events arrive but `status` says `installed`, find the directory Zen really reads and fix the installer.
- [ ] The browser name the wrapper passes. The probe's `browser=<family>` must be `zen` in Zen, `firefox` in Firefox, `chromium` in Chromium and `brave` in Brave. The gate only lets an event authorise a window of the same family.
- [ ] Window-title suffixes of LibreWolf, Waterfox, Floorp and Firefox Developer Edition: note the exact title suffix each shows (for example ` - LibreWolf`, with the dash it uses), so the title matcher can be checked against them.
- [ ] A private window sends a blur: focus a private/incognito window and see `kind=blur`, not a focus with its URL.
- [ ] A devtools window sends a blur: focus a detached devtools window and see `kind=blur`.
- [ ] `web-ext lint` on the Firefox build: `npx web-ext lint --source-dir extensions/browser/dist/firefox`; record any errors or warnings.

## Results

```
date:
machine / kernel:
app commit:

chromium version:
  active run:      messages=  latency_ms_p50=  latency_ms_p95=
  after-idle run:  messages=  latency_ms_p50=  latency_ms_p95=
zen version:
  active run:      messages=  latency_ms_p50=  latency_ms_p95=
  after-idle run:  messages=  latency_ms_p50=  latency_ms_p95=

browser_focus_latency_ms=
retune needed (p95 > 500 ms): yes / no

verify checklist notes:
  zen native-messaging path:
  browser names seen:
  title suffixes (librewolf / waterfox / floorp / firefox developer edition):
  private window:
  devtools window:
  web-ext lint:
```
