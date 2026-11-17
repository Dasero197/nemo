-- Plans immuables, sessions reprenables et réponses liées à une version UUID exacte.
ALTER TABLE quiz_sessions
  ADD COLUMN quiz_plan_id TEXT REFERENCES quiz_plans(id) ON DELETE RESTRICT;
ALTER TABLE quiz_sessions
  ADD COLUMN state TEXT NOT NULL DEFAULT 'in_progress'
  CHECK (state IN ('in_progress', 'completed', 'abandoned'));
ALTER TABLE quiz_sessions ADD COLUMN grade_json TEXT;
ALTER TABLE quiz_sessions ADD COLUMN correct_count INTEGER CHECK (correct_count IS NULL OR correct_count >= 0);
ALTER TABLE quiz_sessions ADD COLUMN score_basis_points INTEGER
  CHECK (score_basis_points IS NULL OR score_basis_points BETWEEN 0 AND 10000);
ALTER TABLE quiz_sessions ADD COLUMN elapsed_total_ms INTEGER
  CHECK (elapsed_total_ms IS NULL OR elapsed_total_ms >= 0);

ALTER TABLE quiz_answers
  ADD COLUMN question_version_id TEXT REFERENCES question_versions(id) ON DELETE RESTRICT;
ALTER TABLE quiz_answers ADD COLUMN grade_json TEXT;

-- Anciennes lignes conservent leur historique numérique. Les lignes qui trouvent
-- une version exacte sont enrichies ; les sessions sans plan restent non-reprises,
-- mais leurs réponses achevées restent disponibles pour les statistiques historiques.
UPDATE quiz_answers
SET question_version_id = (
  SELECT id FROM question_versions
  WHERE question_id = quiz_answers.question_id
    AND version_no = quiz_answers.question_version
)
WHERE question_version_id IS NULL;
UPDATE quiz_sessions
SET state = CASE WHEN finished_at IS NULL THEN 'abandoned' ELSE 'completed' END
WHERE quiz_plan_id IS NULL;

CREATE INDEX idx_quiz_sessions_course_state_started
  ON quiz_sessions(course_id, state, started_at DESC);
CREATE INDEX idx_quiz_answers_version_answered
  ON quiz_answers(question_version_id, answered_at DESC)
  WHERE question_version_id IS NOT NULL;
CREATE UNIQUE INDEX idx_quiz_answers_session_question
  ON quiz_answers(quiz_session_id, question_id)
  WHERE question_version_id IS NOT NULL;

-- The parent starts in `building`; child snapshots can only be inserted before
-- the one-way seal to `ready`. Every field except state is immutable.
CREATE TRIGGER quiz_plans_are_immutable
BEFORE UPDATE ON quiz_plans
WHEN NOT (
  OLD.state = 'building' AND NEW.state = 'ready'
  AND OLD.id = NEW.id
  AND OLD.scope_json = NEW.scope_json
  AND OLD.intent_text IS NEW.intent_text
  AND OLD.strategy = NEW.strategy
  AND OLD.model_run_id IS NEW.model_run_id
  AND OLD.plan_json = NEW.plan_json
  AND OLD.created_at = NEW.created_at
)
BEGIN
  SELECT RAISE(ABORT, 'quiz plans are immutable except for the initial seal');
END;
CREATE TRIGGER quiz_plan_questions_insert_only_while_building
BEFORE INSERT ON quiz_plan_questions
WHEN NOT EXISTS (
  SELECT 1 FROM quiz_plans WHERE id = NEW.quiz_plan_id AND state = 'building'
)
BEGIN
  SELECT RAISE(ABORT, 'quiz plan is sealed');
END;
CREATE TRIGGER quiz_plans_cannot_be_deleted
BEFORE DELETE ON quiz_plans
BEGIN
  SELECT RAISE(ABORT, 'quiz plans are immutable');
END;
CREATE TRIGGER quiz_plan_questions_are_immutable
BEFORE UPDATE ON quiz_plan_questions
BEGIN
  SELECT RAISE(ABORT, 'quiz plan question snapshots are immutable');
