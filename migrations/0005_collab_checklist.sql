-- Optional per-task acceptance checklist for ordinary collaboration tasks.
-- Additive only: relay checklists and legacy tasks are not converted.
CREATE TABLE IF NOT EXISTS collab_task_checklists (
  task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  data TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_collab_task_checklists_work ON collab_task_checklists(work_id);
