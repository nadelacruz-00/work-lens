# Troubleshooting

Each entry below is headed by the exact words WorkLens shows (placeholders such as `{need}` stand for the value filled in at run time). A test (`apps/desktop/src/troubleshooting.test.ts`) fails if a notice in `apps/desktop/src/copy.ts` has no heading here, so search this page for the text you saw.

Every entry says what probably happened, what WorkLens already did on its own, what you can do, and which line of `worklens doctor` confirms it. Run `worklens doctor` first when in doubt: it prints one line per check (`accessibility`, `screen-recording`, `keystore`, `browser-host`, `ipc-socket`, `database`), each marked ok, warn or fail, and exits non-zero only if a check fails. It only reads: it never asks for a permission, never connects to the socket and changes nothing. The permission checks report what macOS says about the `worklens` binary you ran; the app bundle has its own entries in System Settings, so read them as a hint when you run the CLI from a terminal. The keystore check reads item attributes in the login Keychain, never a secret, so it shows no prompt. The `browser-host` check gives the installed host 5 seconds to report its version and warns if it does not. With `--offline` the keystore check is skipped and reported as ok, and the `browser-host` check is a warning either way when no browser is found. To collect something to attach to a bug report, run `worklens doctor --bundle <file.zip>`: it writes a zip with the recent logs, redacted settings, versions and the doctor output. In the app, Settings → Diagnostics shows the live counters, the last 20 errors and each component's status, and Export diagnostics bundle writes the same zip (its `doctor.txt` holds the app's own component status instead of the CLI checks). Where no line applies, the entry says so.

Logs are JSON, one file a day, in `~/Library/Logs/WorkLens/worklens-YYYY-MM-DD.json` (the last 7 days are kept). Console.app lists them under Log Reports. They hold ids, error codes and counters, never frame contents, tokens, API keys, URL query strings or the titles of hidden windows.

## Status bar notices

### Bring the app to hide to the front…

Cause: you chose to hide an app by picking it. On macOS, the pick is the next app you bring to the front (click its window or its Dock icon, or use Cmd+Tab). This is a hand-off, not a fault.
Already done: the notice stays up while WorkLens waits. Capture does not wait for it.
You can: bring the app to hide to the front; from then on it is hidden. If no other app comes to the front within 20 seconds, the pick is cancelled and nothing is hidden.
Doctor: `accessibility` (the picker needs it).

### Keystore locked; capture paused

Cause: the login Keychain is locked, or you denied WorkLens access to its items, so WorkLens cannot read the key that encrypts waiting frames and your API key.
Already done: capture paused. WorkLens never writes frames unencrypted, and tries the Keychain again every 30 seconds.
You can: unlock the login Keychain (log in again, or unlock it in Keychain Access). If macOS asks if WorkLens may use its items, choose Always Allow. Then press Retry.
Doctor: `keystore`.

### Disk full; capture paused

Cause: a write failed because the disk holding the WorkLens database ran out of room.
Already done: capture is paused. While the notice is up WorkLens checks the free space every 30 seconds, and when about 200 MiB is free again it clears the notice and resumes capture by itself. A frame write that succeeds does the same.
You can: free some space, then press Retry to check right away.
Doctor: no line; check free space with `df -h ~`.

### Focus tracking stopped

Cause: the focus tracker in WorkLens stopped. macOS builds of WorkLens have no extension, so this notice is not expected; if it shows, it is a bug.
Already done: the open event was closed.
You can: quit and start WorkLens again, then attach `worklens doctor --bundle <file.zip>` to a bug report.
Doctor: no line.

### Accessibility permission needed · capture paused

Cause: WorkLens does not hold the Accessibility permission, so it cannot read which app and window have focus. macOS also removes the permission when a new, differently signed build replaces the app.
Already done: no focus events are recorded and nothing is captured. WorkLens checks the permission four times a second and clears the notice by itself when you grant it.
You can: open System Settings → Privacy & Security → Accessibility and turn on WorkLens (the "Open System Settings" button in the setup checklist goes there). If WorkLens is already on the list but the notice stays, remove it with the minus button and add it again.
Doctor: `accessibility`.

### Update WorkLens (need interface {need})

Cause: kept from the Linux build, where the GNOME extension could be older than the app. macOS builds have no extension, so this notice is not expected.
Already done: capture disabled.
You can: install the current WorkLens release.
Doctor: no line.

### Update WorkLens

Cause: as above, without an interface number.
Already done: capture disabled.
You can: install the current WorkLens release.
Doctor: no line.

### Degraded: grant Accessibility and Screen Recording in System Settings

Cause: WorkLens cannot read the focus or capture windows: the Accessibility permission, the Screen Recording permission, or both, are missing. It also shows for a moment at launch, before WorkLens has checked the permissions.
Already done: nothing is captured while it shows.
You can: open System Settings → Privacy & Security and turn on WorkLens under Accessibility and under Screen Recording. macOS asks you to quit and reopen WorkLens after you grant Screen Recording. If it was only a moment after launch, it goes away by itself.
Doctor: `accessibility`, `screen-recording`.

### Browser helper outdated

