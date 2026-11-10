# Changelog

## Unreleased — patch 010-B (validation automatisée réussie sur Fedora 44)

- Ajouter une session CPAL contrôlable (pause, reprise, arrêt) et convertir les formats d'entrée pris en charge (dont I24/U24) en PCM16.
- Transférer les échantillons via une file SPSC bornée ; le callback ne réalise aucune opération disque ni synchronisation bloquante.
- Écrire le WAV depuis un thread dédié, synchroniser dès le démarrage puis à chaque checkpoint le `.partial.wav`, et publier le résultat sans écraser une destination existante.
- Exposer les erreurs de périphérique, de callback, de saturation et de writer ; ajouter des tests synthétiques du cycle du WAV.
- Publier les exécutables factices FFprobe uniquement après écriture et changement de permissions, par renommage atomique, pour éviter la course `ETXTBSY` en test.
- Validation automatisée sur Fedora 44 : compilation workspace, Clippy strict, rustdoc et 86 tests réussis. La capture avec microphone physique reste à valider manuellement.
- Le staging applicatif, les jobs/runs, le manifeste, les commandes `record`/`recover` et l'import restent à faire dans 010-C.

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

## Unreleased — patch 007

- Add optional initial context and a bounded, deduplicated technical lexicon to Whisper transcription options.
- Parse UTF-8 lexicon files and validate language, thread, prompt and term limits before invoking Whisper.
- Persist the exact effective prompt and lexicon in the canonical transcription artifact.

## Unreleased — patch 008

- Add a common execution-progress contract for long-running local adapters.
- Report native Whisper and FFmpeg percentages, plus stage/activity heartbeats for FFprobe and version checks.
- Render terminal progress and emit NDJSON progress events on `stderr` while preserving result output on `stdout`.
- Persist measured percentages in processing jobs without writing heartbeat events to SQLite.

## Unreleased — patch 009

- Add `nemo transcript edit <JOB_REF> <RUN_REF>` with an external editor and a protected JSON edit format.
- Create immutable, approved, UUIDv7-linked transcription revisions without modifying raw transcripts or previous revisions.
- Preserve timestamps, segment order/count and speaker/confidence metadata; reject empty text and stale drafts.
- Update the FTS5 document for the transcript run to use the latest human-approved revision.
- Add end-to-end coverage for revision persistence, reload, chaining, stale-draft rejection and raw-artifact immutability.


## Unreleased — patch 010-C2

- Add interactive `nemo ingest record` with explicit session/source/device, pause/resume/stop controls and a hard refusal of unbounded JSON/non-interactive recording.
- Add `nemo ingest recover` discovery for versioned partial/ready capture manifests, including orphaned paused captures, safe WAV checkpoint inspection and explicit import by capture ID.
- Mark abandoned recording/paused capture jobs/runs as interrupted without rewriting the original run or interrupting a later retry.
- Promote partial WAVs only after validating the last durable checkpoint, truncate uncheckpointed tails, preserve files on import failure and keep import idempotent through source SHA-256 deduplication.
- Add application and CLI parsing tests for interrupted/paused capture recovery; require a pre-capture confirmation and scope interactive import to the selected session.
