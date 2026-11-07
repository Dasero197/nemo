# Architecture initiale

## Dépendances entre crates

```text
nemo-cli ───────▶ nemo-app ───────▶ nemo-core ───────▶ nemo-domain
                    │                   ▲                  ▲
                    ├──▶ nemo-store ─────┘                  │
                    ├──▶ nemo-vault ────────────────────────┤
                    └──▶ nemo-media ─────┘                  │
```

- `nemo-domain` : entités, identifiants et invariants. Il ne connaît ni SQLite, ni le système de fichiers, ni le terminal.
- `nemo-core` : ports de persistance et contrats qui utilisent les types du domaine.
- `nemo-store` : adaptateur SQLite qui implémente les ports de `nemo-core`.
- `nemo-vault` : création et accès sûr au stockage de fichiers, configuration non secrète et empreintes.
- `nemo-media` : adaptateur d'inspection et de normalisation audio via FFmpeg/FFprobe ; dépend du port `nemo-core`, jamais du domaine.
- `nemo-app` : orchestration des cas d'usage ; composition des adaptateurs.
- `nemo-cli` : parsing, affichage et codes de sortie.

Le crate `nemo-app` connaît les adaptateurs à la frontière de composition, mais les opérations métier s'appuient sur le port `NemoRepository`. Les adaptateurs spécialisés ASR, denoise, docs, LLM, export et web seront introduits au moment de leur incrément et resteront derrière des contrats. `nemo-media` est le premier adaptateur spécialisé livré.

## Modèle métier et ingestion Phase 1

- `AcademicYear` : période, libellé, fuseau et activation explicite.
- `Course` : matière durable dans une année ; le mot « cours » n'est jamais utilisé pour une occurrence.
- `Session` : occurrence datée d'un cours.
- `Material` : ressource indépendante des séances, caractérisée par une provenance (`source_kind`) et une modalité (`media_kind`) distinctes. Le patch 002 persiste les ressources, leur SHA-256, leur taille et leurs liens many-to-many avec les séances.
- IDs UUIDv7 : générés à la création ; les préfixes courts sont des références de confort, pas des clés principales.

## SQLite

La migration `0001_foundation.sql` installe le schéma de base prévu pour les évolutions ultérieures : année, cours, séance, ressources, association many-to-many, jobs/runs, blocs extraits, thèmes, digests, preuves, questions, quiz et historique. Les fonctionnalités qui n'ont pas encore de cas d'usage ne sont pas exposées par le CLI.

`SqliteStore::open` active les clés étrangères, WAL et `synchronous=NORMAL`, applique les migrations et expose des diagnostics d'intégrité et de disponibilité FTS5. La recherche FTS5 est préparée dans le schéma, mais l'indexation et la commande `find` seront livrées dans l'incrément consacré aux contenus extraits.

## Vault

La configuration TOML versionnée se trouve à la racine. La base active se trouve dans `.nemo/state.sqlite3`, exclue de Git. La bibliothèque de fichiers s'organise sous `academic-years/<year>/courses/<course>/materials/<material-id>/`. Chaque ressource importée conserve `original.<ext>`, `metadata.json` versionné et un répertoire `extracted/` réservé aux dérivations ultérieures. Les chemins doivent être relatifs au vault et passer par les primitives de validation du crate `nemo-vault`. L'import vérifie la signature, copie vers un fichier temporaire puis renomme atomiquement, recalcule l'empreinte et n'enregistre la ressource qu'après validation du stockage.

## Décisions non figées

Les moteurs audio, OCR, providers LLM, embeddings, tâches async et serveur web ne sont pas inclus dans les incréments d'ingestion actuels. Leur version, leur licence, leurs features et leur coût de compilation/exécution seront vérifiés au moment du patch qui les introduit. Les performances de modèles sont à mesurer sur le matériel de référence, jamais à extrapoler.


## Recherche documentaire (patch 003)

`nemo-core` expose le port `SearchRepository`. `nemo-store` conserve les documents
canoniques dans `search_documents` et synchronise leur projection FTS5 à l'aide de
triggers installés par la migration v2. `nemo-app` orchestre l'indexation locale des
ressources importées et la recherche ; `nemo-cli` expose `find` et `index rebuild`.

Les contenus texte UTF-8 jusqu'à 2 Mio sont indexés depuis la copie immuable du vault.
Pour les autres médias, le nom et les métadonnées sont indexés ; le contenu sera ajouté
par les adaptateurs d'extraction/transcription. Aucun appel réseau ou IA n'est effectué.

## Fondation audio (Patch 005)

`nemo-core` définit des contrats indépendants du fournisseur (`AudioEngine`, inspection,
options et résultat de normalisation). Le nouveau crate `nemo-media` implémente ces contrats
avec FFprobe pour lire les métadonnées et FFmpeg pour produire une dérivation WAV PCM signé
16 kHz mono. Les appels utilisent `std::process::Command` avec des arguments séparés (aucun
shell), des délais, une capture de stderr bornée et une validation de la sortie par FFprobe.

`nemo-app` compose l'adaptateur FFmpeg, vérifie l'empreinte SHA-256 de l'original, puis trace
la normalisation comme un job de transcription et un run immuable. Chaque tentative possède
son propre dossier `derived/audio/run-<id>/`; l'original n'est jamais utilisé comme destination.
Les dérivations audio et leurs manifestes sont ignorés par Git. Aucun moteur ASR n'est encore
appelé : whisper.cpp/whisper-rs, la capture CPAL et le débruitage restent des incréments dédiés.
