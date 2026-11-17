-- Moteur générique de revue humaine : choix provisoires, reprise et confirmation groupée.
CREATE TABLE review_iterations (
  id TEXT PRIMARY KEY NOT NULL,
  kind TEXT NOT NULL,
  scope_type TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  title TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('in_progress', 'suspended', 'awaiting_confirmation', 'completed', 'cancelled')),
  cursor INTEGER NOT NULL DEFAULT 0 CHECK (cursor >= 0),
  revision_mode INTEGER NOT NULL DEFAULT 0 CHECK (revision_mode IN (0, 1)),
  items_json TEXT NOT NULL,
  revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT
);
CREATE UNIQUE INDEX idx_review_iterations_single_current
  ON review_iterations((1))
  WHERE state IN ('in_progress', 'suspended', 'awaiting_confirmation');
CREATE INDEX idx_review_iterations_history
  ON review_iterations(created_at DESC, id DESC);
