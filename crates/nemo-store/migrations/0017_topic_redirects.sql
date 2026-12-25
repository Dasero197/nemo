-- Les versions de questions sont immuables et portent les identifiants de leurs
-- notions dans leur contenu. Quand deux notions fusionnent, la notion absorbée
-- disparaît : cette table garde vers quelle notion ses références doivent être
-- lues (tirage de quiz, historique, révision). Une seule étape suffit : la
-- fusion suivante met aussi à jour les redirections qui visaient la notion
-- absorbée.
CREATE TABLE topic_redirects (
  absorbed_topic_id TEXT PRIMARY KEY NOT NULL,
  kept_topic_id TEXT NOT NULL REFERENCES topics(id) ON DELETE CASCADE
);
CREATE INDEX idx_topic_redirects_kept ON topic_redirects(kept_topic_id);
