CREATE TABLE IF NOT EXISTS task_relay (
  task_id                TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
  work_id                TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  enabled                INTEGER NOT NULL DEFAULT 1,
  enabled_at             TEXT NOT NULL,
  enabled_by             TEXT NOT NULL,
  window_minutes         INTEGER NOT NULL DEFAULT 300
                         CHECK (window_minutes BETWEEN 30 AND 1440),
  checkpoint_interval_min INTEGER NOT NULL DEFAULT 25
                         CHECK (checkpoint_interval_min BETWEEN 1 AND 240),
  lease_minutes          INTEGER NOT NULL DEFAULT 30
                         CHECK (lease_minutes BETWEEN 1 AND 240),
  leg                    INTEGER NOT NULL DEFAULT 0,
  leg_started_at         TEXT,
  lease_until            TEXT,
  last_checkpoint_at     TEXT,
  last_checkpoint_seq    INTEGER NOT NULL DEFAULT 0,
  checkpoint_count       INTEGER NOT NULL DEFAULT 0,
  budget_low             INTEGER NOT NULL DEFAULT 0,
  next_seat              TEXT,
  version                INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS idx_relay_work ON task_relay(work_id);

CREATE TABLE IF NOT EXISTS relay_legs (
  task_id        TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  leg            INTEGER NOT NULL,
  seat_id        TEXT NOT NULL,
  member_name    TEXT NOT NULL,
  started_at     TEXT NOT NULL,
  ended_at       TEXT,
  end_reason     TEXT,
  verified       TEXT,
  checkpoint_seq INTEGER,
  PRIMARY KEY (task_id, leg)
);

-- 串行不变量：同一任务最多一个未结束的棒次
CREATE UNIQUE INDEX IF NOT EXISTS idx_relay_one_open_leg
  ON relay_legs(task_id) WHERE ended_at IS NULL;
