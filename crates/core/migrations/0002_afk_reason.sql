-- Cause of an AFK gap: the dominant away signal (locked > sleep > idle).
ALTER TABLE events ADD COLUMN afk_reason TEXT
  CHECK (afk_reason IS NULL OR afk_reason IN ('locked','sleep','idle'));
