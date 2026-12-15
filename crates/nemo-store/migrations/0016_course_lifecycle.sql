-- Cycle de vie des cours : active → ended → archived.
-- `ended` fige l'ensemble des sources du cours (aucun import, lien ni retrait) tout
-- en laissant les traitements possibles ; il peut revenir à `active`. `archived`
-- rend le cours entièrement en lecture seule. SQLite ne sait pas modifier une
-- contrainte CHECK : la table est reconstruite, clés étrangères suspendues, puis
-- toutes les références sont vérifiées avant d'enregistrer l'étape.
CREATE TABLE courses_replacement (
  id TEXT PRIMARY KEY NOT NULL,
  academic_year_id TEXT NOT NULL REFERENCES academic_years(id) ON DELETE RESTRICT,
  name TEXT NOT NULL,
  slug TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'ended', 'archived')),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  transcription_profile_json TEXT NOT NULL DEFAULT '{}',
  UNIQUE (academic_year_id, slug)
);

INSERT INTO courses_replacement
  (id, academic_year_id, name, slug, status, created_at, updated_at, transcription_profile_json)
SELECT id, academic_year_id, name, slug, status, created_at, updated_at, transcription_profile_json
FROM courses;

DROP TABLE courses;
ALTER TABLE courses_replacement RENAME TO courses;
CREATE INDEX idx_courses_year_status ON courses(academic_year_id, status);
