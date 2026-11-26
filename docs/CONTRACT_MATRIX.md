# Matrice de conformité — socle et incréments livrés (mise à jour 20 novembre 2026)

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
| Capture audio en direct (§4.4, §5.4, §8.1) | Énumération CPAL, session pause/reprise/arrêt, conversion PCM16, file SPSC bornée, writer WAV avec checkpoints, manifeste, jobs/runs, import lié à une séance, CLI interactive et récupération explicite des partial/ready/paused | 010-A/B/C1 validés sur Fedora ; 010-C2 implémenté et validation cible à effectuer ; test micro réel, benchmarks ASR et évaluation débruitage restants |
| Réduction du bruit (§8.3) | Aucun moteur DeepFilterNet/RNNoise ; l'original reste protégé | Reporté — benchmark A/B requis avant toute valeur par défaut |
| Transcription ASR (§4.5, §5.5, §8.2) | Port `TranscriptionEngine`, adaptateur externe `whisper-cli`, parsing JSON segmenté, timestamps ms, options modèle/langue/threads, prompt initial et lexique bornés, job/run et artefacts bruts/canoniques versionnés | POC livré patches 006–007 ; benchmark réel et comparaison `whisper-rs` restent à faire |
| Progression des traitements (§7.1, §14) | Contrat `ExecutionProgress`, pourcentages natifs FFmpeg/Whisper, battements d'activité, progression CLI/NDJSON et persistance des pourcentages mesurés | Livré patch 008 ; incrément 5.8 enveloppe audio inspect/normalize/transcribe et Digest run dans `OperationEvent` sans remplacer les callbacks natifs |
| Correction humaine des transcriptions (§4.5, §7.2, §12) | `nemo transcript edit`, structure des segments protégée, révisions approuvées UUIDv7 chaînées, transcript brut immuable et index FTS5 mis à jour | Livré patch 009 ; validation utilisateur sur un vrai transcript à effectuer |
| Extraction PDF et OCR (§5.6, §8.4) | Poppler natif par page ; `pdfimages -list` détecte les pages avec images ; OCR Tesseract explicite des images intégrées, avec rendu `pdftoppm` de secours pour pages à texte natif très faible ; blocs `native`/`ocr` séparés, doublons sûrs supprimés et chevauchements possibles signalés ; job/run immuables, artefact JSON v2 avec empreinte source, index FTS5 | Extraction mixte livrée dans patch 024 ; coordonnées, confiances par mot, hash de page, timeout et progression détaillée restent à compléter ; validation sur supports réels requise |
| Digest IA et revue (§5.7–5.8, §8.5) | Providers HTTP natifs/compatibles, sortie JSON structurée, validation des preuves, jobs/runs immuables, revue versionnée, édition, approbation/rejet, adoption sélective, comparaison des générations, pipeline Map-Reduce, checkpoints Map/Reduce, retry/fallback, quotas runtime et reprise CLI | V1 et Digest v2 conservés ; patches Digest 001–007 livrent segmentation, contrats de fragments, Map, Reduce hiérarchique, checkpoints et reprise par unité ; patches 008–010 ajoutent retry, fallback et runtime RPM/TPM/concurrence/cooldown ; patch 011 expose la liste/reprise CLI ; patch 012 ajoute les scénarios E2E mixtes, de charge et de panne. Les estimations de tokens restent heuristiques et les validations avec de vrais fournisseurs/documents restent des essais d’acceptation |
| Taxonomie des topics (§3, §7, §18.4) | Topics canoniques par cours, hiérarchie parent/enfant, noms/slugs/aliases, relations orientées et associations ; suggestions IA bornées aux sources/topics autorisés avec preuves vérifiées, run d'assistance immuable, états pending/accepted/rejected et acceptation transactionnelle | Gestion manuelle patch 028 et suggestions/revue humaine patch 032 livrées ; enrichissement automatique continu, relations IA et rattachement automatique de masse restent à compléter |
| Revue humaine itérative transversale (§4.8, §18.2, Annexe D) | Modèle générique d'itération, options par élément, réponses/corrections structurées, choix provisoires, curseur/derniers choix persistés, révision, recap/confirmation, suspension/reprise/annulation, unique itération ouverte par vault ; adaptateurs topics, questions et digest | Infrastructure topics/digest livrée patch 033 ; incrément 5.5 raccorde les contrats de démarrage/questions et les commandes CLI de cycle de vie. Vérifier l'expérience complète et la parité entre adaptateurs ; revue quiz et correction de transcription restent à évaluer séparément |
| Banque de questions et versions (§7, §10) | Contrats domaine `QuestionPayload`/`QuizQuestion`/`QuestionVersion`, validation mono/multi/vrai-faux, preuves page/temps, associations topics, persistance SQLite transactionnelle, versions append-only, CLI `new/list/show/versions/revise/archive` et archivage transactionnel (patches 037/039) | Fondation et gestion CLI livrées ; revue interactive des versions, sélection, notation, sessions et statistiques restent à intégrer |
| Quiz déterministe (§5.9, §10) | Sélection/correction déterministes, sessions persistées, statistiques par cours/thème, Anki TSV et commandes `nemo quiz` / `nemo stats` | Intégration livrée patch 052 ; tests CLI, applicatifs, moteur et store validés par l'utilisateur |
| Web local / QR (§5.9, §8.7) | Serveur Axum éphémère, bind loopback par défaut pour les quiz, LAN temporaire pour les transferts, QR/token TTL, UI responsive et routes limitées au cas d'usage actif | Quiz : patches 053–055a validés. Import fichier : patch 073 avec jeton à usage unique, un transfert max 512 Mio et arrêt après réception ; essai téléphone/PC réel à confirmer |
| Provenances des ressources | Provenance intellectuelle et format séparés ; `exercise` identifie les supports de TP, `lab_report` leurs comptes rendus/résultats, tous deux transmis comme provenances distinctes au digest | Patch 073 : nouvelle provenance et migration SQLite préservant les ressources/liens existants |
| Backup / restore (§5.11, §12) | SQLite Backup API, snapshot du vault et manifest SHA-256, catalogue/vérification, dry-run et restauration dans un dossier neuf, migrations et FTS5 reconstruits, prévalidation de l'espace estimé | Patches 056–059b ; patch 071 ajoute précontrôle de capacité avec marge estimée ; restauration réelle sur un deuxième emplacement à confirmer |
| Assistant de configuration et secrets | `nemo setup` interactif pour vault, fuseau, fournisseur et profil IA ; saisie masquée facultative d'un secret et stockage trousseau, avec repli par variable d'environnement | Patches 060–060b et 070 ; patch 074 ajoute le parcours de credential dans `setup` et le test E2E vault/profil/defaults ; accès réel au coffre système de la machine cible reste à confirmer |
| Export PDF et kit de thèmes | Digest approuvé vers modèle documentaire normalisé, Typst, profils, filtres, niveau de détail, thèmes TOML/templates `.typ`, manifeste SHA-256 et titres de provenance | Patches 061–066 implémentés ; tests ciblés, compilation Typst réelle et vérification workspace réussis. Inspection visuelle sur supports réels et contrôles supplémentaires d'intégrité/publication restent à valider |
| Historisation Git | `status`, `log`, `diff`, checkpoint à chemins autorisés, sync vers upstream configuré et restauration vers une destination neuve ; passthrough direct `nemo history -- <git-args>` | Patchs 067–068 implémentés ; filtres anti-base/binaire, confirmation checkpoint/push, copie de restauration sans écrasement et tests avec dépôts locaux |
| Sorties CLI humaines | `--json` pour les machines ; sorties pretty cohérentes pour les personnes (tableaux, couleurs, emphases, progression) | Patch 072 : rendu générique et vues dédiées (doctor, sauvegardes, audio, quiz, revue/questions) avec tableaux/libellés/statuts ; couleurs désactivables via `NO_COLOR`, ouverture opt-in ; harmonisation restante et validation terminal à poursuivre |
| Ingestion, déduplication et liens many-to-many (§4.3, §7, §12, §15) | Signature, SHA-256, stockage atomique, unicité par cours, liaisons transactionnelles ; import depuis fichier local ou upload réseau éphémère | Patchs 002 et 073 ; upload sans filtre de format côté navigateur, détection habituelle côté Nemo ; test manuel sur appareils du réseau requis |
| Manifestes de ressources (§7.2, §9.2) | `metadata.json` versionné, dossier `extracted/` réservé | Livré dans patch 002 |
| Recherche documentaire (§4.10, §7.3, §15 Phase 1) | Port `SearchRepository`, FTS5 synchronisé, `nemo find`, `nemo index rebuild` | Livré dans patch 003 ; contenu texte limité à 2 Mio |
| Jobs de traitement (§3, §7.1–7.2, §12) | `ProcessingJob`/`ProcessingRun`, transitions contrôlées, progression monotone, limites de tentatives, historique de runs | Livré dans patch 004 |
| Inspection et normalisation audio (§4.5, §5.5, §8.1, §8.2) | Port `AudioEngine`, adaptateur `nemo-media` FFprobe/FFmpeg, WAV PCM 16 kHz mono, sortie dérivée immuable et job/run traçable | Livré patch 005 |
| Persistance des jobs (§7, §8.6) | Migration 0004, SQLite transactionnel, états/erreurs/compteurs, un run par tentative | Livré dans patch 004 |
| Commandes de diagnostic des traitements (§5) | `nemo jobs list|show|retry|cancel`, sortie JSON et résolution par préfixe | Livré dans patch 004 ; la création est utilisée par les futurs cas d'usage applicatifs |
| Tests / CI (§14) | Scripts stricts, tests unitaires, parcours CLI E2E et workflow Actions | Patchs 069–071 : vrai binaire testé sur le parcours import→recherche→quiz→backup/restore ; priorité/repli des identifiants testés sans coffre externe ; estimation espace disque, contrôles matériels et intégration réelle du keyring à confirmer |

