-- The current checklist is materialized separately from the append-only event log.
-- Old tasks are projected from their last checkpoint until the first new write.
CREATE TABLE IF NOT EXISTS task_checklists (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    data TEXT NOT NULL
);
