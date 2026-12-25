-- Preserve source-manifest and output fingerprints after a run folder is pruned.
ALTER TABLE processing_runs ADD COLUMN input_manifest_sha256 TEXT
  CHECK (input_manifest_sha256 IS NULL OR
         (length(input_manifest_sha256) = 64 AND input_manifest_sha256 NOT GLOB '*[^0-9a-f]*'));
ALTER TABLE processing_runs ADD COLUMN input_manifest_size_bytes INTEGER
  CHECK (input_manifest_size_bytes IS NULL OR input_manifest_size_bytes >= 0);
ALTER TABLE processing_runs ADD COLUMN output_sha256 TEXT
  CHECK (output_sha256 IS NULL OR
         (length(output_sha256) = 64 AND output_sha256 NOT GLOB '*[^0-9a-f]*'));
ALTER TABLE processing_runs ADD COLUMN output_size_bytes INTEGER
  CHECK (output_size_bytes IS NULL OR output_size_bytes >= 0);
