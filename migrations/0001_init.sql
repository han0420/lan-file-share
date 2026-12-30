PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS works (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  brief TEXT NOT NULL DEFAULT '',
  archived INTEGER NOT NULL DEFAULT 0,
  brief_updated_at TEXT,
  brief_updated_by TEXT,
  relay_default INTEGER NOT NULL DEFAULT 0,
  relay_window_minutes INTEGER NOT NULL DEFAULT 300,
  relay_checkpoint_interval_min INTEGER NOT NULL DEFAULT 25,
  relay_lease_minutes INTEGER NOT NULL DEFAULT 30,
  mode TEXT NOT NULL DEFAULT 'collab',
  long_task_id TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS seats (
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  id TEXT NOT NULL,
  role TEXT NOT NULL,
  label TEXT NOT NULL,
  member TEXT,
  PRIMARY KEY (work_id, id)
);

CREATE TABLE IF NOT EXISTS invitations (
  hash TEXT PRIMARY KEY,
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  seat_id TEXT,
  expires_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_invitations_work ON invitations(work_id);

CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY,
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  priority TEXT NOT NULL DEFAULT 'normal',
  owner TEXT NOT NULL,
  reviewers TEXT NOT NULL DEFAULT '[]',
  requester TEXT NOT NULL,
  requester_id TEXT NOT NULL,
  status TEXT NOT NULL,
  round INTEGER NOT NULL DEFAULT 1,
  paused_from TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  event_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_tasks_work_updated ON tasks(work_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS task_events (
  id TEXT PRIMARY KEY,
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  type TEXT NOT NULL,
  member_id TEXT NOT NULL,
  author TEXT NOT NULL,
  role TEXT NOT NULL,
  seat_id TEXT NOT NULL,
  round INTEGER NOT NULL,
  text TEXT NOT NULL,
  verdict TEXT,
  from_status TEXT,
  to_status TEXT,
  target TEXT,
  reply_to TEXT,
  created_at TEXT NOT NULL,
  UNIQUE(task_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_events_task_seq ON task_events(task_id, seq);

CREATE TABLE IF NOT EXISTS chat_messages (
  id TEXT PRIMARY KEY,
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  author TEXT NOT NULL,
  text TEXT NOT NULL,
  mentions TEXT NOT NULL DEFAULT '[]',
  intent TEXT NOT NULL DEFAULT 'ask',
  created_at TEXT NOT NULL,
  UNIQUE(work_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_chat_work_seq ON chat_messages(work_id, seq);

CREATE TABLE IF NOT EXISTS files (
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  task_id TEXT,
  uploaded_at TEXT NOT NULL,
  uploaded_by TEXT,
  PRIMARY KEY (work_id, name)
);
CREATE INDEX IF NOT EXISTS idx_files_sha ON files(sha256);

CREATE TABLE IF NOT EXISTS shared_texts (
  id TEXT PRIMARY KEY,
  text TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at TEXT NOT NULL,
  action TEXT NOT NULL,
  work_id TEXT,
  actor TEXT,
  detail TEXT NOT NULL DEFAULT '{}'
);
