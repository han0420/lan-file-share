-- Optional prerequisites for ordinary collaboration tasks.
-- Additive only: existing tables and rows are left untouched.
CREATE TABLE IF NOT EXISTS task_dependencies (
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  depends_on_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  require_round INTEGER,
  condition TEXT NOT NULL CHECK (condition IN ('report','accepted')),
  position INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  PRIMARY KEY (task_id, depends_on_task_id)
);
CREATE INDEX IF NOT EXISTS idx_task_dependencies_work ON task_dependencies(work_id);
CREATE INDEX IF NOT EXISTS idx_task_dependencies_dep ON task_dependencies(depends_on_task_id);
