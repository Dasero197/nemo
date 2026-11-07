-- Keep the FTS5 projection synchronized with the canonical search_documents table.
-- Row IDs are shared so updates/deletes can remove the exact indexed row.
CREATE TRIGGER search_documents_ai AFTER INSERT ON search_documents BEGIN
  INSERT INTO search_fts(rowid, target_type, target_id, content)
  VALUES (new.rowid, new.target_type, new.target_id, new.content);
END;

CREATE TRIGGER search_documents_ad AFTER DELETE ON search_documents BEGIN
  DELETE FROM search_fts WHERE rowid = old.rowid;
END;

CREATE TRIGGER search_documents_au AFTER UPDATE ON search_documents BEGIN
  DELETE FROM search_fts WHERE rowid = old.rowid;
  INSERT INTO search_fts(rowid, target_type, target_id, content)
  VALUES (new.rowid, new.target_type, new.target_id, new.content);
END;

-- Rebuild the projection from the canonical table, including data created by v1.
DELETE FROM search_fts;
INSERT INTO search_fts(rowid, target_type, target_id, content)
SELECT rowid, target_type, target_id, content FROM search_documents;
