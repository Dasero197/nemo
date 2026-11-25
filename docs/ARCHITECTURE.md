# Architecture du dépôt

## Dépendances entre crates

```text
nemo-cli ───────▶ nemo-app ───────▶ nemo-core ───────▶ nemo-domain
    │                 │                   ▲                  ▲
    └──────┐          ├──▶ nemo-store ─────┘                  │
           ▼          ├──▶ nemo-vault ────────────────────────┤
      nemo-config ◀───┼──▶ nemo-media ─────┘                  │
           ▲          ├──▶ nemo-asr ───────┘                  │
           ├──────────┼──▶ nemo-llm / nemo-export / nemo-web  │
           └──────────┴──▶ nemo-docs / nemo-quiz              │
```

- `nemo-config` : parsing, validation et cache process-wide des defaults embarqués/installés ; aucune dépendance vers le domaine.
- `nemo-domain` : entités, identifiants et invariants. Il ne connaît ni SQLite, ni le système de fichiers, ni le terminal.
- `nemo-core` : ports de persistance et contrats qui utilisent les types du domaine.
- `nemo-store` : adaptateur SQLite qui implémente les ports de `nemo-core`.
- `nemo-vault` : création et accès sûr au stockage de fichiers, configuration non secrète et empreintes.
- `nemo-media` : adaptateur d'inspection et de normalisation audio via FFmpeg/FFprobe ; dépend du port `nemo-core`, jamais du domaine.
- `nemo-asr` : adaptateur de transcription local qui exécute `whisper-cli` et traduit son JSON vers les types de `nemo-core` ; aucun binding FFI ni type Whisper ne franchit le port.
- `nemo-quiz` : moteur métier pur de sélection, diversité et correction QCM ; il reçoit des candidats versionnés et des agrégats d’historique, sans dépendre du stockage ou de l’IA.
- `nemo-export` : sélection pédagogique, thèmes et rendu Typst/PDF.
- `nemo-web` : serveur local de quiz et réception temporaire de fichiers depuis un appareil.
- `nemo-app` : orchestration des cas d'usage ; composition des adaptateurs.
- `nemo-cli` : parsing, affichage et codes de sortie.

Le crate `nemo-app` connaît les adaptateurs à la frontière de composition, mais les opérations métier s'appuient sur les ports de `nemo-core`. Les crates `nemo-media`, `nemo-asr`, `nemo-docs`, `nemo-llm`, `nemo-export` et `nemo-web` portent les intégrations spécialisées livrées : capture/traitement audio, transcription locale, extraction/OCR, fournisseurs IA, export Typst/PDF et quiz web. Le débruitage dédié et les autres intégrations non présentes restent hors du périmètre livré.

Les interfaces CLI utilisent `nemo-app` pour les opérations académiques, les lectures enrichies et les ressources audio. Le contexte actif est distinct des defaults configurés : `nemo context set` modifie uniquement le contexte courant, tandis que `nemo config defaults` modifie les préférences persistées. `nemo discover` est généré depuis les définitions Clap réelles du binaire et ne maintient pas une liste manuelle de commande.

## Contrat applicatif commun (phase 5, première tranche)

Les cas d'usage peuvent progressivement exposer une entrée sérialisable et un résultat
`nemo_core::ApplicationResult<T>`, sans retirer immédiatement les méthodes historiques.
`ListCoursesInput`, `ListYearsInput`, `ListSessionsInput`, `ListTopicsInput`,
`ListTopicSuggestionsInput`, `ListQuestionsInput`, `ListQuizSessionsInput`,
`LoadDigestReviewInput` et `DiffDigestRunsInput` exposent des entrées sérialisables
strictes. Les cas d'usage de lecture correspondants retournent `ApplicationResult<T>` ;
la CLI consomme ces cas
d'usage mais ne sérialise que `data` afin de préserver le format de sortie existant.
Les listes de topics, suggestions, questions et sessions de quiz ainsi que la lecture et
la comparaison des revues Digest suivent maintenant le même contrat.
Les tests comparent les résultats typés aux méthodes historiques, y compris la résolution
des séances depuis le contexte actif. Les méthodes historiques restent disponibles pendant
la migration progressive des autres commandes.

L'incrément 5.4 ajoute des entrées typées pour les mutations désormais pilotées depuis
la CLI : décision d'acceptation/rejet d'une suggestion de topic, création/révision/
archivage d'une question, décision de revue d'un élément Digest et correction versionnée
de cet élément. Chaque façade renvoie `ApplicationResult<T>` et délègue à la méthode
historique correspondante ; les règles de validation, transactions et artefacts ne sont
pas dupliqués. Les entrées sont strictes à la désérialisation et distinguent les actions
au moyen d'énumérations sérialisables plutôt que de chaînes libres.

