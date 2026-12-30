-- Round comparison and attachment source metadata (additive only).
-- The files.source_name column is added idempotently by state.rs
-- (ensure_file_source_column) because SQLite has no ADD COLUMN IF NOT EXISTS.
CREATE INDEX IF NOT EXISTS idx_files_task ON files(task_id);
