# Troubleshooting

Each entry below is headed by the exact words WorkLens shows (placeholders such as `{need}` stand for the value filled in at run time). A test (`apps/desktop/src/troubleshooting.test.ts`) fails if a notice in `apps/desktop/src/copy.ts` has no heading here, so search this page for the text you saw.

Every entry says what probably happened, what WorkLens already did on its own, what you can do, and which line of `worklens doctor` confirms it. Run `worklens doctor` first when in doubt: it prints one line per check (`extension`, `pair-file`, `keystore`, `browser-host`, `ipc-socket`, `database`), each marked ok, warn or fail, and exits non-zero only if a check fails. It only reads: it never pairs, never connects to the socket and changes nothing, so a passing `pair-file` means the file looks right, not that the extension accepted it. The keystore check only looks for the default keyring: it never creates one and never asks to unlock it, so a missing or locked default keyring fails it. The `browser-host` check gives the installed host 5 seconds to report its version and warns if it does not. With `--offline` the keystore check is skipped and reported as ok, the `browser-host` check is a warning either way when no browser is found, and only the extension (and the session bus it needs) turn from fail to warn. To collect something to attach to a bug report, run `worklens doctor --bundle <file.zip>`: it writes a zip with the recent logs, redacted settings, versions and the doctor output. In the app, Settings → Diagnostics shows the live counters, the last 20 errors and each component's status, and Export diagnostics bundle writes the same zip (its `doctor.txt` holds the app's own component status instead of the CLI checks). Where no line applies, the entry says so.

Logs are JSON, one file a day, in `~/.local/share/worklens/logs/worklens-YYYY-MM-DD.json` (the last 7 days are kept). They hold ids, error codes and counters, never frame contents, tokens, API keys, URL query strings or the titles of hidden windows.

## Status bar notices

### Pick a window on screen…

Cause: you chose to hide an app by picking its window, and the system's window picker is open. This is a hand-off, not a fault.
Already done: the notice stays up while the picker runs. Capture does not wait for it.
You can: click the window of the app to hide; from then on it is hidden for today and the current recording. Escape, or letting the picker time out, cancels and hides nothing.
Doctor: no line.

### Keystore locked; capture paused

Cause: the desktop keyring is locked or not running, so WorkLens cannot read the key that encrypts waiting frames and your API key.
Already done: capture paused. WorkLens never writes frames unencrypted, and tries the keyring again every 30 seconds.
You can: unlock the login keyring (log in again, or open Passwords and Keys and unlock it), then press Retry.
Doctor: `keystore`.

### Disk full; capture paused

Cause: a write failed because the disk holding the WorkLens database ran out of room.
Already done: capture is paused. While the notice is up WorkLens checks the free space every 30 seconds, and when about 200 MiB is free again it clears the notice and resumes capture by itself. A frame write that succeeds does the same.
You can: free some space, then press Retry to check right away.
Doctor: no line; check free space with `df -h ~`.

### Extension not running

Cause: the WorkLens GNOME extension stopped, was disabled, or gnome-shell restarted.
Already done: the open event was closed, and WorkLens waits for the extension to come back and pairs with it again by itself.
You can: enable the extension in the Extensions app. After a first install or an update on Wayland, log out and back in: GNOME loads new extension code only at login.
Doctor: `extension`.

### Pairing failed; reinstall extension

Cause: the extension did not accept the pairing token, or the pair file could not be prepared (for example its folder is not writable). One failed attempt is enough to raise this notice. A common cause in development: WorkLens was started with a different `XDG_DATA_HOME` from your GNOME session, so the app writes the token to one pair file and the extension reads another.
Already done: the app keeps the pair file in place (a missing, malformed or symlinked file is replaced with a fresh private one). If the failure was a transient one (the extension did not answer, or the pair file could not be prepared), a capture or a window pick sends `Pair` again, at most once per relink interval. If the extension actually refused the token, nothing is retried by itself. If the extension denies a call mid-session, the app checks who owns the extension's bus name and pairs once more before giving up.
You can: if you set `XDG_DATA_HOME` when starting WorkLens, start it without it. Otherwise press Re-pair on the notice, which relinks right away. If the extension keeps refusing, log out and back in so GNOME restarts it, and if that does not help, reinstall the extension zip (the "Download zip" button in the setup checklist on the Live Workspace, while the checklist is showing) and log out and back in.
Doctor: `pair-file` (shows whether the file looks right), then `extension`.

### Update the WorkLens extension (need interface {need})

Cause: the installed extension speaks an older interface than this app needs.
Already done: capture disabled rather than guessing at an old protocol.
You can: download the current zip with the "Download zip" button in the setup checklist, install it, and log out and back in.
Doctor: `extension` (prints the interface version it found).

### Update the WorkLens extension

Cause: as above, but the extension did not report which interface it speaks.
Already done: capture disabled.
You can: reinstall the extension as above.
Doctor: `extension`.

### Degraded: no window hook. Install the WorkLens extension

Cause: WorkLens has no link to the extension. That is the case when the extension is not installed (on GNOME Wayland nothing else can tell WorkLens which window has focus), but also briefly at launch before the link has settled, and when there is no session bus to reach the extension on.
Already done: nothing is captured while it shows.
You can: if it stays, install the extension from the setup checklist and log out and back in; if it was only a moment after launch, it goes away by itself.
Doctor: `extension`.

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
