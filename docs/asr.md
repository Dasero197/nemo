# Transcription ASR

Nemo expose une interface de transcription commune à trois moteurs : deux
moteurs locaux (faster-whisper, whisper.cpp) et un moteur distant (`remote`) qui
passe par un profil fournisseur de `nemo-ai`. Le moteur,
le modèle logique et le profil technique sont trois préférences distinctes. Le
workflow applicatif conserve le même parcours de prévalidation, normalisation,
transcription, persistance et révision, quel que soit le backend sélectionné.

## Disponibilité réelle

L'architecture et les commandes de configuration sont intégrées, mais la
qualification de distribution ASR n'est pas encore terminée :

- **faster-whisper est le moteur par défaut** des configurations livrées. Le
  worker `nemo-faster-whisper-worker` est une ressource du catalogue
  `nemo-deps` : `nemo deps tools install` télécharge le bundle de la dernière
  release de `nemo_faster_whisper_worker` pour la plateforme, le vérifie par le
  `SHA256SUMS.txt` de cette release, puis Nemo le valide par son manifeste de
  capacités. Son chemin peut aussi être indiqué par
  `NEMO_FASTER_WHISPER_WORKER_BIN`.
- **whisper.cpp reste sélectionnable** comme moteur secondaire. Son exécutable
  est géré par le catalogue de dépendances et peut être installé ou compilé
  selon la plateforme et les prérequis disponibles.
- **Le téléchargement des modèles est activé** pour les snapshots épinglés de
  `Systran/faster-whisper-*` et `ggerganov/whisper.cpp`. Nemo récupère la liste des
  fichiers de la révision exacte, vérifie les objets LFS en SHA-256 et les blobs
  Git ordinaires en SHA-1 Git, puis publie le modèle par renommage atomique.
- `nemo deps asr-models verify` contrôle à nouveau les tailles et empreintes upstream ; cette
  commande nécessite une connexion à Hugging Face. Un modèle complet que Nemo ne
  connaissait pas encore (copie manuelle, installation antérieure) est alors
  enregistré avec l'empreinte de son manifeste. Les téléchargements interrompus
  conservent les fichiers `.partial` et reprennent lors d'une nouvelle tentative.

Le bundle du worker suit sa dernière release, sans empreinte épinglée dans
Nemo : sa qualification sur chaque plateforme reste une condition de
publication, et Nemo ne simule jamais sa présence.

## Organisation de `nemo config asr`

Toute la configuration de la transcription se trouve sous `nemo config asr` ;
`nemo config defaults set asr.*` est refusé et indique la commande à utiliser.

| Groupe | Commandes | Rôle |
| --- | --- | --- |
| Commun à tous les moteurs | `show`, `engine show\|set`, `set-language <auto\|code>` | Vue d'ensemble, moteur actif, langue parlée |
| `local` (faster-whisper, whisper.cpp) | `local show`, `local set-engine <moteur>`, `local set-model <modèle>`, `local transcribe-set …`, `local set-timeout <s>`, `local set-whisper-cpp-program <programme>` | Moteur local préféré, modèle par défaut, profils techniques (threads, décodage), délai, exécutable |
| `remote` | `remote show`, `remote set-provider <profil>`, `remote set-segment-seconds <s>` | Profil fournisseur de transcription, découpage de l'audio |
| `course-profile` | `course-profile set [<cours>] …`, `course-profile reset [<cours>]` | Langue, prompt et lexique propres à un cours (stockés dans le vault) |

Les modèles se téléchargent, se vérifient et se retirent avec `nemo deps
asr-models list|show|download|verify|remove` : `nemo config` configure, `nemo
deps` télécharge. La préparation audio (profil, débruitage vocal) se règle avec
`nemo config audio`.

## Diagnostic de départ

```bash
nemo config asr show
nemo config asr engine show
nemo deps asr-models list
nemo config asr local transcribe-set list
nemo doctor
nemo deps list
```

