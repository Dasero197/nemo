# Politique des dépendances

Les versions sont centralisées dans le `[workspace.dependencies]` du `Cargo.toml` racine. Le premier `cargo generate-lockfile` sur le poste cible doit produire `Cargo.lock`, qui sera versionné.

| Dépendance | Usage Phase 0 | Remarque |
|---|---|---|
| `chrono` | dates et horodatages | types sérialisables |
| `clap` | CLI | parsing déclaratif |
| `directories` | chemin de données utilisateur | fallback de vault |
| `hex`, `sha2` | empreintes | SHA-256 |
| `rusqlite` | SQLite | `bundled` et `backup` |
| `serde`, `serde_json`, `toml` | sérialisation | contrats et configuration |
| `thiserror`, `anyhow` | erreurs | erreurs typées + contexte CLI |
| `tracing`, `tracing-subscriber` | logs | configuration par `RUST_LOG` |
| `uuid` | UUIDv7 | fonctionnalité `v7` activée |
| `tempfile` | tests | fixtures temporaires |

Les versions résolues seront exactes dans `Cargo.lock`. Avant d'ajouter une dépendance à l'avenir, vérifier licence, maintenance, cible Linux, features activées, dépendances natives et coûts de compilation/exécution. Les briques FFmpeg, Poppler, Tesseract, Whisper, Ollama, Axum, Typst et autres outils externes ne sont pas des dépendances du workspace Phase 0.

La licence du **projet Nemo** reste une décision distincte et non spécifiée dans le contrat v1.0. Ne pas déduire la licence du projet de celles des dépendances ; la fixer explicitement avant publication ou redistribution.
