dialogs=pending frames=pending leaks=pending
tauri_dev=pending
browser_focus_latency_ms=pending

Results template for the GNOME capture probes. The first line is filled by the S3 probe (spec T6); the other two fields are manual checks on this machine (spec T26).

## dialogs

Number of permission dialogs GNOME shows during a capture session. Measured by running the S3 probe in a fresh login session and counting the portal or screencast prompts that appear before the first frame arrives, then again on a second run to confirm whether consent is remembered.

## frames

Number of frames the probe receives for a scripted sequence of focus changes. Measured by driving a fixed set of window switches and counting frames written by the probe, compared with the number of switches performed.

## leaks

Number of frames containing content that should have been excluded (the WorkLens window, denylisted apps). Measured by scanning the probe's frames and window metadata against the exclusion rules and the hashed denylist, with any hit counted as a leak.

## tauri_dev

Whether `npm run tauri dev` starts the app and opens the main window on this machine (pass or fail, with a note on any WebKitGTK or Wayland issue). Measured manually once the WebKitGTK headers are installed, by launching it and confirming the WorkLens heading renders.

## browser_focus_latency_ms

Delay, in milliseconds, between focusing a browser tab and the browser extension reporting it to the native host. Measured manually by switching tabs repeatedly with timestamps logged on both sides and taking the median of at least 20 switches.
