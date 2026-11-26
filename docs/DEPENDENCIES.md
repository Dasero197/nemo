# Politique des dépendances

Les versions sont centralisées dans le `[workspace.dependencies]` du `Cargo.toml` racine. Le premier `cargo generate-lockfile` sur le poste cible doit produire `Cargo.lock`, qui sera versionné.

| Dépendance / crate | Usage | Remarque |
|---|---|---|
| `chrono` | dates et horodatages | types sérialisables |
| `clap` | CLI | parsing déclaratif |
| `directories` | chemin de données utilisateur | fallback de vault |
| `hex`, `sha2` | empreintes | SHA-256 |
| `rusqlite` | SQLite | `bundled` et `backup` |
| `serde`, `serde_json`, `toml` | sérialisation | contrats et configuration |
| `thiserror`, `anyhow` | erreurs | erreurs typées + contexte CLI |
| `tracing`, `tracing-subscriber` | logs structurés et corrélation | fichier journal quotidien rotatif sans dépendance d’appender supplémentaire ; `--info`, `--debug` et `RUST_LOG` contrôlent la sortie terminale |
| `uuid` | UUIDv7 | fonctionnalité `v7` activée |
| `tempfile` | tests | fixtures temporaires |
| `cpal = 0.18.2` | découverte/capture micro locale | dépendance de `nemo-media` ; Linux exige les en-têtes ALSA (`libasound2-dev` sur Ubuntu) |
| `nemo-media` | audio Phase 2 | crate interne ; FFmpeg/FFprobe restent des exécutables système, pas des bindings natifs |
| `nemo-asr` | transcription audio locale | crate interne ; appelle `whisper-cli` comme processus externe, sans binding FFI ni dépendance C/C++ Rust |
| `nemo-quiz` | sélection et correction déterministes des QCM | crate interne ; dépend seulement de `chrono`, `serde`, `thiserror` et `nemo-domain` ; aucune IA, base ou connexion réseau |

Les versions résolues seront exactes dans `Cargo.lock`. Avant d'ajouter une dépendance à l'avenir, vérifier licence, maintenance, cible Linux, features activées, dépendances natives et coûts de compilation/exécution. FFmpeg/FFprobe sont appelés comme exécutables externes par `nemo-media` ; `whisper-cli` l'est par `nemo-asr`. Aucun binding Rust natif FFmpeg ou Whisper n’est ajouté. Le script `scripts/install-whisper.cpp.sh` construit par défaut le tag upstream `v1.9.5` (licence du code upstream : MIT) ; `scripts/download-whisper-model.sh` télécharge explicitement les poids GGML `base`, `base-q5_1`, `small` ou `small-q5_1`. Les conditions d'utilisation des poids doivent être vérifiées indépendamment de la licence du runtime. Poppler, Tesseract, Ollama, Axum, Typst et les autres outils restent hors du workspace tant que leur incrément dédié ne les requiert pas.

La licence du **projet Nemo** reste une décision distincte et non spécifiée dans le contrat v1.0. Ne pas déduire la licence du projet de celles des dépendances ; la fixer explicitement avant publication ou redistribution.