`nemo_app::run_with_events` adapte les callbacks `ExecutionProgress` vers un flux
`OperationEvent` indépendant du terminal. Les erreurs internes `AppError` peuvent être
converties en `ApplicationFailure` avec un code stable et un message générique ; les
messages détaillés restent disponibles à l'adaptateur natif et ne sont pas recopiés dans
les événements destinés aux interfaces. Les réponses d'interaction sont désérialisables
et `InteractionRequest::accepts_action` vérifie l'identifiant, le type et les choix permis.

Cette étape établit le contrat, mais ne signifie pas que toutes les commandes utilisent
déjà `ApplicationResult` ou `OperationEvent`. La migration des autres cas d'usage est
incrémentale et doit conserver la compatibilité CLI jusqu'à la finalisation des renderers.

## Fondations applicatives ajoutées

- `nemo-core::application` porte les résultats applicatifs structurés, suggestions de commandes, événements d'opération et actions utilisateur typées.
- `nemo-app::ai_operations` conserve les opérations IA, réponses brutes, tentatives, résultats intermédiaires, corrections et erreurs sous `operations/<operation-id>/`.
- `nemo ai list|show|retry|repair` utilise l'API commune de reprise locale ; ces commandes ne rappellent pas automatiquement le fournisseur si une réponse locale peut être reparsée ou revalidée.
- `nemo-app::resource_lifecycle` fournit une détection déterministe des doublons exacts normalisés et des similarités par jetons. Elle signale les ressemblances sans supprimer les formulations existantes.
- La suite de tests CLI est isolée dans `crates/nemo-cli/src/tests.rs` et la découverte dans `crates/nemo-cli/src/discovery.rs`. Les suites volumineuses de `nemo-app` sont isolées des implémentations dans `src/service/tests.rs` et `src/service/digest_context_tests.rs`.


## Organisation interne de `nemo-app`

Les opérations de `NemoApp` sont réparties par responsabilité dans `crates/nemo-app/src/service/` :
- `lifecycle` : ouverture/initialisation du vault et sauvegardes ;
- `academic`, `sessions`, `topics`, `questions`, `quiz` : cas d'utilisation académiques ;
- `ingest`, `materials`, `audio_capture`, `audio`, `processing` : ingestion et traitements locaux ;
- `digest_context`, `digest_generation`, `digest_resume`, `digest_review`, `digest_artifacts` : étapes du cycle de vie Digest ;
- `ai` : façade applicative des opérations IA persistantes ;
- `diagnostics`, `resolvers` : diagnostics et résolution des références.

`service/mod.rs` conserve la composition de `NemoApp`, les types de résultats partagés et les fonctions transversales. Les sous-modules étendent le même type `NemoApp` ; cette séparation est organisationnelle et ne doit pas créer de chemins métier concurrents. Les méthodes publiques restent accessibles par l'API `nemo_app` existante.

Cette première modularisation vise à rendre les changements localisés et révisables. Les types partagés et certains helpers restent centralisés à ce stade ; leur extraction ultérieure devra être guidée par les dépendances réelles et accompagnée de tests, sans déplacer mécaniquement des éléments au seul motif de réduire le nombre de lignes.

## Modèle métier et ingestion Phase 1

- `AcademicYear` : période, libellé, fuseau et activation explicite.
- `Course` : matière durable dans une année ; le mot « cours » n'est jamais utilisé pour une occurrence.
- `Session` : occurrence datée d'un cours.
- `Material` : ressource indépendante des séances, caractérisée par une provenance (`source_kind`) et une modalité (`media_kind`) distinctes. Le patch 002 persiste les ressources, leur SHA-256, leur taille et leurs liens many-to-many avec les séances.
- IDs UUIDv7 : générés à la création ; les préfixes courts sont des références de confort, pas des clés principales.

## SQLite

Les migrations fondatrices et incrémentales couvrent les années, cours, séances, ressources, associations, jobs/runs, blocs extraits, thèmes, digests, preuves, questions, quiz et historique. Le moteur pur `nemo-quiz` reste indépendant de SQLite. Le port `QuizRepository` de `nemo-core` est implémenté par `nemo-store` : plans immuables, sessions, réponses liées à leur version UUID exacte et agrégats d'historique par question/thème. `nemo-app` orchestre ces cas d'usage et la CLI les expose notamment via `nemo questions`, `nemo quiz`, `nemo stats` et `nemo iter`.

`SqliteStore::open` active les clés étrangères, WAL et `synchronous=NORMAL`, applique les migrations et expose des diagnostics d'intégrité et de disponibilité FTS5. `SearchRepository` conserve les documents canoniques dans `search_documents` ; les triggers maintiennent la projection FTS5 utilisée par `nemo find`.

