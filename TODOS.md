# TODOS

Deferred work with the context needed to pick it up. Move this file to the `work-lens` repo root
when the repo exists. Source: /plan-ceo-review on 2026-10-22 against the approved design doc
`~/.gstack/projects/work-lens-linux/nadelacruz-unknown-design-20261022-151646.md`.

## V2.1

- [ ] **Themes & Tray screen + tray popover** (deferred D2). Spec: Stitch screen "WorkLens - Themes &
      System Tray Widget" (project 1962652683836891565). V2.0 ships the CSS-variable token engine,
      `themes.json` with Warm Citrus (light) and Espresso Ember (dark), and `prefers-color-scheme`
      sync; the other 18 presets are already listed in the V2 brief (10 light, 10 dark with bg/accent
      hex). The screen is a renderer of `themes.json` plus Save/Reset, density (24px/16px), hairline
      rings and 12/24-hour toggles. Tray popover: second Tauri window 320×260 with status dot, session
      timer, Pause/Resume, quick pause presets (15m-3h), inline offline-task input; shortcut
      configurable. V2.0 has a tray icon with a plain menu only.
- [ ] **Espresso Ember dark theme + `prefers-color-scheme` sync** (deferred by /plan-design-review D7,
      2026-10-23). V2.0 ships Warm Citrus light only. Ship dark with the Themes screen: design the dark
      token set (surfaces, hairline, muted text, chart series), check serif weights at small sizes on
      dark, and verify the three notice primitives (status bar, toast, modal) in dark before enabling
      OS sync. `themes.json` already carries both palettes.
- [ ] **Export PDF** (deferred D5; office-hours R3-9). No Tauri 2 silent-print mechanism on WebKitGTK
      (`window.print()` opens the GTK dialog). Decide the renderer first: a Rust HTML-to-PDF crate behind
      a `core::export` trait (V1 used QuestPDF, so fonts/layout were handled in code), or accept the
      system print dialog. Once chosen, restore the Export PDF button in the Live Workspace export bar
      and add it to the finalize triggers.
- [ ] **Windows MSI/NSIS and macOS dmg bundles, code signing, notarisation** (deferred D6). Add to
      `release.yml` only when `platform-windows` / `platform-macos` exist, so an installed app can
      capture instead of showing the Degraded banner. Windows: `Windows.Graphics.Capture` per-HWND +
      DPAPI keystore. macOS: ScreenCaptureKit window filter + Keychain. Decide signing (Authenticode,
      Apple Developer ID + notarytool) before the first non-Linux tag. Tray on these platforms is the
      `tray-icon` crate behind `Platform::tray()` (eng review 2, D8, 2026-10-23): on GNOME the Shell
      extension hosts the panel button, so `tray-icon` enters the build only with these bundles.

## V2.1 (from office-hours, unchanged)

- [ ] Hourly rates, project budgets, billable ratio, scope-creep export (Stitch Calendar screen,
      lower half). Needs a `rates`/`budgets` data model.
- [ ] OCR text redaction (cards via Luhn, API keys/JWTs, password fields, healthcare IDs) before upload
      (Stitch Privacy screen, "Sensitive Info Protection").
- [ ] Git commits/branches as a timeline feed; one-tap tray disambiguation; continuous EOD draft
      (Approach C in the design doc).
- [ ] Flatpak packaging and GNOME Extensions site listing (sandbox vs D-Bus pairing and native messaging).