END;
CREATE TRIGGER quiz_plan_questions_cannot_be_deleted
BEFORE DELETE ON quiz_plan_questions
BEGIN
  SELECT RAISE(ABORT, 'quiz plan question snapshots are immutable');
END;

CREATE TRIGGER quiz_session_plan_must_exist
BEFORE INSERT ON quiz_sessions
WHEN NEW.quiz_plan_id IS NOT NULL
 AND NOT EXISTS (
   SELECT 1 FROM quiz_plans WHERE id = NEW.quiz_plan_id AND state = 'ready'
 )
BEGIN
  SELECT RAISE(ABORT, 'quiz session plan does not exist or is not sealed');
END;
CREATE TRIGGER quiz_session_identity_is_immutable
BEFORE UPDATE OF quiz_plan_id, course_id, selected_topics_json, question_count, started_at ON quiz_sessions
BEGIN
  SELECT RAISE(ABORT, 'quiz session identity is immutable');
END;
CREATE TRIGGER quiz_session_state_transition_is_valid
BEFORE UPDATE OF state ON quiz_sessions
WHEN NOT (
  NEW.state = OLD.state OR
  (OLD.state = 'in_progress' AND NEW.state IN ('completed', 'abandoned'))
)
BEGIN
  SELECT RAISE(ABORT, 'invalid quiz session state transition');
END;
CREATE TRIGGER quiz_session_completion_requires_full_grade
BEFORE UPDATE OF state ON quiz_sessions
WHEN NEW.state = 'completed' AND (
  NEW.grade_json IS NULL OR NEW.correct_count IS NULL OR
  NEW.score_basis_points IS NULL OR NEW.elapsed_total_ms IS NULL OR
  (SELECT COUNT(*) FROM quiz_answers WHERE quiz_session_id = NEW.id) <> NEW.question_count
)
BEGIN
  SELECT RAISE(ABORT, 'quiz session cannot complete before every answer is graded');
END;

CREATE TRIGGER quiz_answer_must_belong_to_open_plan
BEFORE INSERT ON quiz_answers
WHEN NEW.question_version_id IS NULL OR
     NOT EXISTS (
       SELECT 1
       FROM quiz_sessions s
       JOIN quiz_plan_questions pq
         ON pq.quiz_plan_id = s.quiz_plan_id
        AND pq.question_id = NEW.question_id
        AND pq.question_version_id = NEW.question_version_id
       WHERE s.id = NEW.quiz_session_id AND s.state = 'in_progress'
     )
BEGIN
  SELECT RAISE(ABORT, 'quiz answer is outside the frozen session plan');
END;
CREATE TRIGGER quiz_answers_are_immutable
BEFORE UPDATE ON quiz_answers
BEGIN
  SELECT RAISE(ABORT, 'quiz answers are immutable');
END;
CREATE TRIGGER quiz_answers_cannot_be_deleted
BEFORE DELETE ON quiz_answers
BEGIN
  SELECT RAISE(ABORT, 'quiz answers are immutable');
END;


CREATE TRIGGER quiz_session_grade_only_on_completion
BEFORE UPDATE OF grade_json, correct_count, score_basis_points, elapsed_total_ms ON quiz_sessions
WHEN OLD.state <> 'in_progress' OR NEW.state <> 'completed'
BEGIN
  SELECT RAISE(ABORT, 'quiz session grade can only be written at completion');
END;
CREATE TRIGGER quiz_session_finished_at_is_immutable
BEFORE UPDATE OF finished_at ON quiz_sessions
WHEN OLD.state <> 'in_progress'
BEGIN
  SELECT RAISE(ABORT, 'quiz session finish time is immutable');
END;
CREATE TRIGGER quiz_answer_timestamp_must_follow_session_start
BEFORE INSERT ON quiz_answers
WHEN NOT EXISTS (
  SELECT 1 FROM quiz_sessions s
  WHERE s.id = NEW.quiz_session_id
    AND NEW.answered_at >= s.started_at
)
BEGIN
  SELECT RAISE(ABORT, 'quiz answer predates its session');
END;
