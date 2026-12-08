CREATE TABLE quiz_questions_replacement (
  id TEXT PRIMARY KEY NOT NULL,
  course_id TEXT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
  question_type TEXT NOT NULL CHECK (question_type IN ('single_choice', 'multi_select', 'true_false', 'open_question')),
  active_version_id TEXT,
  active_state TEXT NOT NULL DEFAULT 'draft',
  created_at TEXT NOT NULL
);

INSERT INTO quiz_questions_replacement
SELECT id, course_id, question_type, active_version_id, active_state, created_at
FROM quiz_questions;

DROP TABLE quiz_questions;
ALTER TABLE quiz_questions_replacement RENAME TO quiz_questions;

CREATE TABLE quiz_options_replacement (
  id TEXT PRIMARY KEY NOT NULL,
  question_version_id TEXT NOT NULL REFERENCES question_versions(id) ON DELETE CASCADE,
  option_key TEXT NOT NULL,
  text TEXT NOT NULL,
  is_correct INTEGER CHECK (is_correct IN (0, 1)),
  UNIQUE(question_version_id, option_key)
);

INSERT INTO quiz_options_replacement
SELECT id, question_version_id, option_key, text, is_correct
FROM quiz_options;

DROP TABLE quiz_options;
ALTER TABLE quiz_options_replacement RENAME TO quiz_options;

ALTER TABLE question_evidence ADD COLUMN quote_or_excerpt TEXT;
ALTER TABLE question_evidence ADD COLUMN source_revision_id TEXT;

CREATE INDEX idx_quiz_questions_course_state
  ON quiz_questions(course_id, active_state, created_at DESC);
CREATE INDEX idx_quiz_options_version
  ON quiz_options(question_version_id, option_key);

CREATE TRIGGER trg_quiz_option_insert_draft_only
BEFORE INSERT ON quiz_options
WHEN COALESCE((SELECT state FROM question_versions WHERE id = NEW.question_version_id), '') <> 'draft'
BEGIN
  SELECT RAISE(ABORT, 'question options can only be added to a draft version');
END;

CREATE TRIGGER trg_quiz_option_update_immutable
BEFORE UPDATE ON quiz_options
BEGIN
  SELECT RAISE(ABORT, 'question options are immutable');
END;

CREATE TRIGGER trg_quiz_question_active_version_guard
BEFORE UPDATE OF active_version_id, active_state ON quiz_questions
WHEN (NEW.active_state = 'active' AND NEW.active_version_id IS NULL)
 OR (NEW.active_version_id IS NOT NULL AND NOT EXISTS (
   SELECT 1 FROM question_versions
   WHERE id = NEW.active_version_id
     AND question_id = NEW.id
     AND state = 'approved'
 ))
BEGIN
  SELECT RAISE(ABORT, 'active question version must be approved and belong to the question');
END;

CREATE TRIGGER trg_quiz_question_type_immutable
BEFORE UPDATE OF question_type ON quiz_questions
BEGIN
  SELECT RAISE(ABORT, 'question type is immutable');
END;
