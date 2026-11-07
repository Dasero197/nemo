-- Persist a human-readable title separately from the searchable body.
-- Existing material documents recover their title from the canonical materials table.
ALTER TABLE search_documents ADD COLUMN title TEXT NOT NULL DEFAULT '';

UPDATE search_documents
SET title = COALESCE(
    (SELECT original_name FROM materials WHERE materials.id = search_documents.target_id),
    target_id
)
WHERE title = '';