`nemo doctor` est en lecture seule : il diagnostique le moteur, les exécutables
et le modèle configuré. Un modèle téléchargé ou vérifié par Nemo est reconnu par
son reçu, sans recalcul d'empreinte : le diagnostic contrôle la présence et la
taille de chacun de ses fichiers. Un modèle présent mais jamais vérifié, ou dont
les fichiers ont changé, reste signalé jusqu'à
`nemo deps asr-models verify <model>`. Il contrôle aussi le profil technique par
défaut et ce qu'il exige, lus comme au préflight (`asr_transcribe_set`, puis un
contrôle `asr_auxiliary_<id>` par artefact exigé, aujourd'hui
`asr_auxiliary_silero_vad` avec whisper.cpp) : un set illisible ou incompatible,
et un artefact exigé mais altéré ou absent alors que le modèle est installé, sont
des erreurs, puisque chaque transcription échouerait ; un artefact absent avant
toute installation reste un avertissement. `asr_transcribe_sets` signale un
ancien set `legacy-threads-N` que la mise à niveau a laissé tel quel, ou celui
qu'elle vient d'aligner. Il n'installe ni moteur ni modèle. `nemo deps list` affiche les sources et méthodes de résolution connues.

`nemo config asr engine set`, `nemo config asr local transcribe-set set-default`
et `transcribe-set validate` aboutissent même si le set choisi exige un artefact
absent ou altéré, mais leur résultat porte un `warning` qui donne la commande
d'installation : la prochaine transcription échouerait sans lui.

## Sélectionner le moteur

```bash
nemo config asr engine show
nemo config asr engine set faster-whisper
# Ou, pour une machine contrainte en mémoire :
nemo config asr engine set whisper.cpp
nemo doctor
nemo deps list
```

Le changement valide la compatibilité du profil technique par défaut, mais ne
procède ni à l'installation du worker ni au téléchargement du modèle.

### Changer de moteur pour une seule transcription

`nemo transcribe --engine <moteur>` utilise un autre moteur pour cette commande
seulement ; la configuration n'est pas modifiée et la commande suivante revient
au moteur par défaut.

```bash
# Moteur par défaut distant, mais un audio très long à traiter en local :
nemo transcribe cours-long.m4a --engine local
# Moteur par défaut local, mais ce cours-ci en distant :
nemo transcribe seance.m4a --engine remote
# Un moteur local précis :
nemo transcribe seance.m4a --engine whisper.cpp
```

