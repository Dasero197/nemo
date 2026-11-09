# Patch 010-C1 — Orchestration applicative de la capture audio

**Statut :** code préparé ; validation Rust sur la machine cible requise.
**Prérequis :** patchs 010-A et 010-B committés.

## Périmètre livré dans C1

- Ajout des valeurs persistées `audio_capture` et `capture` au modèle de jobs/étapes.
- Validation d'une séance explicite et non archivée, du cours propriétaire et de `SourceKind`.
- Sélection explicite du périphérique ou du périphérique système par défaut.
- Création d'un job ciblant la séance et d'un run `cpal` avant l'ouverture du flux.
- Création atomique d'un manifeste `schema_version: 1` dans `.nemo/captures/<capture-id>/capture.json`.
- API applicative de pause, reprise, lecture des frames écrites et arrêt.
- Vérification de la signature RIFF/WAVE, du format PCM16, des canaux, de la fréquence, de la taille et du nombre de frames.
- Finalisation du job/run lorsque le fichier `ready` est validé.
- Import via le cas d'usage existant, association à la séance explicite et déduplication par SHA-256.
- Conservation du fichier `ready` si l'import ou la mise à jour du manifeste échoue ; suppression seulement après persistance de l'état `imported`.
- Tests applicatifs avec un faux moteur audio, sans microphone réel.

## API applicative introduite

- `NemoApp::begin_audio_capture(session, source_kind, device_id)`
- `NemoApp::pause_audio_capture(&mut capture)`
- `NemoApp::resume_audio_capture(&mut capture)`
- `NemoApp::audio_capture_frames_written(&capture)`
- `NemoApp::stop_audio_capture(capture)`

Le handle de capture reste opaque : les types CPAL, Hound et rtrb ne sont pas exposés par `nemo-app`.

## Hors périmètre de C1

- Commande CLI interactive `nemo ingest record` et commandes clavier `p` / `r` / `s`.
- Découverte des captures `partial` / `ready` après redémarrage, état `interrupted` des runs orphelins et import explicite via `nemo ingest recover`.
- Validation manuelle sur un périphérique réel.

Ces éléments sont réservés au patch 010-C2. Aucun benchmark ASR ni choix de débruitage n'est couvert ici.
