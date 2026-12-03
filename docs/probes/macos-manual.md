# Probe: first run on a real Mac

Nothing in the macOS backend has run on a Mac yet. The code is type-checked for `aarch64-apple-darwin` on Linux only. Run these checks in order on macOS 14 or later (Apple silicon). Record each result in the table at the end: `pass`, `fail` (with the log line or error code) or `partial`.

## Automated run

`scripts/macos-e2e.sh` does most of this page on your Mac: steps 1 to 6, the focus and capture checks through `worklens probe capture`, and the app checks through its database, its logs and System Events (start, own window hidden, menu bar, Cmd+W, Cmd+Shift+S, quit, browser manifests). It runs the app against a temporary data directory. It asks you once to grant Accessibility and Screen Recording to your terminal and to WorkLens. Do not use the Mac while it runs. It prints a results table (`pass`, `fail`, `manual`) that you can paste below. Do the `manual` rows by hand.

```sh
scripts/macos-e2e.sh               # build, test and check (the build takes a while)
scripts/macos-e2e.sh --skip-build  # check the last build again
```

## Build

1. Run `xcode-select --install` if the command line tools are missing.
2. Run `cd apps/desktop && npm ci && npm run build && cd ../..`.
3. Run `PROFILE=debug scripts/prepare-sidecar.sh`.
4. Run `cargo test --workspace`. Expect all tests to pass.
5. Run `cargo clippy --workspace --all-targets -- -D warnings`.
6. Run `npm run tauri -- build --bundles app` in `apps/desktop`. Expect `WorkLens.app`.

## Permissions

7. Start `WorkLens.app`. Expect the notice "Accessibility permission needed · capture paused".
8. Click "Open System Settings" in the setup checklist. Expect the Accessibility pane.
9. Turn on WorkLens. Expect the notice to clear within 1 second, without a restart.
10. Click Start. Expect focus events in the feed when you switch apps.
11. Expect no frames while Screen Recording is off. Run `worklens doctor` from the bundle (`WorkLens.app/Contents/MacOS/worklens doctor`).
12. Turn on Screen Recording for WorkLens. Quit and reopen WorkLens when macOS asks.

## Focus and capture

13. Switch between three apps. Expect one focus event per switch, with the bundle id as the app (for example `com.apple.Safari`).
14. Change a window title (for example a new browser tab). Expect one event about 1 second later.
15. Focus WorkLens itself. Expect a hidden row with no title.
16. Hide an app in Privacy. Focus it. Expect a hidden row and no frames.
17. Wait for a capture (60 s). Expect a frame of the focused window only, without other windows or the desktop.
18. During a capture, switch to another window. Expect the frame to be dropped (no frame of either window).
19. Use two displays with different scale factors. Expect a frame of the right size from each display.

## Session signals

20. Lock the screen (Ctrl+Cmd+Q) for 1 minute. Expect an away period, then capture again after unlock.
21. Leave the Mac idle for longer than the idle threshold. Expect an idle period.
22. Close the lid (sleep) for 2 minutes. Expect a sleep period, then the focus again after wake.

## Keychain

23. Add the OpenRouter key in Settings. Open Keychain Access. Expect a `com.nadelacruz.worklens` item `openrouter-api-key`, and an item `frame-key`.
24. Lock the login Keychain. Expect "Keystore locked; capture paused".

## Menu bar and window

25. Expect a WorkLens item in the menu bar. Use Pause, Resume, Stop & Summarize, Open WorkLens and Quit.
26. Close the window with the red traffic light while recording. Expect the window to hide and recording to continue.
27. Test Cmd+Shift+S, Cmd+Shift+C, Cmd+, Cmd+1 to Cmd+4 and Cmd+W.
28. Click Copy for Email. Paste into Mail and into TextEdit (plain text). Expect formatted text in Mail and plain text in TextEdit.

## Browser

29. Run `worklens browser-helper install`. Expect manifests for each installed browser under `~/Library/Application Support/<browser>/NativeMessagingHosts` (Firefox: `~/Library/Application Support/Mozilla/NativeMessagingHosts`).
30. Check the Zen manifest directory. It is not documented by Zen. Record the path Zen reads.
31. Pair a work profile. Expect browser windows of that profile to be captured, and of other profiles to be hidden.

## Results

| Step | Result | Notes |
| --- | --- | --- |
