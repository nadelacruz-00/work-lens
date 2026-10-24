-- Pairing allow-list (S5): one row per browser-extension profile that has
-- asked to pair. Only sha256(token) is stored, never the token. `browser` is
-- the host-reported browser at first observation; the profile is bound to
-- its family (ruling S2). Status: revoked_at > approved_at > ignored_at >
-- pending (all NULL).
CREATE TABLE browser_profiles (
  -- AUTOINCREMENT: a renamed (deleted) profile's id is never reused, so a
  -- stale id in the Privacy view cannot act on another profile.
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  browser TEXT NOT NULL,
  name TEXT NOT NULL,
  token_sha256 TEXT NOT NULL UNIQUE,
  first_seen INTEGER NOT NULL,
  approved_at INTEGER,
  ignored_at INTEGER,
  revoked_at INTEGER
);

-- Browser rows are keyed by (browser, profile) (ruling S10): the browser the
-- profile is bound to, NULL when unknown or for non-browser rows.
ALTER TABLE events ADD COLUMN browser TEXT;