Cette matrice décrit les fondations, les phases audio/transcription/extraction, le pipeline digest Map-Reduce et sa reprise, les quiz/web locaux, le backup/restore, l'export PDF et l'historisation Git tels qu'ils ont été livrés par incréments. Les validations vertes des patches 052 à 060b ont été rapportées sur Fedora par l'utilisateur. Le patch 069 ajoute un parcours E2E CLI reproductible sans réseau ni ressources privées ; le patch 070 ajoute la résolution keyring/env ; le patch 071 vérifie les tailles estimables avant les copies majeures ; le patch 072 commence l'harmonisation des sorties humaines et ajoute l'ouverture explicite de fichiers. Restent des validations matérielles ou comparatives : capture microphone, benchmark ASR et A/B débruitage, corpus réel de PDF mixtes, rendu visuel PDF, parcours quiz iPhone, coffre Secret Service sur la machine cible, remote Git réel et restauration depuis une sauvegarde déplacée. La gestion académique est explicitement reportée à une branche ultérieure.


L’audit du pipeline digest et ses limites d’acceptation sont détaillés dans [DIGEST_PIPELINE_AUDIT.md](./DIGEST_PIPELINE_AUDIT.md).


## Audit complémentaire — lectures restantes raccordées

Le lot de clôture 5.6 ajoute des entrées typées pour la consultation des séances,
ressources, relations de topics et détails/versions de questions. Les handlers CLI
`session show`, `doc list/show/open`, `topics relations`, `questions show/versions`,
ainsi que les listes contextuelles utilisées après ingestion/transcription passent par
les méthodes `*_use_case`. Les appels directs historiques restent disponibles pour
les tests et l'orchestration interne.

## Cycle de vie académique — contrats ajoutés

Les commandes de cycle de vie des années, cours et séances ainsi que les opérations de
sélection/lecture/effacement du contexte disposent maintenant d'entrées typées strictes
et de retours `ApplicationResult<T>`. La CLI utilise ces contrats pour `year`, `course`,
`session`, `context` et `today`; les méthodes historiques restent disponibles pour les
consommateurs internes et la compatibilité. Un test applicatif traverse le cycle complet
et confirme que les cas d'usage partagent la même persistance.

## Opérations longues — premier raccordement des événements communs

`run_with_operation_events` expose un identifiant d'opération UUIDv7 et les événements
Started/Progress/Completed/Error tout en préservant l'erreur native pour l'adaptateur
local. La CLI l'utilise maintenant pour `audio inspect`, `audio normalize`,
`audio transcribe` et `digest run`. Les callbacks `ExecutionProgress` historiques
restent la source de progression des moteurs et services ; le pont ne modifie pas leurs
règles ni la persistance des jobs/runs.

La boucle générique d'interaction, le rattachement tardif d'un `ProcessingRun`, le
streaming Web (SSE/WebSocket) et les autres opérations longues restent ouverts.
