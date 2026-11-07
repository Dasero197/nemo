# Patch 005 — fondation audio locale

## Objectif

Livrer la première chaîne audio reproductible de Nemo sans introduire de liaison native FFmpeg ni de dépendance ASR prématurée. Les détails des exécutables système sont confinés à `nemo-media` ; `nemo-core` ne publie que des types et un port indépendants de FFmpeg.

## Architecture

- `nemo-core` : `AudioEngine`, métadonnées d'inspection, options et résultat de normalisation.
- `nemo-media` : adaptateur `FfmpegAudioEngine`, invocations directes de `ffprobe` et `ffmpeg` sans shell, délais et limites de sortie.
- `nemo-app` : vérification SHA-256 de la ressource importée, orchestration d'un `ProcessingJob`/`ProcessingRun`, manifeste de dérivation et nettoyage des sorties en cas d'échec.
- `nemo-cli` : commandes `audio inspect` et `audio normalize`.
- `nemo-vault` : les dérivations `materials/**/derived/audio/` sont exclues de Git.

## Contrat de normalisation

Par défaut, la normalisation produit un conteneur WAV avec codec `pcm_s16le`, fréquence 16 000 Hz et un canal mono. Les options sont validées avant lancement. L'adaptateur inspecte l'entrée, écrit dans un fichier temporaire créé sans collision, inspecte la sortie, vérifie format/codec/fréquence/canaux/format d'échantillon/durée, puis publie la sortie sans écraser une destination existante.

L'original n'est jamais utilisé comme destination. Son SHA-256 et sa taille sont vérifiés avant traitement puis à nouveau après la conversion afin de détecter une modification concurrente. Le manifeste `normalization.json` conserve le hash source, l'inspection source, les versions d'outils, les options et l'empreinte/métadonnées de la sortie. Chaque nouvelle tentative écrit dans un dossier distinct `derived/audio/run-<run-ref>/`.

## Commandes

```bash
nemo audio inspect <resource-ref>
nemo audio normalize <resource-ref>
nemo jobs list
nemo jobs show <job-ref>
nemo doctor
```

`audio inspect` ne lance aucun traitement lourd et ne crée pas de job. `audio normalize` crée un job de type `transcription` et un run dédié, car la normalisation est l'étape préparatoire au futur pipeline ASR.

## Dépendances système

- `ffprobe` : inspection de conteneur, durée et flux audio.
- `ffmpeg` : décodage et conversion vers WAV PCM signé 16 bits.

Aucune bibliothèque FFmpeg native ni nouveau crate externe n'est ajouté. Les deux exécutables sont recherchés dans `PATH` et signalés par `nemo doctor`.

## Sécurité et robustesse

- Arguments du processus passés séparément ; aucune chaîne shell construite à partir du chemin utilisateur.
- Protocoles FFmpeg limités à `file` et `pipe`.
- Entrées rejetées si absentes, vides, non régulières ou symboliques.
- Délais distincts pour inspection et conversion ; stdout/stderr drainés dans des limites mémoire fixes.
- Fichier temporaire créé avec `create_new`; publication finale par lien dur sans écrasement.
- Échec de conversion ou validation de sortie : fichier temporaire supprimé et job marqué en échec par l'application.
- Les fichiers originaux et leurs manifestes d'import ne sont jamais modifiés par la chaîne audio.

## Tests ajoutés

- parsing de métadonnées FFprobe et durée ;
- rejet d'une inspection sans flux audio ;
- normalisation avec exécutables simulés et chemin contenant espaces/métacaractères shell ;
- préservation de l'original et refus d'écraser une sortie ;
- échec FFmpeg remonté avec stderr utile et nettoyage du temporaire ;
- délai dépassé et arrêt du processus ;
- rejet d'un lien symbolique ;
- orchestration applicative, traçabilité job/run et manifeste ;
- CLI parsing des deux sous-commandes.

Les tests avec exécutables simulés restent portables et ne nécessitent pas FFmpeg installé. La vérification sur de vrais M4A/WAV est une étape d'acceptation manuelle sur la machine cible.

## Hors périmètre

- Capture micro CPAL et reprise des fichiers `.partial` ;
- ASR `whisper.cpp` ou `whisper-rs` ;
- VAD, diarisation et lexique de transcription ;
- débruitage DeepFilterNet/RNNoise ;
- benchmark des modèles Whisper.

Ces éléments demeurent dans le backlog Phase 2. Aucun digest ni résultat de transcription factice n'est produit.

## Vérification locale

```bash
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
nemo doctor
ffmpeg -version
ffprobe -version
```

Après les tests automatiques, effectuer un contrôle manuel sur un audio de test autorisé : importer, inspecter, normaliser, comparer les hashes avant/après et lire le WAV produit. Ne pas utiliser de support dont l'enregistrement ou l'usage n'est pas autorisé.
