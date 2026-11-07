-- Baseline initiale du contrat Nemo v1.0. Les migrations publiées ne sont jamais réécrites.
CREATE TABLE academic_years (
  id TEXT PRIMARY KEY NOT NULL,
  label TEXT NOT NULL UNIQUE,
  start_date TEXT,
  end_date TEXT,
  timezone TEXT NOT NULL,
  is_active INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1)),
  created_at TEXT NOT NULL,
  CHECK (start_date IS NULL OR end_date IS NULL OR start_date <= end_date)
);
CREATE UNIQUE INDEX idx_academic_years_one_active ON academic_years(is_active) WHERE is_active = 1;

CREATE TABLE courses (
  id TEXT PRIMARY KEY NOT NULL,
  academic_year_id TEXT NOT NULL REFERENCES academic_years(id) ON DELETE RESTRICT,
  name TEXT NOT NULL,
  slug TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'archived')),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE (academic_year_id, slug)
);
CREATE INDEX idx_courses_year_status ON courses(academic_year_id, status);

CREATE TABLE sessions (
  id TEXT PRIMARY KEY NOT NULL,
  course_id TEXT NOT NULL REFERENCES courses(id) ON DELETE RESTRICT,
  session_date TEXT NOT NULL,
  title TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'new' CHECK (status IN ('new', 'sources_added', 'processing', 'needs_review', 'ready_for_revision', 'archived')),
  summary TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX idx_sessions_course_date ON sessions(course_id, session_date DESC);

CREATE TABLE materials (
  id TEXT PRIMARY KEY NOT NULL,
  course_id TEXT NOT NULL REFERENCES courses(id) ON DELETE RESTRICT,
  source_kind TEXT NOT NULL CHECK (source_kind IN ('professor_lecture', 'professor_material', 'exercise', 'personal_note', 'external_reference', 'other')),
  media_kind TEXT NOT NULL CHECK (media_kind IN ('audio', 'pdf', 'image', 'document', 'text', 'other')),
  original_name TEXT NOT NULL,
  stored_path TEXT NOT NULL,
  sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
  size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
  metadata_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL,
  UNIQUE(course_id, sha256)
);
CREATE INDEX idx_materials_course_created ON materials(course_id, created_at DESC);

CREATE TABLE session_materials (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  material_id TEXT NOT NULL REFERENCES materials(id) ON DELETE RESTRICT,
  role TEXT NOT NULL DEFAULT 'source',
  linked_at TEXT NOT NULL,
  PRIMARY KEY (session_id, material_id)
);
CREATE INDEX idx_session_materials_material ON session_materials(material_id);

CREATE TABLE processing_jobs (
  id TEXT PRIMARY KEY NOT NULL,
  target_type TEXT NOT NULL,
  target_id TEXT NOT NULL,
  job_type TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled', 'interrupted')),
  progress REAL NOT NULL DEFAULT 0 CHECK (progress >= 0 AND progress <= 1),
  stage TEXT,
  started_at TEXT,
  finished_at TEXT,
  error_code TEXT,
  error_message TEXT,
  created_at TEXT NOT NULL
);
CREATE INDEX idx_processing_jobs_state ON processing_jobs(state, created_at);

CREATE TABLE processing_runs (
  id TEXT PRIMARY KEY NOT NULL,
  job_id TEXT NOT NULL REFERENCES processing_jobs(id) ON DELETE RESTRICT,
  engine TEXT NOT NULL,
  engine_version TEXT,
  model_id TEXT,
  options_json TEXT NOT NULL DEFAULT '{}',
  prompt_version TEXT,
  input_manifest_path TEXT NOT NULL,
  output_path TEXT,
  schema_version TEXT,
  validation_state TEXT NOT NULL DEFAULT 'pending',
  created_at TEXT NOT NULL
);
CREATE TABLE transcript_segments (
  id TEXT PRIMARY KEY NOT NULL,
  run_id TEXT NOT NULL REFERENCES processing_runs(id) ON DELETE CASCADE,
  start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
  end_ms INTEGER NOT NULL CHECK (end_ms >= start_ms),
  text TEXT NOT NULL,
  speaker_label TEXT,
  confidence REAL
);
CREATE INDEX idx_transcript_segments_run_time ON transcript_segments(run_id, start_ms);
CREATE TABLE extracted_blocks (
  id TEXT PRIMARY KEY NOT NULL,
  run_id TEXT NOT NULL REFERENCES processing_runs(id) ON DELETE CASCADE,
  page_number INTEGER,
  block_index INTEGER NOT NULL,
  block_kind TEXT NOT NULL,
  text TEXT NOT NULL,
  confidence REAL,
  bbox_json TEXT
);
CREATE INDEX idx_extracted_blocks_run_page ON extracted_blocks(run_id, page_number, block_index);

CREATE TABLE topics (
  id TEXT PRIMARY KEY NOT NULL,
  course_id TEXT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  slug TEXT NOT NULL,
  parent_id TEXT REFERENCES topics(id) ON DELETE SET NULL,
  aliases_json TEXT NOT NULL DEFAULT '[]',
  description TEXT,
  review_state TEXT NOT NULL DEFAULT 'approved',
  UNIQUE(course_id, slug)
);
CREATE TABLE topic_relations (
  id TEXT PRIMARY KEY NOT NULL,
  source_topic_id TEXT NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  target_topic_id TEXT NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  relation_kind TEXT NOT NULL,
  origin TEXT NOT NULL,
  confidence REAL,
  approved_at TEXT,
  CHECK (source_topic_id <> target_topic_id)
);
CREATE TABLE session_topics (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  topic_id TEXT NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  origin TEXT NOT NULL,
  confidence REAL,
  PRIMARY KEY(session_id, topic_id)
);
CREATE TABLE material_topics (
  material_id TEXT NOT NULL REFERENCES materials(id) ON DELETE CASCADE,
  topic_id TEXT NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  origin TEXT NOT NULL,
  confidence REAL,
  PRIMARY KEY(material_id, topic_id)
);
CREATE TABLE tag_suggestions (
  id TEXT PRIMARY KEY NOT NULL,
  target_type TEXT NOT NULL,
  target_id TEXT NOT NULL,
  suggested_label TEXT,
  canonical_topic_id TEXT REFERENCES topics(id) ON DELETE SET NULL,
  model_run_id TEXT,
  confidence REAL,
  state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'accepted', 'rejected')),
  created_at TEXT NOT NULL
);
CREATE TABLE digest_items (
  id TEXT PRIMARY KEY NOT NULL,
  run_id TEXT NOT NULL REFERENCES processing_runs(id) ON DELETE CASCADE,
  item_type TEXT NOT NULL,
  content_json TEXT NOT NULL,
  review_state TEXT NOT NULL CHECK (review_state IN ('draft', 'needs_review', 'unsupported', 'approved', 'rejected'))
);
CREATE TABLE evidence_refs (
  id TEXT PRIMARY KEY NOT NULL,
  digest_item_id TEXT NOT NULL REFERENCES digest_items(id) ON DELETE CASCADE,
  material_id TEXT NOT NULL REFERENCES materials(id) ON DELETE RESTRICT,
  page_number INTEGER,
  start_ms INTEGER,
  end_ms INTEGER,
  quote_or_excerpt TEXT,
  CHECK (page_number IS NOT NULL OR (start_ms IS NOT NULL AND end_ms IS NOT NULL))
);

