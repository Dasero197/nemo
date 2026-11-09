# Matrice de conformité — Phase 0 et patchs 001 à 009

| Contrat | Implémentation dans le socle | État |
|---|---|---|
| Workspace multi-crates modulaire, sans microservices (§6.1) | Six crates fondatrices, puis adaptateurs spécialisés séparés | Livré et étendu en Phase 2 |
| Domaine indépendant de l'infrastructure (§6.1) | `nemo-domain` sans dépendance interne/infrastructure | Livré ; à préserver |
| UUIDv7 ou ULID (§4.2) | Newtypes UUIDv7 et références courtes | Livré |
| Vocabulaire année / cours / séance / ressource (§3) | Types distincts ; `Material` indépendant et importé dans la bibliothèque du cours | Livré pour les ressources importées |
| Provenance et modalité séparées (§3) | `SourceKind` demandé ; `MediaKind` détecté par signature | Livré pour les formats pris en charge |
| Sélection courante et références `last` / `@N` (§5.2) | Contexte et historique SQLite | Livré |
| `nemo init`, `doctor` (§4.1, §13) | CLI + layout + contrôles basiques | Première version livrée |
| SQLite, FK, migrations, FTS5 (§7.3, §8.6) | Migrations v1/v2, WAL, triggers FTS5, indexation des textes importés et recherche accent-insensible | Livré dans patch 003 |
| Configuration et vault séparés (§9.1, §9.2) | TOML non secret, `.nemo/`, dossiers | Livré |
| Originaux immuables, SHA-256 et provenance (§1.2, §12) | Import copie atomique, empreinte recalculée et manifeste par ressource | Livré dans patch 002 |
| Capture audio en direct (§4.4, §5.4, §8.1) | Énumération CPAL, session pause/reprise/arrêt, conversion PCM16, file SPSC bornée, writer WAV avec checkpoints et publication sans écrasement ; orchestration, manifeste, import et récupération non encore intégrés | 010-A livré ; 010-B validé automatiquement sur Fedora 44 (86 tests workspace, Clippy strict, rustdoc) ; validation micro réelle et 010-C restants |
| Réduction du bruit (§8.3) | Aucun moteur DeepFilterNet/RNNoise ; l'original reste protégé | Reporté — benchmark A/B requis avant toute valeur par défaut |
| Transcription ASR (§4.5, §5.5, §8.2) | Port `TranscriptionEngine`, adaptateur externe `whisper-cli`, parsing JSON segmenté, timestamps ms, options modèle/langue/threads, prompt initial et lexique bornés, job/run et artefacts bruts/canoniques versionnés | POC livré patches 006–007 ; benchmark réel et comparaison `whisper-rs` restent à faire |
| Progression des traitements (§7.1, §14) | Contrat `ExecutionProgress`, pourcentages natifs FFmpeg/Whisper, battements d'activité, progression CLI/NDJSON et persistance des pourcentages mesurés | Livré patch 008 |
| Correction humaine des transcriptions (§4.5, §7.2, §12) | `nemo transcript edit`, structure des segments protégée, révisions approuvées UUIDv7 chaînées, transcript brut immuable et index FTS5 mis à jour | Livré patch 009 ; validation utilisateur sur un vrai transcript à effectuer |
| Extraction PDF et OCR (§5.6, §8.4) | Aucun moteur prématuré | Reporté |
| Digest IA et revue (§5.7–5.8, §8.5) | Pas de digest factice ; provider à ajouter ensuite | Reporté |
| Quiz déterministe (§5.9, §10) | Schéma DB fondation, moteur pas encore exposé | Reporté |
| Web local / QR (§5.9, §8.7) | Pas de serveur en Phase 0 | Reporté |
| Backup / restore (§5.11, §12) | Schéma et emplacement réservés ; commande reportée | Reporté |
| Ingestion, déduplication et liens many-to-many (§4.3, §7, §12, §15) | Signature, SHA-256, stockage atomique, unicité par cours, liaisons transactionnelles | Livré et testé dans patch 002 |
| Manifestes de ressources (§7.2, §9.2) | `metadata.json` versionné, dossier `extracted/` réservé | Livré dans patch 002 |
| Recherche documentaire (§4.10, §7.3, §15 Phase 1) | Port `SearchRepository`, FTS5 synchronisé, `nemo find`, `nemo index rebuild` | Livré dans patch 003 ; contenu texte limité à 2 Mio |
| Jobs de traitement (§3, §7.1–7.2, §12) | `ProcessingJob`/`ProcessingRun`, transitions contrôlées, progression monotone, limites de tentatives, historique de runs | Livré dans patch 004 |
| Inspection et normalisation audio (§4.5, §5.5, §8.1, §8.2) | Port `AudioEngine`, adaptateur `nemo-media` FFprobe/FFmpeg, WAV PCM 16 kHz mono, sortie dérivée immuable et job/run traçable | Livré patch 005 |
| Persistance des jobs (§7, §8.6) | Migration 0004, SQLite transactionnel, états/erreurs/compteurs, un run par tentative | Livré dans patch 004 |
| Commandes de diagnostic des traitements (§5) | `nemo jobs list|show|retry|cancel`, sortie JSON et résolution par préfixe | Livré dans patch 004 ; la création est utilisée par les futurs cas d'usage applicatifs |
| Tests / CI (§14) | Scripts stricts, tests unitaires et workflow Actions | Infrastructure livrée ; exécution cible attendue |

Cette matrice décrit les éléments effectivement présents dans l’arbre de travail du patch 010-B ; la validation automatisée sur Fedora 44 est réussie, mais le test microphone réel et l’intégration de la capture au flux applicatif restent à réaliser. Elle ne signifie pas que la Phase 2 ou le produit NEMO v1.0 sont achevés. L’orchestration/récupération de capture, les benchmarks ASR comparatifs, l’évaluation du débruitage, l’extraction PDF/OCR, le digest IA, les quiz et la sauvegarde restent à livrer dans leurs incréments correspondants.
