# Patch 006 — POC de transcription locale avec whisper.cpp

## Périmètre livré

- Port indépendant `TranscriptionEngine` et modèles de transcription dans `nemo-core`.
- Crate `nemo-asr` : adaptateur `WhisperCliEngine` qui appelle `whisper-cli` comme processus externe. Aucun type upstream ni binding FFI ne traverse le port.
- Parser du JSON `--output-json` : langue détectée, segments et offsets. Le code upstream multiplie ses timestamps internes en centisecondes par 10 lors de la sérialisation ; les valeurs numériques `offsets.from/to` dans le JSON sont donc déjà en millisecondes et sont conservées telles quelles par Nemo.
- Contrôle des fichiers d'entrée/sortie, interdiction des liens symboliques sur les fichiers, sortie `.json` nouvelle, limite de taille du JSON, stdout/stderr bornés et timeout de processus.
- Orchestration par `nemo-app` : normalisation audio existante puis job/run ASR distinct ; conservation du JSON brut et d'un artefact canonique versionné.
- Empreintes SHA-256 et tailles du modèle, du WAV normalisé, du JSON brut et du transcript canonique. Les empreintes du modèle et du WAV sont vérifiées avant/après le processus.
- Commande CLI : `nemo transcribe <resource-ref> --model PATH [--language auto|fr|en|pt] [--threads N]`.
- Scripts explicites de construction et de téléchargement de modèle ; aucune récupération automatique de binaire ou de poids pendant les commandes Nemo.

## Version upstream et commandes

La version de construction par défaut est `whisper.cpp v1.9.5`, tag officiel publié le 6 octobre 2026 à la date de préparation du patch. Elle est configurable via `NEMO_WHISPER_CPP_VERSION`. Références upstream :

- https://github.com/ggml-org/whisper.cpp/releases/tag/v1.9.5
- https://github.com/ggml-org/whisper.cpp/tree/v1.9.5/examples/cli
- https://github.com/ggml-org/whisper.cpp/blob/v1.9.5/models/download-ggml-model.sh

Construction CPU locale :

```bash
./scripts/install-whisper.cpp.sh
```

Téléchargement explicite d'un modèle candidat :

```bash
./scripts/download-whisper-model.sh base
./scripts/download-whisper-model.sh small-q5_1
```

Les noms acceptés dans le script fourni sont `base`, `base-q5_1`, `small` et `small-q5_1`. Le dépôt upstream reconnaît aussi d'autres modèles, mais ils ne sont pas proposés par ce petit helper v1.

Transcription :

```bash
nemo doctor
nemo transcribe <resource-ref> \
  --model "$HOME/.cache/nemo/models/whisper/ggml-small-q5_1.bin" \
  --language auto \
  --threads 4
```

`NEMO_WHISPER_MODEL` peut fournir le chemin du modèle si `--model` est omis. `whisper-cli` doit être dans `PATH`. `--no-gpu` est passé explicitement : ce POC mesure le chemin CPU de la machine de référence et ne configure aucun backend GPU.

## Artefacts et traçabilité

Pour une ressource `Material`, Nemo écrit sous son dossier `derived/transcripts/run-<id>/` :

- `whisper-output.json` : sortie JSON brute de whisper.cpp ;
- `transcript.json` : artefact canonique Nemo avec `schema_version: 1`, source originale, WAV normalisé, modèle, options, hashes, langue et segments.

Les segments sont indexés dans FTS5 sous le type `transcript` et l'identifiant du run afin que `nemo find` puisse les rechercher. Si le texte dépasse 2 Mio, Nemo indexe seulement le titre et la provenance, conformément à la limite appliquée aux documents texte.

Le schéma documentaire du transcript canonique est `schemas/transcription.schema.json`. Les segments utilisent `start_ms`, `end_ms` et `text`. Les champs `speaker_label` et `confidence` restent nuls : ce POC ne promet ni diarisation ni confiance par segment.

La normalisation et la transcription sont deux jobs/runs distincts. Un retry de transcription relance une nouvelle tentative avec un nouveau run ; aucun run antérieur n'est écrasé. Le fichier audio original n'est jamais une destination d'écriture.

## Tests

Les tests de `nemo-asr` utilisent des exécutables simulés et une fixture JSON ; ils ne téléchargent aucun poids et ne mesurent pas la qualité ou la vitesse du vrai modèle. Ils couvrent le parsing, les timestamps, les chemins avec espaces/métacaractères, l'échec de processus, le timeout, les sorties déjà présentes et les liens symboliques.

Après vérification locale du patch, effectuer une mesure réelle uniquement sur des enregistrements de cours dont l'utilisation est autorisée. Comparer au minimum `base` et `small-q5_1` sur 3 à 5 extraits représentatifs, établir une transcription de référence corrigée, mesurer le temps, le RTF (`processing_time / audio_duration`) et la mémoire, et noter séparément les erreurs de vocabulaire spécialisé. Ne pas fixer de modèle par défaut ni annoncer de performance avant ces mesures sur la machine cible.

## Limites explicites

Ce patch n'intègre pas encore :

- capture audio en direct CPAL ;
- VAD/diarisation, suivi des intervenants ou débruitage ;
- édition humaine versionnée de transcription ;
- choix du modèle par benchmark ;
- `whisper-rs`/FFI ;
- pipeline LLM ou digest.

Le code du runtime whisper.cpp est sous licence MIT selon le dépôt upstream. La licence et les conditions des fichiers de poids doivent être vérifiées séparément ; l'installation du binaire n'implique pas le téléchargement des modèles.