Cause: the native-messaging helper that links your work browser profile to WorkLens speaks a different protocol than this app, or is an older build of the same protocol.
Already done: if the app refused the helper's protocol, the helper cannot connect and browser windows stay hidden (they are not captured). If only its version differs, it stays connected and keeps working, and the notice is just a prompt to update.
You can: open Settings, Browser helper, and install the helper again.
Doctor: `browser-host`.

### Browser listener not running; browser windows stay hidden

Cause: the app's local socket for the browser helper is not accepting connections, so no browser window can be proven to belong to a work profile.
Already done: every browser window is treated as hidden. The helper keeps buffered messages (at most 1,000, dropping the oldest) and reconnects every 5 seconds. A stale socket left by a crash is removed and rebound at launch.
You can: quit and restart WorkLens; check the Privacy view for "helper connected".
Doctor: `ipc-socket`, then `browser-host`.

### API key missing · capture paused

Cause: no OpenRouter key is saved.
Already done: capture paused, because frames could not be summarised.
You can: open Settings and add a key.
Doctor: no check covers the key.

### API key rejected · capture paused

Cause: OpenRouter answered 401: the key was revoked, mistyped or expired.
Already done: retries stopped at once and uploads paused; waiting frames stay encrypted.
You can: open Settings and replace the key.
Doctor: no line.

### OpenRouter credits exhausted · capture paused

Cause: OpenRouter answered 402: the account is out of credit.
Already done: retries stopped and uploads paused, capture is paused, and frames wait encrypted.
You can: use Open OpenRouter to add credit, then press Test key in Settings, OpenRouter. Capture stays paused until the key test succeeds, you save the key again, or a Stop & Summarize produces a draft.
Doctor: no line.

### Spending cap reached · recording paused

Cause: the cost WorkLens has recorded locally for this calendar month reached the cap you set in Costs. (It is WorkLens's own tally, not your OpenRouter account's spend.)
Already done: recording paused. Stop & Summarize still sends calls to produce your draft.
You can: Raise cap (opens Costs), or leave it paused.
Doctor: no line.

### 1 frame waiting encrypted

Cause: a frame could not be summarised yet (a failed batch, or the memory cap was reached) and was set aside.
Already done: it is kept encrypted for 24 hours. While an API key exists, failed batches are retried every 10 minutes. A batch that failed for good (refusal or empty reply) is retried only by you.
You can: press Retry. After 24 hours, or on Discard, the frames are purged.
Doctor: no line.

### {count} frames waiting encrypted

Cause and handling: the same as for one frame, for several.
Doctor: no line.

### Capture cap reached

Cause: the session reached its in-memory limit on frames. (A per-event limit is not a notice: each one is an info line in the logs, which the bundle from Settings → Diagnostics → Export diagnostics bundle includes.)
Already done: no more frames are kept for the session; events keep being recorded.
You can: nothing needed; stop and summarise as usual.
Doctor: no line.

### Frames from {from}–{to} were lost; your events were kept

Cause: WorkLens or the machine stopped while frames were held only in memory.
Already done: on the next launch the open rows were closed at the last known activity, and the events kept.
You can: Dismiss. The report is still built from the events.
Doctor: no line.

### Frames from {from} lost (encryption error)

Cause: frames could not be encrypted or decrypted (key unavailable or changed).
Already done: they were dropped, never written in plain form, and the error logged with its code.
You can: Dismiss. If it repeats, check the keystore line of `worklens doctor`.
Doctor: `keystore`.

## Dialogs shown at launch

### WorkLens is already running.

Cause: you started a second copy while the first did not answer. Normally the second launch just raises the first window and exits without a dialog; this dialog appears only when the running copy did not respond to that request within 2 seconds.
Already done: the second copy exited.
You can: look for the first one in the panel menu; if it is frozen, quit it from there or end its process, then start WorkLens again.
Doctor: no line.

### Update WorkLens or restore worklens.db.bak-{supported}

Cause: the database was written by a newer WorkLens than this one.
Already done: WorkLens refused to open it and left it untouched.
You can: update WorkLens, or copy the named backup over `worklens.db`.
Doctor: `database`.

### Upgrade failed; database restored

Cause: a schema upgrade failed part-way.
Already done: the backup taken before the upgrade was put back, so you are on your previous data.
You can: restart; if it repeats, attach the log when reporting it.
Doctor: `database`.

### WorkLens couldn't start: {reason}

Cause: something else prevented launch (the reason is shown).
Already done: the app exited without changing your data.
You can: run `worklens doctor` and read the failing line.
Doctor: any.

## Other messages

### Stop session and quit?

Cause: you closed or quit WorkLens from the tray while a session is recording or summarising. If it is summarising, the dialog says quitting cancels the summary in progress.
Already done: nothing yet; the dialog waits for your choice.
You can: Stop and quit (recording stops and frames not yet summarised stay encrypted until you open WorkLens again; recorded events are kept), or Keep recording (Keep summarising).
Doctor: no line.

### Batch {ordinal} couldn't be summarised

Cause: the model refused, returned nothing usable, or failed after retries.
Already done: the frames were kept encrypted for 24 hours.
You can: Retry, Use fallback model, or Discard (which cannot be undone).
Doctor: no line.

### Couldn't reach the clipboard; copy from here

Cause: no clipboard manager is available to the app.
Already done: the report text is shown in a dialog instead.
You can: select the text and copy it yourself.
Doctor: no line.
