CREATE TABLE materials_replacement (
  id TEXT PRIMARY KEY NOT NULL,
  course_id TEXT NOT NULL REFERENCES courses(id) ON DELETE RESTRICT,
  source_kind TEXT NOT NULL CHECK (source_kind IN ('professor_lecture', 'professor_material', 'exercise', 'lab_report', 'personal_note', 'external_reference', 'other')),
  media_kind TEXT NOT NULL CHECK (media_kind IN ('audio', 'pdf', 'image', 'document', 'text', 'other')),
  original_name TEXT NOT NULL,
  stored_path TEXT NOT NULL,
  sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
  size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
  metadata_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL,
  UNIQUE(course_id, sha256)
);

INSERT INTO materials_replacement
SELECT id, course_id, source_kind, media_kind, original_name, stored_path,
       sha256, size_bytes, metadata_json, created_at
FROM materials;

DROP TABLE materials;
ALTER TABLE materials_replacement RENAME TO materials;
CREATE INDEX idx_materials_course_created ON materials(course_id, created_at DESC);
