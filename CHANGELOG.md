# Changelog

## [0.1.0] — 2026-11-06

### Added

- Workspace Rust initial à six crates.
- Fondations domaine : UUIDv7, années académiques, cours, séances, ressources et états de jobs.
- Ports de persistance, adaptateur SQLite, migration initiale et FTS5.
- Vault portable, configuration TOML, validation du fuseau IANA, empreinte SHA-256 et écritures atomiques.
- Cas d'usage Phase 0 et commandes CLI initiales.
- Tests de base, scripts de qualité, documentation et CI.

### Not yet implemented

- Ingestion, transcription, OCR, génération digest IA, revue, quiz, web local, export et backup/restore.

## Unreleased — patch 003

- Ajout de l'indexation FTS5 locale des ressources importées et de `nemo find`.
- Ajout de la migration SQLite v2, des triggers de synchronisation et de `nemo index rebuild`.
- Recherche accent-insensible et validation de la syntaxe de recherche utilisateur.

## Unreleased — patch 003.1

- Persist human-readable search result titles independently from indexed body text.
- Add SQLite migration v3 to backfill titles for existing material search documents.
- Allow the verification script to skip formatting checks while formatting is deferred.


## Unreleased — patch 006

- Add the `TranscriptionEngine` port and normalized transcript types to `nemo-core`.
- Add `nemo-asr`, an external `whisper-cli` adapter with bounded process output, timeout, JSON validation and millisecond timestamps.
- Add `nemo transcribe` with language/thread/model options and persisted processing job/run artifacts.
- Add explicit whisper.cpp build and GGML model download scripts pinned to upstream v1.9.5.
- Record model, normalized audio, raw JSON and canonical transcript fingerprints; retain source audio unchanged.
