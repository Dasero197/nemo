# Patch 010 — Capture audio locale CPAL et récupération crash-safe

**Statut :** 010-A, 010-B et 010-C1 validés sur Fedora ; 010-C2 (CLI record/recover et récupération explicite) implémenté dans un patch en attente de validation cible ; test manuel du microphone et benchmarks ASR/débruitage restants
**Base de code :** `6952208` (`patch/phase2-audio-capture-orchestration`) ; incréments 010-A/B/C1 déjà commités
**Phase :** Phase 2 — audio et transcription
**Formatage :** différé ; aucun `cargo fmt` pendant ce patch.

## 1. Objectif

Ajouter l'enregistrement audio depuis un périphérique d'entrée local, sans introduire de dépendance au terminal dans les crates d'infrastructure. La capture doit être persistante pendant l'enregistrement, contrôlable (pause, reprise, arrêt), récupérable après une interruption et intégrée au modèle existant `ProcessingJob` / `ProcessingRun` et à l'import `Material`.

La capture PC est distincte de l'import d'un enregistrement externe (par exemple M4A issu d'un téléphone). Le fichier capturé devient une ressource audio ordinaire dans la bibliothèque du cours après finalisation et import.

## 2. Périmètre

### Inclus

1. Énumération des périphériques d'entrée et identification du périphérique par défaut.
2. Capture via CPAL, avec sélection explicite d'un périphérique si demandé.
3. Conversion bornée des formats d'échantillons pris en charge vers PCM 16 bits.
4. Transfert callback → writer par file SPSC bornée préallouée.
5. Écriture WAV sur un thread distinct du callback audio.
6. Checkpoints réguliers de l'en-tête WAV et synchronisation des données.
7. Fichier de travail `.partial.wav` conservé en cas d'arrêt brutal.
8. Finalisation atomique en fichier prêt à importer lorsque l'arrêt est normal.
9. Pause, reprise et arrêt contrôlés ; détection d'un débordement de file ou d'une erreur de périphérique.
10. Détection, inspection et récupération explicite des captures partielles ou finalisées mais non importées.
11. Intégration à `ProcessingJob` / `ProcessingRun` et import dans le cours/séance ciblé.
12. Commandes CLI interactives `nemo ingest record` et `nemo ingest recover` avec import explicitement confirmé.
13. Détection des processus encore actifs, marquage des runs orphelins `interrupted` et récupération idempotente sans réécrire le run d'origine.
14. Tests sans microphone réel au moyen de composants testables indépendamment de CPAL.

### Exclus

- Réduction du bruit RNNoise ou DeepFilterNet.
- VAD, diarisation et séparation de locuteurs.
- Transcription lancée automatiquement à la fin de la capture.
- Enregistrement distant ou serveur réseau.
- TUI complexe avec visualisation temps réel du niveau sonore.
- Reprise de la capture microphone après redémarrage : seule la partie déjà écrite est récupérable.

## 3. Dépendances candidates retenues pour ce patch

| Dépendance | Version à épingler | Usage | Précaution |
|---|---:|---|---|
| `cpal` | `0.18.2` | Accès aux périphériques et flux d'entrée natifs | Sous Linux, les fichiers de développement ALSA sont requis même si PipeWire/PulseAudio est utilisé. |
| `rtrb` | `0.4.1` | File SPSC bornée et temps réel entre callback et writer | Une file pleine est une erreur de capture, jamais une perte silencieuse. |
| `hound` | `3.5.1` | Écriture WAV PCM 16 bits | Appeler explicitement `flush()` aux checkpoints et `finalize()` à l'arrêt normal. |

Ces dépendances appartiennent à `nemo-media`, pas à `nemo-core`, `nemo-domain` ou `nemo-app`. Le contrat métier ne doit exposer aucun type CPAL, Hound ou rtrb.

Installation Ubuntu 24.04 :

```bash
sudo apt install libasound2-dev
```

CPAL 0.18 retourne les streams en pause sur tous les backends : l'adaptateur doit appeler explicitement `play()` après avoir construit le flux. `StreamConfig` est passé par valeur dans les méthodes `build_*_stream`.

## 4. Architecture et responsabilités

```text
nemo-cli
  └── nemo-app
       ├── nemo-core (AudioCaptureEngine / AudioCaptureSession)
       ├── nemo-store (jobs et runs SQLite, déjà présents)
       ├── nemo-vault (chemins sûrs, fichiers partiels, empreintes)
       └── nemo-media (CPAL + rtrb + Hound)
```

### `nemo-domain`

- Ajouter un type de job `AudioCapture` si le modèle existant ne peut pas représenter la capture sans détourner `Pipeline`.
- Ajouter une étape `Capture` à `ProcessingStage`.
- Garder les règles d'état dans `ProcessingJob` / `ProcessingRun`.
- Ne connaître aucun chemin absolu, périphérique CPAL ou format Hound.

La table `processing_jobs` stocke déjà le type sous forme de texte sans contrainte SQL fermée ; l'ajout de la valeur doit néanmoins être testé avec les parseurs et les anciens enregistrements.

### `nemo-core`

Créer des contrats indépendants de CPAL :

- `AudioInputDevice`: identifiant de sélection opaque, nom lisible et indicateur de périphérique par défaut.
- `AudioCaptureOptions`: périphérique optionnel, chemins de staging produits par l’application, capacité de file en frames et intervalle de checkpoint. La fréquence, les canaux et le format sont ceux effectivement négociés avec le périphérique et consignés dans le résultat.
- `AudioCaptureResult`: chemin relatif final, format, fréquence, canaux, nombre de frames, durée mesurée, taille et indicateur de récupération.
- `AudioCaptureEngine`: énumérer les entrées et démarrer une session.
- `AudioCaptureSession`: exposer `pause`, `resume`, un état/progrès mesuré et `stop` consommant la session pour garantir une finalisation unique.
- Erreurs normalisées : aucun périphérique, format non pris en charge, périphérique indisponible, file saturée, erreur callback, erreur writer, arrêt impossible.

Ne pas mettre `std::sync::mpsc::Receiver`, un handle CPAL ou un writer Hound dans les types du domaine. La forme exacte des méthodes doit être choisie pour rester object-safe et facilement testable avec un faux moteur.

### `nemo-media`

Implémenter l'adaptateur `CpalAudioCaptureEngine` :

1. Énumérer les périphériques d'entrée et obtenir leurs noms/IDs stables quand le backend les fournit.
2. Si aucun identifiant n'est fourni, utiliser le périphérique d'entrée par défaut ; si aucun périphérique n'est disponible, retourner une erreur explicite.
3. Lire la configuration d'entrée par défaut et son `SampleFormat` réel. Ne pas supposer que le périphérique fournit `f32` ou `i16` ; prendre en charge les formats PCM entiers 8/16/24/32/64 bits et flottants 32/64 bits proposés par l’adaptateur.
4. Construire un flux à la fréquence et au nombre de canaux effectivement négociés ; enregistrer ces valeurs dans les métadonnées.
5. Convertir dans le callback uniquement les échantillons et les pousser dans la file préallouée.
6. Le callback ne doit effectuer aucune allocation, opération disque, journalisation, attente bloquante, verrou mutex ou appel à FFmpeg.
7. Le callback ne doit pas paniquer. Les erreurs asynchrones sont publiées via un état atomique borné et observées par le contrôleur.
8. Un thread writer consomme la file, écrit les échantillons intercalés dans WAV PCM 16 bits, effectue des checkpoints réguliers, puis finalise le fichier lors d'un arrêt normal.
9. Toute saturation de file marque la capture comme dégradée/échouée. Nemo ne doit jamais présenter un fichier avec des échantillons perdus comme un enregistrement complet valide.

Une file SPSC est strictement mono-producteur/mono-consommateur. Le callback CPAL est l'unique producteur ; le thread writer est l'unique consommateur. Les contrôles utilisateur ne doivent pas manipuler directement la file.

## 5. Durabilité et cycle de vie des fichiers

### Répertoire de staging

Utiliser un emplacement interne ignoré par Git, par exemple :

```text
.nemo/captures/<capture-uuid>/capture.partial.wav
.nemo/captures/<capture-uuid>/capture.ready.wav
.nemo/captures/<capture-uuid>/capture.json
```

Tous les chemins doivent être produits par Nemo et validés via les primitives du vault. Aucun chemin utilisateur arbitraire ne doit être accepté pour un fichier temporaire. `.nemo/` est déjà exclu de Git.

### Pendant la capture

- Créer le fichier avec `create_new`; refuser tout écrasement. Écrire l’en-tête WAV initial, le synchroniser et synchroniser le répertoire avant de démarrer le flux, afin que le nom `.partial` soit durable dès le début.
- Écrire continuellement les samples sur disque via le writer thread.
- Toutes les 1 à 3 secondes (configurable pour tests), appeler `WavWriter::flush()` afin de mettre à jour l'en-tête WAV.
- Synchroniser les données sur disque à chaque checkpoint avec un handle fichier cloné conservé séparément du `WavWriter` si nécessaire.
- Écrire un petit manifeste atomique contenant `schema_version`, `capture_id`, `session_id`, début UTC, périphérique (nom/ID si disponible), sample rate, canaux, format PCM, compteur de frames et dernier checkpoint.
- Le manifeste ne doit pas contenir de données sensibles inutiles sur le poste ou les périphériques.

### Arrêt normal

1. Suspendre/arrêter le flux et empêcher toute nouvelle entrée.
2. Fermer proprement le flux CPAL afin que le producteur de la file soit abandonné.
3. Laisser le writer drainer les derniers samples.
4. Vérifier l'absence de saturation et d'erreur de callback.
5. `flush`, `sync_data`, `finalize`, puis synchroniser le répertoire.
6. Renommer atomiquement `capture.partial.wav` vers `capture.ready.wav` dans le même répertoire.
7. Calculer SHA-256 et taille ; écrire le manifeste final.
8. Importer `capture.ready.wav` via le cas d'usage d'ingestion existant, avec le `source_kind` fourni par l'utilisateur et un lien vers la séance demandée.
9. Ne supprimer le fichier `ready` de staging qu'après confirmation que la ressource importée et son manifeste sont persistés et vérifiés.

Si l'étape d'import échoue après la finalisation, conserver le fichier `ready` et proposer `nemo ingest recover`.

### Interruption brutale

- Un arrêt brutal ne peut pas finaliser le WAV, mais le dernier checkpoint doit rester lisible jusqu'au nombre de frames écrit avant ce checkpoint.
- Le fichier `.partial.wav` ne doit jamais être supprimé automatiquement.
- Au prochain démarrage ou à la demande, détecter les fichiers `partial` et `ready` orphelins.
- Vérifier la signature WAV et le nombre de frames ; ne pas se fier uniquement à l'extension.
- La récupération doit afficher la séance, la date, la durée récupérable, la taille et l'état du job associé.
- L'import d'une récupération doit être explicite, non silencieux ; l'utilisateur peut choisir de conserver le partiel en staging sans l'importer.
- Marquer le run de capture interrompu lorsqu'il est encore `running` en base. Une récupération de fichier ne doit pas réécrire l'historique du run original.

## 6. Intégration métier et CLI

Commandes visées :

```bash
nemo audio devices
nemo ingest record --session <SESSION_REF> [--source professor_lecture] [--device <DEVICE_ID>]
nemo ingest recover [--session <SESSION_REF>]
```

`--source` est obligatoire et utilise les valeurs existantes de `SourceKind`. Le contexte courant ne remplace pas silencieusement `--session` pour l'enregistrement : la séance doit être explicite pour éviter d'associer une capture à un mauvais cours.

En mode interactif, afficher avant de démarrer : cours, séance, périphérique, fréquence, canaux, chemin de staging, et un rappel que l'utilisateur doit avoir l'autorisation nécessaire pour enregistrer les participants/le cours.

Contrôles minimaux :

- `p` puis Entrée : pause ;
- `r` puis Entrée : reprise ;
- `s` puis Entrée : arrêt normal.

Le mode `--json`, `--no-interactive` ou sans terminal doit refuser un enregistrement sans durée/contrôle explicite. `recover` liste les candidats en lecture seule ; un import nécessite `--import <CAPTURE_ID>` ou la saisie explicite de l'identifiant à l'invite. Les modes JSON/non interactifs peuvent lister ou importer avec `--import`, mais ne sélectionnent jamais automatiquement une capture.

Le succès doit retourner la ressource importée, son identifiant court, le job/run, la durée, le périphérique et le chemin conservé. La sortie JSON doit rester exploitable par script.

## 7. Historique des traitements

- Créer le job avant la capture et démarrer un run avant de lancer le flux.
- La cible du job est la `Session` explicite.
- Le run conserve les options de capture, le périphérique sélectionné (métadonnées non sensibles), la version CPAL, le chemin de manifeste et le format réel.
- Le succès du run représente la capture finalisée et validée ; l'import de la ressource est une étape distincte qui doit être idempotente.
- Si Nemo s'arrête brutalement, le job reste détectable en état `running`. `recover` marque le run `interrupted` et traite le fichier partiel sans effacer le run.
- Aucune tentative précédente ou artefact n'est écrasé lors d'un retry.

## 8. Stratégie de tests

Les tests automatisés ne doivent pas exiger de microphone ou de serveur audio.

### Tests unitaires dans `nemo-media`

- conversion déterministe des formats d'échantillons réellement pris en charge vers PCM16 ;
- file pleine → signal d'erreur, compteur de perte, aucune réussite silencieuse ;
- file vide et drain après arrêt ;
- writer écrit des blocs intercalés et respecte l'alignement des canaux ;
- checkpoint produit un WAV lisible jusqu'au dernier checkpoint ;
- finalisation écrit un WAV lisible et la durée attendue ;
- collision de fichier → aucun écrasement ;
- erreur disque/permission → erreur observable et fichier partiel conservé si possible ;
- manifeste versionné, chemin relatif et valeurs bornées.

### Tests applicatifs dans `nemo-app`

- aucun job si la séance est absente ou invalide ;
- cible/session/cours cohérents ;
- source_kind obligatoire et validé ;
- capture réussie → fichier ready, import, lien à la séance et job/run finalisés ;
- échec import après capture → ready conservé, récupération possible ;
- crash simulé → run interrompu, partiel non supprimé ;
- recovery explicite et idempotente ;
- original importé inchangé et SHA-256 cohérent ;
- ressource déjà importée → pas de doublon, association séance idempotente.

### Tests CLI

- parsing et aide des commandes ;
- refus des modes non interactifs non bornés ;
- sélection de périphérique ambiguë ou absente ;
- commandes pause/reprise/arrêt ;
- format JSON stable.

### Validation manuelle Fedora / Ubuntu 24.04

Sur la machine Fedora de développement (et Ubuntu 24.04 si cette plateforme est testée), effectuer une capture courte (30 à 60 secondes), une pause/reprise, un arrêt normal, une capture plus longue, puis une interruption forcée contrôlée sur une capture de test afin de vérifier la récupération du dernier checkpoint. Ne jamais utiliser une capture de cours réelle sans autorisation.

## 9. Critères d'acceptation

Le patch n'est clôturable que si :

1. `nemo audio devices` liste les entrées et signale proprement l'absence de périphérique.
2. `nemo ingest record` enregistre une séance explicite, permet pause/reprise/arrêt et conserve un WAV PCM lisible.
3. Le callback CPAL ne réalise aucune E/S disque, allocation contrôlée par l'application, attente bloquante ou verrouillage mutex.
4. Une file saturée ou un callback en erreur ne peut pas donner lieu à un succès présenté comme complet.
5. Les checkpoints rendent le `.partial.wav` lisible jusqu'au dernier checkpoint confirmé.
6. Après arrêt normal, le fichier est finalisé, empreinté, importé et lié à la séance sans modifier l'original existant.
7. Après interruption, `nemo ingest recover` détecte les artefacts `.partial.wav` et `.ready.wav`, y compris les captures abandonnées en pause, et ne les importe qu'après sélection explicite.
8. Chaque capture possède un job/run traçable et un manifeste versionné.
9. Les tests workspace, Clippy strict, rustdoc et `verify.sh` passent avec `NEMO_SKIP_FORMAT=1`.
10. Le patch-report et les tests manuels sont consignés ; aucune conclusion de benchmark ASR ou de débruitage n'est ajoutée à ce patch.

## 10. Dépendances et références à vérifier pendant le patch

- CPAL 0.18.2 : <https://docs.rs/cpal/0.18.2/cpal/> ; Linux exige les fichiers de développement ALSA. Les streams démarrent en pause et exigent un appel explicite à `play()`.
- rtrb 0.4.1 : <https://docs.rs/rtrb/0.4.1/rtrb/> ; file SPSC wait-free, de capacité bornée ; un `push` sur une file pleine retourne une erreur.
- Hound 3.5.1 : <https://docs.rs/hound/3.5.1/hound/struct.WavWriter.html> ; `flush()` met à jour l'en-tête WAV et permet des checkpoints ; `finalize()` doit être appelé explicitement pour observer les erreurs de finalisation.

## 11. Sous-incréments recommandés

Pour limiter le risque et garder des patchs testables :

- **010-A — Contrats et découverte des périphériques :** dépendances, types `nemo-core`, énumération CPAL, `nemo audio devices`, tests et documentation — implémenté dans ce sous-incrément.
- **010-B — Capture et writer crash-safe :** file SPSC, callbacks CPAL, writer WAV, checkpoints, gestion d'erreur et tests sans matériel.
- **010-C1 — Orchestration et vault :** jobs/runs, manifeste, intégration au vault et liaison explicite à la séance — validé.
- **010-C2 — CLI et récupération :** `nemo ingest record`, confirmation préalable, pause/reprise/arrêt, inventaire/import explicite des `.partial.wav` et `.ready.wav`, reprise après interruption — en validation.

Chaque sous-incrément se termine par un commit distinct. La Phase 2 reste ouverte jusqu'aux benchmarks ASR comparatifs et à l'évaluation du débruitage.
