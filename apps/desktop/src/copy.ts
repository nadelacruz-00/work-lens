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
  session: {
    linking: "Connecting extension…",
  },
  notices: {
    // `{from}` and `{to}` are local HH:MM; the dash is an en dash.
    framesLost: "Frames from {from}\u2013{to} were lost; your events were kept",
    dismiss: "Dismiss",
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
