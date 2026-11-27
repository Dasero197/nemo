# Dépendances et licences

Les versions Rust demandées sont centralisées dans `[workspace.dependencies]`
du `Cargo.toml` racine ; les versions effectivement résolues sont enregistrées
dans `Cargo.lock`. Les builds publiés utilisent `--locked`.

## Dépendances principales

| Dépendance | Usage | Détail |
|---|---|---|
| `rusqlite` | Persistance locale | SQLite est compilé avec `bundled` ; Nemo utilise aussi l'API Backup. |
| `cpal` | Découverte et capture audio | Linux requiert les en-têtes ALSA à la compilation et ALSA à l'exécution. |
| `keyring` | Secrets des fournisseurs IA | Trousseau système selon la plateforme ; ne chiffre ni le vault ni les sauvegardes. |
| `fs2` | Vérification de capacité disque | Les estimations ne remplacent pas la gestion des erreurs d'écriture. |
| `rpassword` | Saisie masquée | Le secret n'est pas affiché dans le terminal. |
| `nemo-media` | Inspection et conversion audio | Appelle `ffprobe` et `ffmpeg` comme exécutables externes. |
| `nemo-asr` | Transcription locale | Appelle `whisper-cli` ; le runtime whisper.cpp n'est pas lié dans le binaire Nemo. |
| Poppler | Extraction PDF | Outils externes requis pour les commandes d'extraction. |
| Tesseract | OCR | Outil externe optionnel pour les PDF image. |
| Typst | Export PDF | Exécutable externe requis pour compiler un PDF. |
| Modèles Whisper | Transcription | Poids téléchargés séparément ; leurs droits ne découlent pas de la licence du runtime. |

Les versions à jour des crates sont celles de `Cargo.lock`, pas une copie
manuelle dans cette page. Les outils externes et les modèles ont leurs propres
versions, licences, conditions d'utilisation et instructions d'installation.
Nemo ne les inclut pas dans les archives de release.

## Contrôle des licences

Le projet Nemo est distribué sous **AGPL-3.0-only**. `deny.toml` contrôle les
identifiants de licence déclarés par le graphe Cargo, y compris les dépendances
de développement et les cibles configurées. La CI exécute :

```bash
cargo deny check licenses
```

Ce contrôle ne remplace pas l'examen des licences des outils externes, des
modèles, des données de test ou des autres ressources distribuées. Toute
nouvelle licence Cargo doit être examinée avant d'ajouter une autorisation ou
une exception limitée à un crate.
