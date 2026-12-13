-- La clé primaire de `question_evidence` contient des colonnes nullables : SQLite
-- y considère deux NULL comme distincts, donc `INSERT OR IGNORE` laissait passer
-- la même preuve plusieurs fois (page seule, plage temporelle seule…). On garde la
-- première occurrence, comme `INSERT OR IGNORE`, puis un index unique sur les
-- valeurs normalisées empêche tout nouveau doublon.
DELETE FROM question_evidence
WHERE rowid NOT IN (
  SELECT MIN(rowid) FROM question_evidence
  GROUP BY question_id, material_id,
           COALESCE(page_number, -1), COALESCE(start_ms, -1), COALESCE(end_ms, -1)
);
CREATE UNIQUE INDEX idx_question_evidence_unique
  ON question_evidence(
    question_id, material_id,
    COALESCE(page_number, -1), COALESCE(start_ms, -1), COALESCE(end_ms, -1)
  );
