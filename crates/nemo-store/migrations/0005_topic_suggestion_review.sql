-- Enrichit les suggestions de topics sans modifier le format des lignes historiques.
ALTER TABLE tag_suggestions ADD COLUMN reason TEXT NOT NULL DEFAULT '';
ALTER TABLE tag_suggestions ADD COLUMN evidence_json TEXT NOT NULL DEFAULT '[]';
CREATE INDEX idx_tag_suggestions_state_target ON tag_suggestions(state,target_type,target_id,created_at);