CREATE TABLE quiz_questions (
  id TEXT PRIMARY KEY NOT NULL,
  course_id TEXT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
  question_type TEXT NOT NULL CHECK (question_type IN ('single_choice', 'multi_select', 'true_false')),
  active_version_id TEXT,
  active_state TEXT NOT NULL DEFAULT 'draft',
  created_at TEXT NOT NULL
);
CREATE TABLE question_versions (
  id TEXT PRIMARY KEY NOT NULL,
  question_id TEXT NOT NULL REFERENCES quiz_questions(id) ON DELETE CASCADE,
  version_no INTEGER NOT NULL CHECK (version_no > 0),
  payload_json TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('draft', 'pending_review', 'approved', 'rejected', 'archived')),
  created_at TEXT NOT NULL,
  approved_at TEXT,
  UNIQUE(question_id, version_no)
);
CREATE TABLE quiz_options (
  id TEXT PRIMARY KEY NOT NULL,
  question_version_id TEXT NOT NULL REFERENCES question_versions(id) ON DELETE CASCADE,
  option_key TEXT NOT NULL,
  text TEXT NOT NULL,
  is_correct INTEGER NOT NULL CHECK (is_correct IN (0, 1)),
  UNIQUE(question_version_id, option_key)
);
CREATE TABLE question_topics (
  question_id TEXT NOT NULL REFERENCES quiz_questions(id) ON DELETE CASCADE,
  topic_id TEXT NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  PRIMARY KEY(question_id, topic_id)
);
CREATE TABLE question_evidence (
  question_id TEXT NOT NULL REFERENCES quiz_questions(id) ON DELETE CASCADE,
  material_id TEXT NOT NULL REFERENCES materials(id) ON DELETE RESTRICT,
  page_number INTEGER,
  start_ms INTEGER,
  end_ms INTEGER,
  PRIMARY KEY(question_id, material_id, page_number, start_ms, end_ms)
);
CREATE TABLE quiz_plans (
  id TEXT PRIMARY KEY NOT NULL,
  scope_json TEXT NOT NULL,
  intent_text TEXT,
  strategy TEXT NOT NULL,
  model_run_id TEXT,
  plan_json TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'draft',
  created_at TEXT NOT NULL
);
CREATE TABLE quiz_plan_questions (
  quiz_plan_id TEXT NOT NULL REFERENCES quiz_plans(id) ON DELETE CASCADE,
  question_id TEXT NOT NULL REFERENCES quiz_questions(id) ON DELETE RESTRICT,
  question_version_id TEXT NOT NULL REFERENCES question_versions(id) ON DELETE RESTRICT,
  position INTEGER NOT NULL CHECK (position > 0),
  selection_reason TEXT,
  PRIMARY KEY(quiz_plan_id, position),
  UNIQUE(quiz_plan_id, question_id)
);
CREATE TABLE assistance_runs (
  id TEXT PRIMARY KEY NOT NULL,
  purpose TEXT NOT NULL,
  provider TEXT NOT NULL,
  model TEXT NOT NULL,
  input_manifest_path TEXT NOT NULL,
  output_path TEXT,
  validation_state TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE quiz_sessions (
  id TEXT PRIMARY KEY NOT NULL,
  course_id TEXT REFERENCES courses(id) ON DELETE SET NULL,
  selected_topics_json TEXT NOT NULL DEFAULT '[]',
  question_count INTEGER NOT NULL CHECK (question_count >= 0),
  started_at TEXT NOT NULL,
  finished_at TEXT
);
CREATE TABLE quiz_answers (
  id TEXT PRIMARY KEY NOT NULL,
  quiz_session_id TEXT NOT NULL REFERENCES quiz_sessions(id) ON DELETE CASCADE,
  question_id TEXT NOT NULL REFERENCES quiz_questions(id) ON DELETE RESTRICT,
  question_version INTEGER NOT NULL,
  selected_options_json TEXT NOT NULL,
  is_correct INTEGER NOT NULL CHECK (is_correct IN (0, 1)),
  elapsed_ms INTEGER CHECK (elapsed_ms IS NULL OR elapsed_ms >= 0),
  answered_at TEXT NOT NULL
);
CREATE TABLE question_reports (
  id TEXT PRIMARY KEY NOT NULL,
  question_id TEXT NOT NULL REFERENCES quiz_questions(id) ON DELETE CASCADE,
  reason TEXT NOT NULL,
  details TEXT,
  state TEXT NOT NULL DEFAULT 'pending',
  created_at TEXT NOT NULL
);

CREATE TABLE search_documents (
  id TEXT PRIMARY KEY NOT NULL,
  target_type TEXT NOT NULL,
  target_id TEXT NOT NULL,
  content TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE(target_type, target_id)
);
CREATE VIRTUAL TABLE search_fts USING fts5(
  target_type UNINDEXED, target_id UNINDEXED, content,
  tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE app_context (
  singleton_id INTEGER PRIMARY KEY CHECK (singleton_id = 1),
  academic_year_id TEXT REFERENCES academic_years(id) ON DELETE SET NULL,
  course_id TEXT REFERENCES courses(id) ON DELETE SET NULL,
  session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL
);
INSERT INTO app_context(singleton_id) VALUES (1);
CREATE TABLE recent_selections (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  entity_type TEXT NOT NULL CHECK (entity_type IN ('course', 'session')),
  entity_id TEXT NOT NULL,
  selected_at TEXT NOT NULL
);
CREATE INDEX idx_recent_selections_time ON recent_selections(selected_at DESC, id DESC);