- `local` désigne le moteur local préféré : le moteur par défaut s'il est local,
  sinon celui de `nemo config asr local set-engine <faster-whisper|whisper.cpp>`
  (faster-whisper si rien n'est réglé). Quand le moteur par défaut est local,
  `local set-engine` le change aussi : les deux réglages ne se contredisent
  jamais, et `nemo config asr engine set <moteur local>` les règle ensemble.
- Le moteur choisi passe le même préflight qu'un moteur par défaut, avant toute
  normalisation : profil de transcription résolu pour `remote` (sinon
  `nemo config asr remote set-provider`), modèle installé pour un moteur local
  (sinon `nemo deps asr-models download <modèle>`), section du moteur
  présente dans le profil technique par défaut.
- `--model` ne s'applique qu'à un moteur local. La protection contre la
  retranscription (`--recompute`) et la réutilisation de la normalisation sont
  inchangées. Le run enregistre le moteur réellement utilisé ; une transcription
  distante incomplète n'est pas reprise par un run local, qui est un run distinct.
- Avec plusieurs ressources, le moteur choisi vaut pour toutes. Pour
faster-whisper, la résolution du programme suit cet ordre :

1. `NEMO_FASTER_WHISPER_WORKER_BIN`, lorsqu'il est défini explicitement ;
2. le worker installé par `nemo deps tools install` dans le magasin de ressources
   (`resources/nemo_faster_whisper_worker/<version>/` sous le répertoire de données
   de Nemo, ou sous `%LOCALAPPDATA%\Nemo\Nemo\data` sous Windows), téléchargé depuis la dernière release du worker et vérifié par
   son empreinte ;
3. le worker voisin du binaire Nemo (packaging portable) ;
4. le worker utilisateur dans `~/.local/bin` (macOS et Linux) ;
5. le nom du programme dans le `PATH`.

Le magasin de ressources est décrit dans [dependencies.md](dependencies.md).
L'ancien emplacement `runtime/asr/faster-whisper/current` n'est plus lu : un
worker installé ainsi doit être réinstallé avec `nemo deps tools install`.

Pour développer contre un checkout worker indépendant, utilise
`scripts/start-from-source.sh --worker-source <repo-worker> --setup-worker --`
(ou son équivalent PowerShell). Pour relier un worker source à une installation
Nemo locale, `scripts/install-from-source.sh --worker-source <repo-worker>
--setup-worker` installe un petit launcher dans `~/.local/bin`. Le worker du
magasin de ressources conserve la priorité sur ce launcher utilisateur. Le worker reste un
processus CLI enfant ; il n'ouvre aucun port et ne démarre aucun serveur.

Le worker doit répondre à `--version` et `--capabilities --json` avec un
manifeste compatible avec le protocole attendu. Ne contourne pas ces contrôles
en renommant un autre programme.

Pour whisper.cpp, `NEMO_WHISPER_CLI_BIN` peut désigner un exécutable
`whisper-cli` fourni par l'utilisateur. Sans override, Nemo utilise la résolution
du catalogue, les binaires voisins de l'installation et les emplacements
utilisateurs déclarés.

## Moteur distant

Le moteur `remote` transcrit l'audio par un profil fournisseur déclarant la
capacité `transcription`. Seul Gemini est pris en charge aujourd'hui ; un profil
d'un autre protocole est refusé dès sa déclaration.

```bash
# 1. Déclarer un profil Gemini qui déclare la capacité transcription
nemo config providers add gemini-audio --kind gemini --model <modèle> \
  --capability transcription
nemo config providers set-credential gemini-audio
# 2. En faire le profil de transcription ; régler la durée des morceaux (facultatif)
nemo config asr remote set-provider gemini-audio
nemo config asr remote set-segment-seconds 420
# 3. Sélectionner le moteur, puis vérifier
nemo config asr engine set remote
nemo config asr remote show
nemo doctor
```

Le moteur distant utilise le profil par défaut de la capacité `transcription`,
comme toute fonctionnalité utilise le défaut de la capacité qu'elle déclare.
`remote set-provider` est le raccourci de `nemo config providers defaults set
transcription <profil>` : les deux écrivent le même réglage. Sans défaut
choisi, Nemo prend le seul profil compatible s'il n'y en a qu'un. `engine set
remote` refuse la sélection si aucun profil de transcription n'est résolu. Les
profils de secours (`set-fallbacks`) ne s'appliquent pas à la transcription.

**Confidentialité.** Avec ce moteur, l'audio quitte la machine : chaque morceau
de l'audio normalisé est envoyé au fournisseur du profil. La CLI le rappelle
avant la normalisation. Les moteurs locaux restent le choix par défaut.

Fonctionnement :

- L'audio normalisé (WAV PCM 16 bits, 16 kHz, mono) est découpé en Rust, sans
  FFmpeg ni réencodage, en morceaux de `remote set-segment-seconds` (60 à 1800 s,
  420 par défaut) avec 2 s de recouvrement. Un morceau de 420 s pèse environ
  13 Mo, soit 18 Mo une fois encodé pour l'envoi. Nemo refuse un envoi de plus
  de 100 Mo ; la limite réellement appliquée par le fournisseur n'a pas encore
  été confirmée par un essai, et le défaut reste sous 20 Mo par prudence. Un
  refus « requête trop volumineuse » se corrige en réduisant cette durée.
- Un morceau est envoyé puis traité dans le délai du profil
  (`--timeout-seconds`, 120 s par défaut) : sur une connexion lente, déclare
  le profil de transcription avec un délai plus long, par exemple 600 s.
- Les morceaux sont envoyés en `audio/wav` avec horodatage par mot. Les mots
  sont recalés sur la chronologie de l'audio entier ; la frontière entre deux
  morceaux est placée au milieu du recouvrement, ce qui évite les doublons.
- Les mots sont regroupés en segments à chaque fin de phrase, à chaque pause de
  plus de 800 ms et au plus tous les 30 s. La sortie brute suit le format JSON
  de whisper.cpp, de sorte que la récupération et la révision restent communes.
- Chaque morceau reçu est enregistré dans `.nemo/asr-remote/` du vault. Une
  transcription interrompue (arrêt, quota, coupure réseau) reprend au premier
  morceau manquant ; le dossier de reprise est supprimé après succès.
- La langue (`nemo config asr set-language` ou `--language`) et le lexique (`--lexicon`) sont
  transmis au fournisseur ; `auto` laisse le fournisseur détecter la langue.
- Les quotas, nouvelles tentatives, cooldowns et l'usage (octets et durée audio)
  sont ceux de `nemo-ai`, comme pour les autres opérations IA.

Le moteur distant n'a pas de modèle local : `--model` est refusé à la
transcription et `nemo deps asr-models` demande alors `--engine`. La
provenance enregistrée avec le transcript est le profil, le protocole et le
modèle du fournisseur (`remote_model`) ; `model_sha256` vaut alors `null`.

## Catalogue logique des modèles

Les cinq IDs logiques reconnus par Nemo sont `tiny`, `base`, `small`, `medium` et
`large-v3`. Ce même catalogue est utilisé pour les deux moteurs : cinq modèles
logiques donnent exactement dix artefacts physiques (cinq CTranslate2 et cinq GGML).

| ID logique | Artefact faster-whisper | Artefact whisper.cpp |
|---|---|---|
| `tiny` | Répertoire CTranslate2 | Fichier GGML |
| `base` | Répertoire CTranslate2 | Fichier GGML |
| `small` | Répertoire CTranslate2 | Fichier GGML |
| `medium` | Répertoire CTranslate2 | Fichier GGML |
| `large-v3` | Répertoire CTranslate2 | Fichier GGML |

Les formats ne sont pas interchangeables : faster-whisper charge un répertoire
CTranslate2 multi-fichiers ; whisper.cpp charge un fichier GGML. Le chemin
physique est résolu en fonction du moteur et de l'ID logique.

```bash
nemo deps asr-models list
nemo deps asr-models show small
nemo deps asr-models show small --engine whisper.cpp
nemo deps asr-models download small
nemo deps asr-models verify small
nemo config asr local set-model small
```

`nemo config asr local set-model` sélectionne un ID logique ; il ne garantit pas que l'artefact est
installé. Le préflight de transcription valide l'exécutable, le modèle local,
le profil technique, les options et les empreintes avant toute normalisation audio
coûteuse.

`large-v3-turbo` n'est pas un ID logique Nemo. Les fichiers Turbo présents dans
le dépôt `ggerganov/whisper.cpp` ne sont donc pas exposés par la CLI et ne sont
pas ajoutés aux modèles ASR de Nemo. Le catalogue s'arrête volontairement à
`large-v3` pour conserver la même liste de cinq IDs sur les deux moteurs.

Le téléchargement utilise toujours une révision immuable, jamais `main` ou un
tag mutable. Les gros fichiers Hugging Face (LFS/Xet) sont vérifiés par SHA-256 ;
les petits fichiers stockés comme blobs Git sont vérifiés avec le SHA-1 Git,
qui inclut l'en-tête `blob <taille>\0`. Une révision upstream différente de celle
épinglée dans le catalogue fait échouer le téléchargement et la vérification.

La suppression passe par `nemo deps asr-models remove`, demande une confirmation (ou `--yes`
hors terminal, avec `--json` ou `--no-interactive`) et utilise un verrou exclusif. Elle échoue si une transcription utilise déjà l'artefact.

## Profils techniques

Un profil technique contient les paramètres techniques communs et les options
propres à chaque moteur. Les profils intégrés, dont `standard`, sont en lecture
seule. Clone un profil intégré pour créer une variante utilisateur :

```bash
nemo config asr local transcribe-set list
nemo config asr local transcribe-set show standard
nemo config asr local transcribe-set clone standard low-memory
nemo config asr local transcribe-set validate low-memory
nemo config asr local transcribe-set set-default low-memory
nemo config asr local transcribe-set export low-memory low-memory.toml
nemo config asr local transcribe-set import low-memory.toml
```

Le champ `threads` a une source unique dans le profil technique. Les options
spécifiques à faster-whisper et whisper.cpp résident dans leurs sections
respectives. Le set ne contient ni le moteur global, ni le modèle par défaut,
ni la langue, le prompt ou le lexique pédagogique du cours.

- Les profils personnalisés sont stockés dans `transcribe-sets/` du répertoire
  de configuration utilisateur, hors du vault.
- `clone` crée un nouvel identifiant sans modifier le profil source.
- `import` refuse d'écraser un profil existant ; `export` écrit un nouveau fichier.
- `validate` vérifie le schéma et les capacités du moteur ; `set-default` refuse
  un set incompatible avec le moteur sélectionné.

Le set intégré `standard` suit les versions de Nemo : qui l'utilise reçoit ses
nouveaux réglages à la mise à jour. Les sets `legacy-threads-N`, créés par la
migration de l'ancienne préférence `transcription.threads`, sont des copies de
`standard` : tant que l'utilisateur ne les a pas modifiés, Nemo les aligne sur
le `standard` courant, en conservant leurs threads, et garde l'ancienne version
dans `legacy-threads-N.toml.pre-standard-update.bak`. Un set modifié, cloné ou
importé n'est jamais touché. Cette mise à niveau n'a lieu qu'avec une commande
ASR (`nemo transcribe`, `nemo config asr`, `nemo deps asr-models`,
`nemo doctor`) : lire ou modifier les préférences ne touche jamais aux sets. Elle
ne bloque aucune commande : un set qu'elle ne peut pas traiter (dossier à la
place du fichier, sauvegarde impossible, dossier en lecture seule) reste tel
quel et elle passe aux autres.

Nemo l'annonce une fois, sur la sortie d'erreur de la commande ou dans la
progression de `nemo transcribe` :

```text
profil technique `legacy-threads-8` aligné sur le `standard` actuel (VAD Silero, replis plus courts) ; 8 threads conservés. Ancienne version : <chemin>.
```

Si le moteur local en usage est whisper.cpp et que le VAD manque, l'annonce
donne aussi la commande qui l'installe. Un set laissé tel quel est signalé à
chaque commande ASR tant qu'il n'est pas corrigé, avec sa raison et son chemin ;
`nemo doctor` le signale par `asr_transcribe_sets`, et
`nemo config asr show --json` détaille le bilan sous `legacy_set_upgrades`.

### Options de décodage, VAD et anti-hallucination

Les options marquées « facultative » peuvent être omises : le moteur garde
alors sa propre valeur par défaut, et un set écrit avant leur ajout transmet
exactement les mêmes options qu'avant.

| Option | faster-whisper | whisper.cpp | Rôle |
| --- | --- | --- | --- |
| `vad_filter` | obligatoire | facultative (`--vad`) | Silero VAD : seule la parole détectée est décodée ; les horodatages restent ceux de l'audio complet |
| `[…vad_parameters]` | facultative | facultative | `threshold`, `min_speech_duration_ms`, `min_silence_duration_ms`, `speech_pad_ms`, `max_speech_duration_s` (facultatif) |
| `temperature` | liste de replis | `temperature` + `temperature_increment` | Températures essayées quand un décodage échoue |
| `best_of` | facultative | facultative (`--best-of`) | Tirages par température de repli supérieure à 0 |
| `compression_ratio_threshold`, `log_prob_threshold` | obligatoires | `entropy_threshold`, `log_prob_threshold` facultatives | Critères d'échec qui déclenchent un repli |
| `repetition_penalty`, `no_repeat_ngram_size` | facultatives | — | Freinent les répétitions pendant le décodage |
| `hallucination_silence_threshold` | facultative | — | Saute les silences suspects (secondes) ; active les horodatages par mot |
| `suppress_non_speech_tokens` | — | facultative (`--suppress-nst`) | Écarte les tokens non vocaux |

faster-whisper embarque Silero VAD. whisper.cpp lit un modèle VAD GGML à part
(`ggml-org/whisper-vad`, `ggml-silero-v6.2.0.bin`, révision et SHA-256
épinglés) : `nemo deps asr-models download <modèle> --engine whisper.cpp`
l'installe avec le modèle Whisper, sous `whisper.cpp/silero-vad/` du magasin des
modèles. Il se gère aussi seul, sous le nom `silero-vad` :
`nemo deps asr-models show|download|verify|remove silero-vad`, et `download` le
répare s'il est altéré. Il part avec le dernier modèle whisper.cpp retiré. Quand le set active le VAD de whisper.cpp, le
préflight vérifie ce fichier avant toute normalisation, et `nemo doctor` le
diagnostique. Le run le verrouille en lecture jusqu'à la fin : `download` ou
`remove silero-vad` est refusé pendant ce temps. Il revérifie son empreinte
après la transcription, et note sa révision, son SHA-256 et sa taille sous
`auxiliary_artifacts` dans les options du run. Un fichier modifié en cours de
route fait échouer le run ; seul le JSON brut conservé peut alors être
récupéré.

Le VAD retire du décodage les silences, les bruits sans voix et les pauses : ce
sont les passages où Whisper perd le plus de temps et invente le plus de texte.
Il ne retire pas les voix secondaires, qui restent de la parole. Un seuil trop
haut ou une marge trop courte peut couper une parole faible ; les valeurs du
set `standard` gardent une marge de 400 ms autour de chaque passage. Le VAD
juge l'audio normalisé : la réduction de bruit du profil audio l'aide à
reconnaître une voix lointaine dans le bruit de salle.

Le set `standard` active Silero VAD sur les deux moteurs (seuil 0,5, parole
d'au moins 250 ms, coupure après 1 s de silence, marge de 400 ms ; seul le
seuil est mesuré, les durées reprennent les défauts des moteurs), garde
`beam_size = 5` et 4 threads, et limite les replis à `[0.0, 0.4, 0.8]` avec
deux tirages (`best_of = 2`) ; whisper.cpp ajoute `suppress_non_speech_tokens`.
`hallucination_silence_threshold`, `repetition_penalty` et
`no_repeat_ngram_size` restent désactivées : mesurées ou risquées, elles ne
sont pas des réglages par défaut. Mesures : `docs/asr-benchmarks.md`.

### Prompt du cours

Le prompt du cours (contexte libre et lexique) n'atteint pas le modèle de la
même façon selon le moteur et le profil technique :

| Moteur | `condition_on_previous_text` | Prompt reçu par le modèle |
|---|---|---|
| faster-whisper | `false` (set `standard`) | première fenêtre de 30 s de parole seulement |
| faster-whisper | `true` | premières fenêtres, jusqu'à ce que le texte transcrit le remplace |
| whisper.cpp | `false` (set `standard`) | jamais : `--prompt` n'est pas passé |
| whisper.cpp | `true` | premières fenêtres, jusqu'à ce que le texte transcrit le remplace |
| distant | — | seul le lexique, comme vocabulaire |

Avec whisper.cpp, `condition_on_previous_text = false` devient
`--max-context 0`. `whisper-cli` 1.9.6 ne place un prompt, même avec
`--carry-initial-prompt`, que dans le contexte textuel du modèle
(`src/whisper.cpp`, `whisper_full_with_state` : le prompt n'entre dans une
fenêtre que si `n_max_text_ctx > 0`). Sans contexte, aucun prompt n'est donc
appliqué, et Nemo ne le passe pas. Rétablir le contexte ramènerait les boucles
du texte précédent : le set `standard` le laisse coupé.

Chaque run consigne ce qu'il en a été : `prompt_delivery` (`not_sent`,
`first_window_only` ou `until_displaced`), `submitted_prompt` (le prompt
réellement reçu, `null` sinon) et, pour whisper.cpp, `engine_arguments` (la
ligne de commande exacte, chemins remplacés par des repères). La récupération
et la détection des échos du prompt lisent ces valeurs ; un run plus ancien
suit la règle de son époque. La transcription annonce le sort du prompt avant
de commencer, `nemo config asr course-profile set` le dit dès l'enregistrement,
et le résultat l'affiche (« Prompt du cours »).

### Débruitage vocal

Le débruitage vocal fait partie de la préparation audio, pas du Transcribe
Set : il se règle avec `nemo config audio` (débruiteur par défaut, réglages
de RNNoise et de DeepFilterNet3) et se choisit pour une commande avec
`--voice-enhancement none|rnnoise|deep-filter`. Nemo est livré sans débruiteur
par défaut. Détails, installation et mesures :
[transcription-quality-pipeline.md](transcription-quality-pipeline.md).

## Résolution et workflow

La langue effective suit cette priorité : option explicite d'exécution, profil
du cours, puis préférence globale `asr.language`. Le prompt et le lexique sont
résolus depuis le profil pédagogique du cours et les apports explicites de
l'exécution selon les règles de combinaison existantes. Ils ne sont pas copiés
dans le profil technique.

Le workflow applicatif :

1. Résout les préférences globales, le moteur et l'ID de modèle.
2. Charge et valide le profil technique pour le moteur sélectionné.
3. Prévalide le worker/exécutable, le modèle local et les options effectives.
4. Crée la dérivation audio normalisée seulement après le succès du préflight.
5. Exécute le moteur dans un job/run ASR distinct ; l'adaptateur écrit la sortie
   brute à l'emplacement fourni et ne décide pas de sa récupération.
6. `nemo-app` valide le résultat. Si l'exécution échoue mais qu'une sortie brute
   régulière existe, il tente automatiquement une récupération sans relancer
   l'inférence.
7. Conserve le JSON brut et le job source, puis crée si possible un nouveau run
   de récupération avec les segments exploitables et les diagnostics.
8. Autorise consultation, récupération explicite et corrections humaines sous
   forme de révisions immuables.

La récupération est postérieure à l'exécution : Nemo ne demande pas aux moteurs de
publier des checkpoints segmentaires et ne reprend pas une inférence au milieu.
Il inspecte uniquement les artefacts que le moteur a effectivement écrits à
l'emplacement convenu. Si aucun résultat exploitable n'a été écrit, une nouvelle
transcription complète est nécessaire.

Les événements JSONL de progression du worker faster-whisper sont des métadonnées
de suivi, distinctes du JSON de transcription. Si une position de progression
dépasse la durée audio annoncée, Nemo émet un avertissement, ignore cette mesure
et son pourcentage associé, puis continue à superviser le worker. Cette anomalie
ne suffit pas à interrompre l'inférence ni à rejeter le transcript. Les timestamps
des segments du résultat final restent soumis aux validations applicatives de
`nemo-app` et, lorsqu'ils sont invalides ou hors durée, suivent les règles de
quarantaine et de réconciliation. Les erreurs de séquence, de corrélation, de
structure JSONL ou les événements terminaux incohérents restent des erreurs de
protocole bloquantes.

Quand des segments sont isolés, `transcript-quarantine.json` est créé à côté de
`transcript.json`. Il conserve les objets source encore lisibles, les diagnostics
structurés et l'état de chaque bloc. Le transcript principal reste utilisable sans
obliger l'utilisateur à corriger la quarantaine.

Chaque run conserve un snapshot des préférences résolues, du moteur, de la
version détectée, du modèle, du profil technique, des paramètres et des empreintes,
dont celles des artefacts auxiliaires comme le VAD de whisper.cpp
(`auxiliary_artifacts`).
Les révisions humaines ne modifient ni l'audio original ni le JSON brut du moteur.

```bash
# Exécution : l'administration du catalogue reste sous `config asr`.
nemo transcribe <référence-ressource>
nemo transcript show <référence-ressource>
nemo transcript edit <référence-ressource>
```

## Plateformes et qualification restante

Les quatre cibles de release Nemo sont Linux x86-64, Windows x86-64, macOS Intel
x86-64 et macOS Apple Silicon ARM64. Les workflows Nemo compilent et testent le
workspace sur ces runners ; cela ne prouve pas que le worker Python externe
fonctionne sur ces quatre systèmes.

Le dépôt du worker est séparé et n'est pas inclus dans cette archive de sources.
Sa CI, ses archives runtime autonomes, son SBOM et ses tests d'inférence réels
doivent être qualifiés dans ce dépôt avant d'annoncer faster-whisper comme
installation clé en main. Une campagne réelle doit également utiliser les
artefacts de modèles qualifiés sur chaque plateforme et parcourir transcription,
corrections et traitements aval (digest, quiz, export).

## Références

- [Dépendances et limites d'installation](./dependencies.md)
- [Qualité et résilience des transcriptions](./transcription-quality-pipeline.md)
- [Révisions de transcription](./transcription-revisions.md)
- [Validation de bout en bout](./e2e-validation.md)
- [Benchmarks ASR de référence](./asr-benchmarks.md)
