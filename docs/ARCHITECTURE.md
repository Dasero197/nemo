# Architecture initiale

## Dépendances entre crates

```text
nemo-cli ───────▶ nemo-app ───────▶ nemo-core ───────▶ nemo-domain
                    │                   ▲                  ▲
                    ├──▶ nemo-store ─────┘                  │
                    ├──▶ nemo-vault ────────────────────────┤
                    ├──▶ nemo-media ─────┘                  │
                    └──▶ nemo-asr ───────┘                  │
```

- `nemo-domain` : entités, identifiants et invariants. Il ne connaît ni SQLite, ni le système de fichiers, ni le terminal.
- `nemo-core` : ports de persistance et contrats qui utilisent les types du domaine.
- `nemo-store` : adaptateur SQLite qui implémente les ports de `nemo-core`.
- `nemo-vault` : création et accès sûr au stockage de fichiers, configuration non secrète et empreintes.
- `nemo-media` : adaptateur d'inspection et de normalisation audio via FFmpeg/FFprobe ; dépend du port `nemo-core`, jamais du domaine.
- `nemo-asr` : adaptateur de transcription local qui exécute `whisper-cli` et traduit son JSON vers les types de `nemo-core` ; aucun binding FFI ni type Whisper ne franchit le port.
- `nemo-quiz` : moteur métier pur de sélection, diversité et correction QCM ; il reçoit des candidats versionnés et des agrégats d’historique, sans dépendre du stockage ou de l’IA.
- `nemo-app` : orchestration des cas d'usage ; composition des adaptateurs.
- `nemo-cli` : parsing, affichage et codes de sortie.

Le crate `nemo-app` connaît les adaptateurs à la frontière de composition, mais les opérations métier s'appuient sur les ports de `nemo-core`. `nemo-media` et `nemo-asr` sont les premiers adaptateurs spécialisés livrés. Les adaptateurs denoise, docs, LLM, export et web seront introduits au moment de leur incrément et resteront derrière des contrats.

## Modèle métier et ingestion Phase 1

- `AcademicYear` : période, libellé, fuseau et activation explicite.
- `Course` : matière durable dans une année ; le mot « cours » n'est jamais utilisé pour une occurrence.
- `Session` : occurrence datée d'un cours.
- `Material` : ressource indépendante des séances, caractérisée par une provenance (`source_kind`) et une modalité (`media_kind`) distinctes. Le patch 002 persiste les ressources, leur SHA-256, leur taille et leurs liens many-to-many avec les séances.
- IDs UUIDv7 : générés à la création ; les préfixes courts sont des références de confort, pas des clés principales.

## SQLite

La migration `0001_foundation.sql` installe le schéma de base prévu pour les évolutions ultérieures : année, cours, séance, ressources, association many-to-many, jobs/runs, blocs extraits, thèmes, digests, preuves, questions, quiz et historique. Les fonctionnalités qui n'ont pas encore de cas d'usage ne sont pas exposées par le CLI. Le moteur pur `nemo-quiz` reste indépendant de SQLite. Le port `QuizRepository` du crate `nemo-core` est implémenté par `nemo-store` : migration 0008, plans immuables, sessions, réponses liées à leur version UUID exacte et agrégats d'historique par question/thème. L'orchestration applicative et les commandes CLI sont ajoutées dans un incrément séparé.

`SqliteStore::open` active les clés étrangères, WAL et `synchronous=NORMAL`, applique les migrations et expose des diagnostics d'intégrité et de disponibilité FTS5. `SearchRepository` conserve les documents canoniques dans `search_documents` ; les triggers maintiennent la projection FTS5 utilisée par `nemo find`.

## Vault

La configuration TOML versionnée se trouve à la racine. La base active se trouve dans `.nemo/state.sqlite3`, exclue de Git. La bibliothèque de fichiers s'organise sous `academic-years/<year>/courses/<course>/materials/<material-id>/`. Chaque ressource importée conserve `original.<ext>`, `metadata.json` versionné et un répertoire `extracted/` réservé aux dérivations ultérieures. Les chemins doivent être relatifs au vault et passer par les primitives de validation du crate `nemo-vault`. L'import vérifie la signature, copie vers un fichier temporaire puis renomme atomiquement, recalcule l'empreinte et n'enregistre la ressource qu'après validation du stockage.

## Contrat multi-provider et capacités Digest (Patch 034)

Le registre `providers.toml` est la source de vérité des capacités et du comptage propres à chaque modèle. Chaque profil peut déclarer une fenêtre de contexte, une limite d'entrée distincte, une capacité de sortie, le mode de partage de la fenêtre, des pourcentages d'utilisation, un backend tokenizer et les coûts du format de requête. Les defaults génériques sont versionnés dans `config/provider-*-defaults.json` ; les profils historiques restent lisibles et reçoivent ces defaults lors de leur désérialisation.

`nemo-llm` expose le contrat provider, ses backends locaux de tokenisation, la comptabilisation canonique des requêtes structurées et le calcul des budgets sûrs. Les tokenizers fichier sont vérifiés par SHA-256 ; les estimateurs approximatifs conservent leur incertitude déclarée. Les planificateurs Map et Reduce ajustent les unités sur la requête complète et refusent les demandes qui dépassent les limites sûres. Les commandes `digest plan`, `digest estimate`, `digest runs show --budget` et `digest usage` rendent les décisions et usages persistés inspectables. Voir [Fournisseurs IA](./LLM_PROVIDERS.md) et [Patch 034](./PATCH_034_PROVIDER_MODEL_CONTRACT.md).

## Décisions non figées

Le débruitage, l'OCR, les providers LLM, les embeddings, les tâches async et le serveur web ne sont pas inclus dans les incréments livrés. Leur version, leur licence, leurs features et leur coût de compilation/exécution seront vérifiés au moment du patch qui les introduit. La capture CPAL est désormais engagée dans les sous-incréments 010-A/010-B ; l'orchestration applicative et la récupération restent à livrer en 010-C. Les performances des modèles ASR restent à mesurer sur le matériel de référence, jamais à extrapoler.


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
