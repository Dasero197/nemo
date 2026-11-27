-- Retirer une ressource du catalogue sans détruire sa provenance ni son historique de traitement.
ALTER TABLE materials ADD COLUMN archived_at TEXT;

CREATE INDEX idx_materials_active_course_created
  ON materials(course_id, created_at DESC)
  WHERE archived_at IS NULL;
