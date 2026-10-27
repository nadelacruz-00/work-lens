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
  // The header's evidence line (live/EvidenceLine.tsx). `{time}` is HH:MM.
  evidence: {
    captured: "Last capture {time} \u00b7 {app}",
    capturedNoApp: "Last capture {time}",
    profile: " \u00b7 {profile} profile",
    waiting: "Waiting for the first capture",
    away: "Away since {time}",
    hidden: {
      no_work_signal: "Hidden \u00b7 no work-profile signal",
      not_approved: "Hidden \u00b7 not approved",
      helper_offline: "Hidden \u00b7 helper offline",
      hidden_app: "Hidden \u00b7 hidden app",
      self: "Hidden \u00b7 WorkLens",
    },
    paused: {
      keystore_locked: "Capture paused \u00b7 keystore locked",
      key_missing: "Capture paused \u00b7 no API key",
      key_rejected: "Capture paused \u00b7 API key rejected",
      spending_cap: "Capture paused \u00b7 spending cap reached",
      disk_full: "Capture paused \u00b7 disk full",
    },
  },
  // The activity feed (live/Feed.tsx and its parts). `{duration}` is "2h 34m".
  feed: {
    label: "Activity",
    empty: "Nothing recorded yet today",
    glyphUnknown: "?",
    hiddenApp: "Hidden app",
    away: "Away \u00b7 {duration}",
    manual: "Offline task \u00b7 {title} \u00b7 {duration}",
    hiddenRow: "{app} \u00b7 {duration}",
    folded: "{app} \u00b7 {count} windows \u00b7 {duration}",
    foldedLabel: "{count} hidden windows, {app}",
    showEarlier: "Show earlier",
    showNewer: "Show newer",
    chips: {
      captured: "Captured",
      no_work_signal: "No work-profile signal",
      not_approved: "Not approved",
      helper_offline: "Helper offline",
      hidden_app: "Hidden app",
      self: "WorkLens",
    },
    noWorkSignalHelp: "Personal and unnamed profiles never send anything; a work profile needs the helper connected",
    timeline: {
      label: "Day timeline",
      summary: "Captured {captured} \u00b7 visible {visible} \u00b7 hidden {hidden} \u00b7 away {away} \u00b7 offline {manual}",
    },
    failed: {
      title: "Batch {ordinal} couldn't be summarised",
      retry: "Retry",
      useFallback: "Use fallback model",
      discard: "Discard",
      confirm: {
        title: "Discard {n} waiting frames?",
        body: "They can't be summarised or recovered after this.",
        confirm: "Discard",
        cancel: "Keep",
      },
    },
  },
  // The Live Workspace (views/LiveWorkspace.tsx, live/SessionCard.tsx, live/OfflineTaskCard.tsx,
  // studio/StudioRail.tsx). `{time}` is HH:MM.
  live: {
    session: {
      title: "Session",
      idle: "Not recording",
      recording: "Recording",
      paused: "Paused",
      pausedUntil: "Paused until {time}",
      summarizing: "Summarising",
      start: "Start recording",
      stop: "Stop & Summarize",
      resume: "Resume",
      pause: "Pause",
      pauseMenu: "Pause options",
      pauseFor15: "Pause for 15 minutes",
      pauseFor1h: "Pause for 1 hour",
      degradedStart: "Recording needs the WorkLens GNOME extension.",
    },
    offline: {
      title: "Offline task",
      task: "Task",
      minutes: "Minutes",
      add: "Add task",
      added: "Task added",
      nameRequired: "Give the task a name",
      minutesRange: "1 to 1,440 minutes",
    },
    rail: {
      label: "Studio",
      recording: "Draft appears when you stop",
      emptyTitle: "Nothing recorded yet today",
      emptyBody: "Start a session and WorkLens drafts your end-of-day report here.",
      addTask: "Add offline task",
      yesterday: "Yesterday: finalized {time} \u00b7 {n} projects",
      yesterdayOne: "Yesterday: finalized {time} \u00b7 1 project",
    },
  },
  // Report Studio (studio/*.tsx). `{time}` is HH:MM, `{duration}` is "2h 34m".
  studio: {
    label: "Report Studio",
    view: { label: "Report view", client: "Client", personal: "Personal" },
    group: { label: "Group by", status: "By Status", project: "By Project" },
    sections: { done: "Completed", inProgress: "In Progress", upNext: "Up Next" },
    finalized: "Finalized {time} \u00b7 ",
    unmark: "Unmark",
    edit: "Edit",
    editor: {
      save: "Save",
      cancel: "Cancel",
      add: "Add item",
      addTo: "Add item to {section}",
      remove: "Remove item {n} from {section}",
      item: "{section} item {n}",
    },
    exportBar: {
      label: "Export",
      copy: "Copy for Email",
      export: "Export Markdown",
      markSent: "Mark as sent",
      filter: "Markdown",
      fileName: "worklens-{day}.md",
      // Core's refusals of a save path (commands/studio.rs EXPORT_PATH_*).
      pathFull: "Choose where to save the report",
      pathMd: "Save the report as a .md file",
    },
    toasts: {
      copied: "Copied \u00b7 saved as today's final",
      exported: "Exported \u00b7 saved as today's final",
      marked: "Marked as sent \u00b7 saved as today's final",
      ruleSaved: "Rule saved",
    },
    fallback: {
      title: "Couldn't reach the clipboard; copy from here",
      textLabel: "Report text",
    },
    personal: {
      row: "{name} \u00b7 {duration} \u00b7 {percent}",
      hidden: "Hidden {duration}",
      away: "Away {duration}",
      unassigned: "Unassigned titles",
      assignTo: "Assign to\u2026",
      assignLabel: "Assign {title} to a project",
    },
    regenerate: {
      label: "Regenerate",
      yesterdayRef: "Yesterday's Ref",
      reset: "Reset to finalized",
      mergeDay: "Merge Day",
      session: "{start}\u2013{end}",
      button: "Regenerate",
      ribbon: "Regenerating\u2026",
      cancel: "Cancel",
    },
    progress: {
      batch: "Summarising \u00b7 batch {resolved} of {total}",
      writing: "Summarising \u00b7 writing the draft",
      cancel: "Cancel",
    },
    failed: {
      body: "Couldn't summarise. Your events are safe.",
      retry: "Retry",
    },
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
