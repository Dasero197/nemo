-- Indexes and guards for the immutable question/version model.
CREATE INDEX IF NOT EXISTS idx_quiz_questions_course_state
  ON quiz_questions(course_id, active_state, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_question_versions_question_version
  ON question_versions(question_id, version_no DESC);
CREATE INDEX IF NOT EXISTS idx_question_versions_state_created
  ON question_versions(state, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_quiz_options_version
  ON quiz_options(question_version_id, option_key);
CREATE INDEX IF NOT EXISTS idx_question_topics_topic
  ON question_topics(topic_id, question_id);
CREATE INDEX IF NOT EXISTS idx_question_evidence_material
  ON question_evidence(material_id, question_id);

-- A version's content is append-only. Review state and approval timestamp are
-- the only mutable columns; corrections always create a new version.
CREATE TRIGGER IF NOT EXISTS trg_question_version_payload_immutable
BEFORE UPDATE OF question_id, version_no, payload_json, created_at ON question_versions
BEGIN
  SELECT RAISE(ABORT, 'question version content is immutable');
END;

CREATE TRIGGER IF NOT EXISTS trg_question_version_state_transition
BEFORE UPDATE OF state ON question_versions
WHEN NOT (
  OLD.state = NEW.state
  OR (OLD.state = 'draft' AND NEW.state IN ('pending_review', 'rejected', 'archived'))
  OR (OLD.state = 'pending_review' AND NEW.state IN ('approved', 'rejected', 'archived'))
  OR (OLD.state IN ('approved', 'rejected') AND NEW.state = 'archived')
)
BEGIN
  SELECT RAISE(ABORT, 'invalid question version state transition');
END;

-- Normalized options are immutable; they can only be inserted while the
-- parent version is still a draft.
CREATE TRIGGER IF NOT EXISTS trg_quiz_option_insert_draft_only
BEFORE INSERT ON quiz_options
WHEN COALESCE((SELECT state FROM question_versions WHERE id = NEW.question_version_id), '') <> 'draft'
BEGIN
  SELECT RAISE(ABORT, 'question options can only be added to a draft version');
END;

CREATE TRIGGER IF NOT EXISTS trg_quiz_option_update_immutable
BEFORE UPDATE ON quiz_options
BEGIN
  SELECT RAISE(ABORT, 'question options are immutable');
END;

-- An active pointer may only reference an approved version belonging to the
-- same question. The application activates the version transactionally.
CREATE TRIGGER IF NOT EXISTS trg_quiz_question_active_version_guard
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

CREATE TRIGGER IF NOT EXISTS trg_quiz_question_type_immutable
BEFORE UPDATE OF question_type ON quiz_questions
BEGIN
  SELECT RAISE(ABORT, 'question type is immutable');
END;
