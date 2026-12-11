-- Provenance des packages importés (`nemo import`). Les entités importées gardent
-- leurs UUIDv7 d'origine ; ces tables gardent la trace de leur origine et rendent
-- un réimport du même package dans le même contexte idempotent.
CREATE TABLE imported_packages (
  import_id TEXT PRIMARY KEY NOT NULL,
  package_id TEXT NOT NULL,
  archive_sha256 TEXT NOT NULL CHECK (length(archive_sha256) = 64),
  source_vault_id TEXT NOT NULL,
  scope_kind TEXT NOT NULL,
  root_origin_id TEXT NOT NULL,
  target_key TEXT NOT NULL,
  format_version TEXT NOT NULL,
  imported_at TEXT NOT NULL,
  report_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX idx_imported_packages_package ON imported_packages(package_id, imported_at);

CREATE TABLE import_entity_origins (
  import_id TEXT NOT NULL REFERENCES imported_packages(import_id) ON DELETE CASCADE,
  entity_type TEXT NOT NULL,
  local_id TEXT NOT NULL,
  origin_id TEXT NOT NULL,
  PRIMARY KEY (import_id, entity_type, local_id)
);
CREATE INDEX idx_import_entity_origins_local ON import_entity_origins(entity_type, local_id);
