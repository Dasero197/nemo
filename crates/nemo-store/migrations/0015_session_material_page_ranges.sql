-- Portion d'un document paginé retenue pour une séance. NULL : le document entier.
-- Le fichier reste entier dans le vault ; seule la consommation par la séance
-- (digest, compaction, questions) est restreinte. Forme canonique `1-5,12,20-30`,
-- produite et validée par nemo-domain (`PageRanges`).
ALTER TABLE session_materials ADD COLUMN page_ranges TEXT
  CHECK (page_ranges IS NULL OR (length(page_ranges) > 0 AND page_ranges NOT GLOB '*[^0-9,-]*'));
