// Every user-visible string of the app lives here (S7's TROUBLESHOOTING test
// reads this file). Plain and warm: no exclamation marks, no emoji.

export const copy = {
  // Native dialogs shown by Rust before the webview exists (startup.rs
  // `StartupFailure::copy`); mirrored here for the troubleshooting guide.
  startup: {
    alreadyRunning: "WorkLens is already running.",
    schemaTooNew: "Update WorkLens or restore worklens.db.bak-{supported}",
    migration: "Upgrade failed; database restored",
    couldNotStart: "WorkLens couldn't start: {reason}",
  },
  shell: {
    navLabel: "Views",
    // The Privacy item's pending-profile count (badge and rail button name).
    pending: "{count} pending",
    pendingItem: "{name}, {count} pending",
    version: "WorkLens {version}",
    views: { live: "Live Workspace", privacy: "Privacy", costs: "Costs", calendar: "Calendar" },
    settings: { title: "Settings", close: "Close settings", placeholder: "These settings arrive in the next update." },
    settingsSections: {
      openrouter: "OpenRouter",
      "browser-helper": "Browser helper",
      capture: "Capture",
      diagnostics: "Diagnostics",
    },
  },
  session: {
    linking: "Connecting extension…",
  },
  // The GNOME panel labels (Rust tray.rs sends them; mirrored here). `{elapsed}`
  // is whole minutes ("0m", "2h 14m"), `{time}` is HH:MM.
  tray: {
    recording: "WorkLens · Recording",
    recordingFor: "WorkLens · Recording {elapsed}",
    paused: "WorkLens · Paused",
    pausedUntil: "WorkLens · Paused until {time}",
    summarising: "WorkLens · Summarising",
  },
  // The titlebar header (Header.tsx, StatusPill.tsx, CostPill.tsx).
  header: {
    status: {
      recording: "Recording · {h}h {m}m",
      paused: "Paused",
      pausedUntil: "Paused until {time}",
      idle: "Idle",
      summarizing: "Summarising",
      degraded: "Degraded",
    },
    // `{usd}` has two decimals; `{tokens}` is "950" or "128k".
    cost: "${usd} · {tokens} tokens",
    settings: "Settings",
    minimise: "Minimise",
    close: "Close",
  },
  // Closing the window (Rust window.rs owns the toast text; mirrored here).
  window: {
    closeToast: "WorkLens keeps recording in the background",
    quit: {
      title: "Stop session and quit?",
      body: "Recording stops now. Frames not yet summarised stay encrypted until you open WorkLens again.",
      // While summarising (`close-requested` carries the phase).
      bodySummarizing: "Quitting cancels the summary in progress. Your recorded events are kept.",
      confirm: "Stop and quit",
      cancel: "Keep recording",
      cancelSummarizing: "Keep summarising",
    },
  },
  notices: {
    // One entry per notice condition (notices/conditions.ts). `{need}`, `{count}`,
    // `{from}` and `{to}` are filled in; the dash is an en dash.
    conditions: {
      picking: "Pick a window on screen\u2026",
      keystore_locked: "Keystore locked; capture paused",
      disk_full: "Disk full; capture paused",
      extension: {
        gone: "Extension not running",
        not_paired: "Pairing failed; reinstall extension",
        too_old: "Update the WorkLens extension (need interface {need})",
        too_old_unknown: "Update the WorkLens extension",
        unsupported: "Degraded: no window hook. Install the WorkLens extension",
      },
      helper_outdated: "Browser helper outdated",
      browser_link: "Browser listener not running; browser windows stay hidden",
      api_key: {
        missing: "API key missing \u00b7 capture paused",
        rejected: "API key rejected \u00b7 capture paused",
      },
      credits_exhausted: "OpenRouter credits exhausted \u00b7 capture paused",
      spending_cap: "Spending cap reached \u00b7 recording paused",
      frames_waiting: { one: "1 frame waiting encrypted", other: "{count} frames waiting encrypted" },
      capture_cap: "Capture cap reached",
      frames_lost: {
        crash: "Frames from {from}\u2013{to} were lost; your events were kept",
        encryption: "Frames from {from} lost (encryption error)",
      },
    },
    actions: {
      retry: "Retry",
      repair: "Re-pair",
      openSettings: "Open Settings",
      openOpenRouter: "Open OpenRouter",
      raiseCap: "Raise cap",
      dismiss: "Dismiss",
    },
    regionLabel: "Notifications",
    modalCancelFallback: "Cancel",
  },
  // `CommandError.message` by `code` (error.rs `MESSAGES`).
  commandErrors: {
    invalid_transition: "That can't be done right now.",
    degraded: "Recording needs the WorkLens GNOME Shell extension.",
    store: "WorkLens couldn't save that.",
    disk_full: "The disk is full. Free some space to keep recording.",
    pairing: "This browser profile can't be paired.",
    keystore: "The keyring is locked or unavailable.",
    platform: "The desktop didn't answer. Try again.",
    validation: "Check this value.",
    clipboard: "Couldn't copy to the clipboard.",
    io: "Couldn't read or write a file.",
    internal: "Something went wrong. Try again.",
  },
} as const;
