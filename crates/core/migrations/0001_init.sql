CREATE TABLE sessions (
  id INTEGER PRIMARY KEY,
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  state TEXT NOT NULL CHECK (state IN ('recording','paused','summarizing','idle')),
  pause_reason TEXT
);
CREATE TABLE projects (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0,1))
);
CREATE TABLE events (
  id INTEGER PRIMARY KEY,
  session_id INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
  source TEXT NOT NULL CHECK (source IN ('shell','browser','manual','git')),
  app_id TEXT,
  title TEXT,
  url TEXT,
  profile TEXT,
  project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL,
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0,1)),
  hidden_reason TEXT CHECK (hidden_reason IS NULL OR hidden_reason IN
    ('no_work_signal','not_approved','hidden_app','helper_offline','self')),
  afk INTEGER NOT NULL DEFAULT 0 CHECK (afk IN (0,1)),
  CHECK (hidden = 0 OR (title IS NULL AND url IS NULL)),
  CHECK (ended_at IS NULL OR ended_at >= started_at)
);
CREATE TABLE batches (
  id INTEGER PRIMARY KEY,
  session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  state TEXT NOT NULL CHECK (state IN ('open','sending','done','failed','failed_permanent')),
  attempts INTEGER NOT NULL DEFAULT 0,
  opened_at INTEGER NOT NULL,
  closed_at INTEGER,
  last_error TEXT
);
CREATE TABLE frames (
  id INTEGER PRIMARY KEY,
  event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
  batch_id INTEGER REFERENCES batches(id) ON DELETE SET NULL,
  captured_at INTEGER NOT NULL,
  dhash INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('captured','uploaded','spilled','purged')),
  uploaded_at INTEGER,
  spilled_at INTEGER,
  bytes_encrypted BLOB,
  CHECK (state = 'spilled' OR bytes_encrypted IS NULL)
);
CREATE TABLE tasks (
  id INTEGER PRIMARY KEY,
  session_id INTEGER REFERENCES sessions(id) ON DELETE CASCADE,
  batch_id INTEGER REFERENCES batches(id) ON DELETE SET NULL,
  started_at INTEGER NOT NULL,
  ended_at INTEGER NOT NULL,
  title TEXT NOT NULL,
  category TEXT NOT NULL DEFAULT 'Work',
  apps TEXT NOT NULL DEFAULT '[]',
  details TEXT NOT NULL DEFAULT '[]',
  confidence REAL,
  project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL
);
CREATE TABLE rules (
  id INTEGER PRIMARY KEY,
  pattern TEXT NOT NULL CHECK (length(pattern) BETWEEN 1 AND 1024),
  kind TEXT NOT NULL CHECK (kind IN ('url','title','app')),
  mode TEXT NOT NULL CHECK (mode IN ('substring','glob','regex')),
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE
);
CREATE TABLE eod_drafts (
  id INTEGER PRIMARY KEY,
  day TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  model TEXT,
  content TEXT NOT NULL,
  yesterday_ref TEXT,
  finalized_at INTEGER
);
CREATE TABLE llm_calls (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL CHECK (kind IN ('pass1','pass2','key_info')),
  batch_id INTEGER REFERENCES batches(id) ON DELETE SET NULL,
  draft_id INTEGER REFERENCES eod_drafts(id) ON DELETE SET NULL,
  model TEXT,
  prompt_tokens INTEGER NOT NULL DEFAULT 0,
  completion_tokens INTEGER NOT NULL DEFAULT 0,
  cost_usd REAL,
  status TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE INDEX ix_events_started ON events(started_at);
CREATE INDEX ix_events_profile ON events(profile, started_at);
CREATE INDEX ix_frames_event ON frames(event_id);
CREATE INDEX ix_frames_state ON frames(state);
CREATE INDEX ix_tasks_started ON tasks(started_at);
CREATE INDEX ix_drafts_day ON eod_drafts(day, finalized_at);