## Vault

Les paramètres propres au vault sont stockés dans ses fichiers TOML versionnés. La base active se trouve dans `.nemo/state.sqlite3`, exclue de Git. La bibliothèque de fichiers s'organise sous `academic-years/<year>/courses/<course>/materials/<material-id>/`. Chaque ressource importée conserve `original.<ext>`, `metadata.json` versionné et un répertoire `extracted/` pour ses dérivations. Les chemins doivent être relatifs au vault et passer par les primitives de validation du crate `nemo-vault`. L'import vérifie la signature, copie vers un fichier temporaire puis renomme atomiquement, recalcule l'empreinte et n'enregistre la ressource qu'après validation du stockage.

## Defaults applicatifs centralisés

`config/defaults.json` est le fichier de référence versionné des valeurs par défaut de l'application. Il regroupe les choix par domaine (`app`, `cli`, `user_defaults`, `quiz`, `audio`, `transcription`, `document_extraction`, `web_quiz`, `processing`, `llm`, `pdf`) et utilise des sous-objets pour conserver une structure lisible. `schemas/defaults.schema.json` décrit son format ; `nemo-config` applique en plus les validations métier et les bornes avant toute exposition.

Au lancement de la CLI, `nemo-config::initialize()` sélectionne et parse le fichier une seule fois, puis conserve une structure immuable dans un `OnceLock`. Tous les crates consommateurs obtiennent une référence à cette même instance avec `nemo_config::defaults()` ; aucun module n'ouvre ou ne reparcourt le JSON lors de chaque lecture. La résolution est : `NEMO_DEFAULTS_PATH` si défini, sinon `$XDG_DATA_HOME/nemo/defaults.json` (par défaut `~/.local/share/nemo/defaults.json`), puis copie embarquée au build si le fichier installé est absent. Un fichier explicite invalide provoque un échec clair au démarrage plutôt qu'un fallback silencieux.

`defaults.json` est la configuration des valeurs livrées par Nemo, pas le fichier des préférences personnelles. `nemo config defaults set` continue de gérer les surcharges utilisateur dans `defaults.toml` ; les options explicites de CLI priment sur ces surcharges. Les limites absolues et invariants de sécurité restent dans le code : un default ne peut pas lever un plafond de sécurité.

Le crate `nemo-config` ne dépend pas du domaine et peut être utilisé à la frontière de l'application et par les crates d'infrastructure. `nemo-domain` reste indépendant de la configuration du produit.

## Contrat multi-provider et capacités Digest (Patch 034)

Le registre `providers.toml` est la source de vérité des capacités et du comptage propres à chaque modèle. Chaque profil peut déclarer une fenêtre de contexte, une limite d'entrée distincte, une capacité de sortie, le mode de partage de la fenêtre, des pourcentages d'utilisation, un backend tokenizer et les coûts du format de requête. Les valeurs génériques des profils (runtime, tokenizer, comptage, budgets et retry) sont regroupées dans `config/defaults.json` et lues par `nemo-config` ; les profils historiques restent lisibles et reçoivent ces valeurs lors de leur désérialisation.

`nemo-llm` expose le contrat provider, ses backends locaux de tokenisation, la comptabilisation canonique des requêtes structurées et le calcul des budgets sûrs. Les tokenizers fichier sont vérifiés par SHA-256 ; les estimateurs approximatifs conservent leur incertitude déclarée. Les planificateurs Map et Reduce ajustent les unités sur la requête complète et refusent les demandes qui dépassent les limites sûres. Les commandes `digest plan`, `digest estimate`, `digest runs show --budget` et `digest usage` rendent les décisions et usages persistés inspectables. Voir [Fournisseurs IA](./LLM_PROVIDERS.md) et [Patch 034](./PATCH_034_PROVIDER_MODEL_CONTRACT.md).

## Décisions non figées

Le débruitage dédié, les embeddings et la gestion académique (devoirs, notes et échéances) ne font pas partie des fonctions livrées. Les fonctionnalités présentes doivent encore être validées sur des environnements réels : qualité ASR, capture microphone, diversité des PDF, rendu Typst, transfert depuis téléphone, coffre système et restauration déplacée. Les versions, licences, features et coûts des intégrations ajoutées doivent être vérifiés avant chaque release ; les performances ne sont jamais extrapolées à partir d'une autre machine.


## Recherche documentaire (patch 003)

`nemo-core` expose le port `SearchRepository`. `nemo-store` conserve les documents
canoniques dans `search_documents` et synchronise leur projection FTS5 à l'aide de
triggers installés par la migration v2. `nemo-app` orchestre l'indexation locale des
ressources importées et la recherche ; `nemo-cli` expose `find` et `index rebuild`.

