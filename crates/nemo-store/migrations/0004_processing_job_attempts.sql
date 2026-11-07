-- Persist job retries and the terminal state of every immutable execution run.
ALTER TABLE processing_jobs
  ADD COLUMN attempt_count INTEGER NOT NULL DEFAULT 0 CHECK (attempt_count >= 0);
ALTER TABLE processing_jobs
  ADD COLUMN max_attempts INTEGER NOT NULL DEFAULT 3 CHECK (max_attempts > 0);
ALTER TABLE processing_jobs
  ADD COLUMN updated_at TEXT NOT NULL DEFAULT '';

UPDATE processing_jobs
SET updated_at = created_at
WHERE updated_at = '';

ALTER TABLE processing_runs
  ADD COLUMN attempt_number INTEGER NOT NULL DEFAULT 1 CHECK (attempt_number > 0);
ALTER TABLE processing_runs
  ADD COLUMN state TEXT NOT NULL DEFAULT 'unknown'
    CHECK (state IN ('unknown', 'running', 'succeeded', 'failed', 'cancelled', 'interrupted'));
ALTER TABLE processing_runs ADD COLUMN finished_at TEXT;
ALTER TABLE processing_runs ADD COLUMN error_code TEXT;
ALTER TABLE processing_runs ADD COLUMN error_message TEXT;

-- Backfill attempt numbers deterministically for databases that already contain runs.
UPDATE processing_runs AS current_run
SET attempt_number = (
  SELECT COUNT(*)
  FROM processing_runs AS earlier_run
  WHERE earlier_run.job_id = current_run.job_id
    AND (
      earlier_run.created_at < current_run.created_at
      OR (earlier_run.created_at = current_run.created_at AND earlier_run.id <= current_run.id)
    )
);

-- A legacy run has no recorded execution outcome. Preserve it as unknown rather
-- than asserting that it succeeded/failed or silently dropping its history.
UPDATE processing_runs
SET state = 'unknown',
    finished_at = COALESCE(finished_at, created_at),
    error_code = COALESCE(error_code, 'legacy_run_state_unknown'),
    error_message = COALESCE(
      error_message,
      'État du run antérieur à la migration 0004 non disponible.'
    );

UPDATE processing_jobs
SET attempt_count = COALESCE(
  (SELECT MAX(attempt_number) FROM processing_runs WHERE processing_runs.job_id = processing_jobs.id),
  0
);

-- Keep pre-existing history internally coherent: a job left running by the old
-- schema has no trustworthy active run after its legacy runs were classified.
UPDATE processing_jobs
SET state = 'interrupted',
    finished_at = COALESCE(finished_at, updated_at),
    error_code = COALESCE(error_code, 'legacy_run_state_unknown'),
    error_message = COALESCE(
      error_message,
      'État du traitement antérieur à la migration 0004 non disponible.'
    ),
    updated_at = COALESCE(NULLIF(updated_at, ''), created_at)
WHERE state = 'running';

-- A historical job may already have more runs than the new default retry limit.
-- Preserve its history without creating an invalid attempt_count/max_attempts pair.
UPDATE processing_jobs
SET max_attempts = attempt_count
WHERE max_attempts < attempt_count;

CREATE UNIQUE INDEX idx_processing_runs_job_attempt
  ON processing_runs(job_id, attempt_number);
CREATE INDEX idx_processing_jobs_target
  ON processing_jobs(target_type, target_id, created_at DESC);