Les contenus texte UTF-8 jusqu'à 2 Mio sont indexés depuis la copie immuable du vault.
Les transcriptions sont indexées sous une cible `transcript` identifiée par le run ; le titre
et la provenance restent cherchables lorsque le corps dépasse la limite FTS5. Les autres
médias ne sont indexés en contenu qu'après leur extraction/transcription. Aucun appel réseau
ou IA n'est effectué.

## Fondation audio (Patch 005)

`nemo-core` définit des contrats indépendants du fournisseur (`AudioEngine`, inspection,
options et résultat de normalisation). Le nouveau crate `nemo-media` implémente ces contrats
avec FFprobe pour lire les métadonnées et FFmpeg pour produire une dérivation WAV PCM signé
16 kHz mono. Les appels utilisent `std::process::Command` avec des arguments séparés (aucun
shell), des délais, une capture de stderr bornée et une validation de la sortie par FFprobe.

`nemo-app` compose l'adaptateur FFmpeg, vérifie l'empreinte SHA-256 de l'original, puis trace
la normalisation comme un job de transcription et un run immuable. Chaque tentative possède
son propre dossier `derived/audio/run-<id>/`; l'original n'est jamais utilisé comme destination.
Les dérivations audio et leurs manifestes sont ignorés par Git. Le crate `nemo-asr` appelle
`whisper-cli` comme processus externe, sans binding FFI, après cette normalisation. La capture
CPAL et le débruitage restent des incréments dédiés.

Le sous-incrément 010-A ajoute le port `AudioCaptureEngine` dans `nemo-core` et l’adaptateur `CpalAudioCaptureEngine` dans `nemo-media`; `nemo audio devices` énumère les entrées sans ouvrir de flux. Le sous-incrément 010-B ajoute le flux CPAL et une session contrôlable. Le callback convertit les formats natifs pris en charge vers PCM16 et pousse les frames dans une file SPSC bornée ; un thread writer distinct écrit le WAV et synchronise périodiquement le fichier `.partial`. Une erreur de callback, de périphérique, de writer ou une saturation est remontée par l’état de session, et seul un arrêt normal publie le fichier prêt à importer. Le staging dans le vault, les jobs/runs, le manifeste, les commandes `record`/`recover` et l’import sont réservés à 010-C.



## Transcription locale (Patch 006)

`nemo-core` définit `TranscriptionEngine`, `TranscriptionOptions`, `TranscriptionOutput` et `TranscriptionSegment`. `nemo-asr` fournit `WhisperCliEngine` : il valide les entrées/sorties, passe des arguments séparés à `whisper-cli` (aucun shell), applique un timeout, borne la capture stdout/stderr et parse le JSON généré. Le contrat ASR reste indépendant du schéma JSON upstream.

`nemo-app` compose les ports audio et ASR. `transcribe_audio` crée d'abord une dérivation WAV auditable (job/run de normalisation), puis un job/run ASR distinct. Il conserve le JSON brut et un transcript canonique versionné, les timestamps en millisecondes, la langue détectée, la version du moteur, l'identité et les empreintes du modèle et des sources. Les empreintes du modèle et du WAV sont revérifiées après l'exécution. Le transcript ne remplace ni ne modifie la ressource originale. Le texte des segments est indexé sous `transcript:<run-id>` dans FTS5 afin que `nemo find` puisse le retrouver ; le texte de très grande taille n'est pas copié intégralement dans l'index.

Le build de whisper.cpp et le téléchargement des modèles restent des opérations explicites, hors de Cargo. La version upstream est épinglée à `v1.9.5`; l'intégration n'ajoute aucune dépendance native C/C++ au workspace Rust.


## Évolutions ASR et traitements (patchs 007–009)

Le patch 007 enrichit les options de transcription avec un contexte initial et un lexique technique facultatifs ; leur composition et leurs limites sont validées dans `nemo-core`, puis les options effectives sont conservées dans l'artefact canonique. Le patch 008 ajoute un contrat de progression commun : les adaptateurs FFmpeg et Whisper publient leurs pourcentages natifs et les autres étapes émettent des événements d'activité sans fabriquer de pourcentage. Le patch 009 permet la correction humaine dans `nemo transcript edit` ; chaque correction est un artefact JSON approuvé, immuable et chaîné, tandis que le transcript brut et les runs antérieurs sont conservés. FTS5 pointe vers la dernière révision approuvée du run.

L’énumération CPAL des périphériques est livrée dans 010-A et le moteur de capture/writer est codé dans 010-B, sous réserve de validation sur l’environnement cible. L’orchestration et la récupération de capture (010-C), le benchmark ASR comparatif et l’évaluation du débruitage restent requis avant la clôture de la Phase 2.
