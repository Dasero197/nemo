# Qualité et résilience des transcriptions audio

Cette évolution ajoute une configuration ASR par cours, une mesure facultative du
bruit ambiant, des profils FFmpeg déterministes et une récupération partielle des
sorties Whisper. Tous les traitements restent locaux. L'original audio et la
sortie JSON brute de Whisper sont conservés.

## Profil de transcription par cours

Un cours peut définir une langue prioritaire unique, un contexte initial et un
lexique permanent. La ressource audio est toujours rattachée à son cours ; la
transcription résout donc le profil propriétaire même lorsque ce cours n'est
pas le contexte actif.

Exemples :

```bash
# Définir le profil du cours courant (contexte affiché par `nemo context show`)
nemo config asr course-profile set --language fr \
  --prompt "Cours de bases de données distribuées" \
  --lexicon ~/.config/nemo/lexicons/bases-distribuees.txt

# Cibler explicitement un autre cours
nemo config asr course-profile set COURSE --language en

# Effacer uniquement le prompt du cours courant
nemo config asr course-profile set --clear-prompt

# Réinitialiser le profil complet du cours courant
nemo config asr course-profile reset
```

La référence de cours est facultative pour `course-profile set` et
`course-profile reset`. Sans référence, Nemo utilise d'abord le cours du
contexte courant ; si aucun cours n'est sélectionné, il infère le cours unique
actif de l'année courante ou active. Si plusieurs cours conviennent, la commande
refuse de choisir arbitrairement et affiche les références possibles. Une
référence explicite permet toujours de cibler un autre cours.

La priorité est : configuration globale Nemo, profil du cours, puis option
explicite de la transcription. Un seul code de langue est envoyé à
`whisper-cli`. Une exécution bilingue doit choisir la langue prioritaire ;
Whisper peut néanmoins reconnaître des mots d'une autre langue. La CLI ne
transmet jamais une liste de langues au moteur.

Le prompt et le lexique du cours sont complétés par les options de l'exécution.
Les options `--replace-prompt` et `--replace-lexicon` remplacent séparément les
valeurs du cours.

## Import et capture avec un préambule de bruit

Un fichier importé peut indiquer que ses premières secondes contiennent un
échantillon de bruit ambiant sans parole. Les durées acceptées sont 5, 10, 15 et
20 secondes. En terminal interactif, Nemo pose la question à l'import ; en mode
script, utiliser `--noise-sample-seconds`. La même option est disponible au
lancement d'une capture ; le compte à rebours est effectué avant le début du
cours.

```bash
nemo ingest add enregistrement.wav --noise-sample-seconds 10
nemo ingest record --noise-sample-seconds 10
```

Le préambule reste dans le fichier original et dans la dérivation normalisée.
FFmpeg apprend le profil de bruit sur cette plage, puis applique la réduction à
la suite du flux. Le préambule n'est ni retiré ni déplacé ; la durée et les
timestamps restent donc alignés sur l'original. Si la durée choisie est supérieure ou égale à la durée du fichier,
la normalisation est refusée.

## Profils audio

Les profils disponibles sont :

- `minimal` : conversion au format WAV PCM 16 kHz mono sans amélioration
  acoustique ;
- `speech` : profil livré par défaut, réduction de bruit modérée ;
- `lecture-room` : réduction de bruit plus forte pour une salle difficile.

`--enhance` choisit le profil d'une commande ; sans cette option, Nemo applique
celui de `nemo config audio set-profile minimal|speech|lecture-room`. Un profil
choisi avant 0.5 dans `defaults.json` (`audio.normalization.enhancement` ou
`cli.audio_enhancement`) est repris une fois dans cette préférence ; les anciens
noms `passthrough` et `broadcast` deviennent `minimal` et `lecture-room`.

Les deux profils améliorés suivent la même chaîne FFmpeg :

1. conversion en 16 kHz mono **en premier**, pour que les filtres travaillent
   sur le signal final plutôt que sur l'original (souvent 48 kHz stéréo) ;
2. passe-haut à 100 Hz (grondements, chaises, manipulations du micro) et
   passe-bas à 7,6 kHz (au-delà, rien n'est utile à l'ASR à 16 kHz) ;
3. réduction de bruit `afftdn` (10 dB pour `speech`, 14 dB pour
   `lecture-room`), apprise sur le préambule de bruit s'il est indiqué ;
4. limiteur contre l'écrêtage.

Les profils ne normalisent pas le volume. Whisper normalise lui-même son
spectrogramme, et une normalisation dynamique (`loudnorm`, `dynaudnorm`) remonte
le bruit et les voix lointaines pendant les pauses, ce qui favorise les
hallucinations ; `loudnorm` représentait aussi l'essentiel du temps de
normalisation. Une normalisation produite par une version précédente de ces
chaînes n'est jamais réutilisée : la transcription suivante repart de
l'original.

Les alias historiques `passthrough` et `broadcast` restent acceptés. Aucun
traitement neuronal ni filtre spécialisé de dé-réverbération n'est requis.

```bash
nemo audio normalize RESOURCE --enhance speech --open
nemo audio normalize RESOURCE --enhance lecture-room --noise-sample-seconds 10 --open
nemo audio play RESOURCE
nemo audio play RESOURCE --normalized
```

Chaque passe part de l'original. Les dérivations sont distinctes et
immuables ; on n'empile jamais Speech puis Lecture Room sur le même WAV.

Lorsqu'un terminal interactif est utilisé, `nemo transcribe RESOURCE`
normalise d'abord l'audio, affiche les commandes permettant d'écouter
l'original et la dernière dérivation, puis demande de confirmer ou de choisir
un autre profil. En cas de nouvelle passe, la normalisation repart de
l'original. En mode JSON ou `--no-interactive`, Nemo utilise directement le
profil explicitement fourni ou le défaut configuré.

## Débruitage vocal neuronal, au choix de l'utilisateur

Nemo est livré sans débruiteur neuronal : la chaîne reste celle du profil. Un
débruiteur s'applique de deux façons, sur `nemo audio normalize` comme sur
`nemo transcribe` :

- pour une commande, avec `--voice-enhancement rnnoise` ou
  `--voice-enhancement deep-filter` ;
- à chaque normalisation, une fois choisi par défaut avec
  `nemo config audio voice-enhancement set rnnoise|deep-filter`.
  `--voice-enhancement none` l'écarte alors pour une commande, et
  `voice-enhancement set none` le désactive.

Les mesures de [asr-benchmarks.md](asr-benchmarks.md) expliquent ce choix : à
pleine force, ces débruiteurs gênent Whisper sur la voix lointaine d'un cours
en salle ; en version douce, ils peuvent aider sur un audio de qualité moyenne,
rarement sur un audio médiocre. C'est à l'utilisateur d'en juger après écoute,
avant d'en faire un défaut.

RNNoise passe par le filtre `arnndn` de FFmpeg (FFmpeg 4.3 ou plus récent). Il
remplace la réduction de bruit `afftdn` du profil, au même endroit de la
chaîne. FFmpeg passe d'abord en 48 kHz, fréquence de travail de RNNoise, puis
`arnndn` débruite et le signal revient en 16 kHz mono. Les filtres de bande
et le limiteur du profil `speech` ou `lecture-room` s'appliquent ensuite ;
`minimal` n'ajoute que le débruitage. Les modèles RNNoise s'installent une
fois :

```bash
nemo deps voice-enhancement install rnnoise
nemo deps voice-enhancement list
nemo transcribe RESOURCE --enhance lecture-room --voice-enhancement rnnoise
```

Les six modèles du dépôt `richardpl/arnndn-models` sont épinglés à une
révision et à leur SHA-256. Ils sont rangés dans le magasin de ressources de
Nemo (`audio-models/rnnoise/<révision>/`), avec un `NOTICE.txt` qui indique
leur provenance (dépôt, commit, empreintes) et renvoie aux licences d'origine
(voir [dependencies.md](./dependencies.md)). Les réglages se changent dans la
configuration audio :

```bash
# modèle : std, sh, bd, cb, lq ou mp ; mélange : part du signal débruité, de 1 à 100
nemo config audio voice-enhancement rnnoise --model sh --mix-percent 50
```

Nemo est livré avec ces valeurs, réglages doux qui ont évité les défauts de la
pleine force dans les mesures.

DeepFilterNet3 passe par l'exécutable `deep-filter` (DeepFilterNet 0.5.6, qui
embarque son modèle), hors de FFmpeg, en trois étapes :

1. FFmpeg convertit l'original en WAV 48 kHz, fréquence de travail du modèle ;
2. `deep-filter -D -a <limite>` débruite ce fichier (`-D` compense le délai du
   modèle : la sortie reste alignée sur l'original) ;
3. FFmpeg ramène le signal au format de sortie et applique les filtres de bande
   et le limiteur du profil, sans `afftdn`.

La licence de DeepFilterNet et celle des poids qu'il embarque sont décrites dans
[dependencies.md](./dependencies.md).

Les fichiers intermédiaires sont écrits sous `.nemo/work/audio/` : un cours entier
en 48 kHz pèse plusieurs centaines de Mo. Ils sont retirés à la fin, que
l'opération réussisse ou échoue. `deep-filter` est une ressource du catalogue des
dépendances (`deep_filter`), rangée avec les débruiteurs et non avec les
outils : la release officielle est téléchargée avec un
SHA-256 épinglé par plateforme dans le magasin de ressources. Un `deep-filter`
déjà présent (variable `NEMO_DEEP_FILTER_BIN`, `~/.local/bin` ou `PATH`) est
utilisé s'il annonce au moins la version 0.5.6, mais il est présenté comme non
épinglé : seule la copie installée par Nemo est vérifiée, à chaque usage,
contre la version et le SHA-256 épinglés, et une copie qui ne correspond plus
est refusée comme altérée. Dans ce cas,
`nemo deps voice-enhancement install deep-filter --managed` installe la copie
épinglée, qui passe avant le `PATH` (pas avant `NEMO_DEEP_FILTER_BIN`). La
vérification se fait avant le lancement ; elle ne protège pas d'un
remplacement de l'exécutable entre cette vérification et son exécution.

```bash
nemo deps voice-enhancement install deep-filter
nemo transcribe RESOURCE --enhance lecture-room --voice-enhancement deep-filter
```

```bash
# réduction maximale du bruit, de 1 à 100 dB ; post-filtre de DeepFilterNet (--pf)
nemo config audio voice-enhancement deep-filter --attenuation-limit-db 6 --post-filter false
```

La limite d'atténuation mélange la sortie au signal d'origine : le bruit n'est
jamais réduit de plus de ce nombre de décibels. Sur le cours en salle mesuré,
l'écart au medium passe de 132 % sans limite à 80 % avec la limite de 6 dB,
réglage par défaut, qui évite les défauts de la pleine force. Le débruitage
a duré environ un sixième de la durée de l'audio sur la machine de mesure.

Le débruitage vocal ne se combine pas avec un préambule de bruit : ni RNNoise
ni DeepFilterNet3 n'en ont besoin. La commande refuse `--noise-sample-seconds`
avec un débruiteur ; quand celui-ci vient de la configuration, elle indique
d'ajouter `--voice-enhancement none`.

Le débruitage est vérifié avant toute normalisation. Pour RNNoise : filtre
`arnndn` présent dans FFmpeg, modèle installé et intact. Pour DeepFilterNet3 :
`deep-filter` trouvé, assez récent, et son empreinte relevée. Si l'un manque,
la commande s'arrête, sans job ni repli silencieux sur `afftdn`, et donne la
commande d'installation (`nemo deps voice-enhancement install …`). Un
débruiteur par défaut n'est donc jamais ignoré en silence.
La méthode, ses réglages et la version exacte de l'outil (révision et SHA-256
du modèle RNNoise, ou version et SHA-256 de `deep-filter`, avec la mention « non épinglé » pour un exécutable qui n'est pas la copie de Nemo) sont enregistrés
dans les options du run et dans `normalization.json`. Une
normalisation est donc réutilisée seulement avec le même débruiteur et les
mêmes réglages. Les normalisations sans débruiteur gardent leurs options
d'origine et restent réutilisables. `nemo doctor` signale toujours le
débruiteur par défaut, en erreur si ses ressources manquent ; les autres n'y
figurent qu'une fois installés. `nemo deps verify` renvoie vers la commande de
réinstallation quand un modèle ou l'exécutable est altéré.

## Qualité et récupération ASR

Le parseur Whisper conserve les segments dont le texte et les timestamps sont
cohérents. Les segments localement invalides (timestamp absent/invalide, durée
nulle ou négative, ordre chronologique invalide, texte absent/non textuel ou
caractère de contrôle interdit) sont placés dans les diagnostics avec leur texte
d'origine lorsqu'il est disponible, sans bloquer les segments voisins. Les
segments au-delà de 250 000 sont signalés et ne sont pas adoptés.

Nemo applique ensuite un nettoyage déterministe et versionné
(`decoding-artifacts-v2`), consigné avec ses seuils dans les options du run et,
avec son bilan, dans `transcript.json` (`transcript_cleanup`). Aucun détecteur
ne repose sur une liste de mots ou de phrases : chacun compare le texte à
lui-même, au prompt réellement reçu par le modèle ou à l'écriture de la langue.

Les défauts certains sont traités d'office :

- une même phrase dans des segments consécutifs, au moins cinq fois, ou trois
  fois dès quatre mots : la première occurrence reste, les copies suivantes
  sont retirées (`repeated_segment_sequence`) ;
- une courte séquence de deux à cinq mots répétée au moins cinq fois d'affilée
  dans un même segment, ou un mot seul répété au moins six fois
  (« SGBD, SGBD, … ») : la séquence est ramenée à une occurrence ; le reste du
  segment et son horodatage restent (`repeated_phrase_in_segment`). Un mot seul
  doit contenir une lettre : une suite de chiffres dictée reste.

Les défauts probables quittent le transcript mais attendent une décision :

- un segment qui recopie le prompt du cours au lieu de transcrire l'audio
  (`prompt_echo`) : au moins trois mots, et la moitié de ses mots, appartiennent
  à une suite d'au moins trois mots consécutifs du prompt. Une phrase qui cite
  seulement un terme ou un groupe court du prompt reste. Seul le prompt que le
  modèle a réellement reçu compte, et seulement là où il l'a reçu : les
  30 premières secondes de parole quand il ne vaut que pour la première fenêtre
  (faster-whisper sans contexte), toute la transcription quand le contexte est
  conservé, jamais quand le prompt n'est pas transmis (whisper.cpp sans
  contexte, moteur distant) ;
- un segment écrit pour l'essentiel hors de l'alphabet latin alors que la
  langue de la transcription s'écrit en alphabet latin (`unexpected_script`) :
  au moins deux lettres étrangères, et plus que de lettres latines. Le modèle
  part alors en chinois ou en cyrillique sur un passage qu'il n'entend pas. Les
  lettres grecques et mathématiques de notation (σ, π, ℝ) ne comptent pas, un
  mot étranger isolé dans une phrase française reste, et une écriture présente
  dans le lexique ou le prompt du cours est attendue.

Deux garde-fous bornent ces retraits. Quand plus de trois défauts probables
couvrent plus de 20 % de la parole transcrite, aucun n'est retiré : ils restent
dans le transcript, signalés, sous le diagnostic global `cleanup_suspended`.
Quand la moitié au moins des lettres de la transcription sont hors de
l'alphabet de la langue retenue, c'est la langue qui paraît mal choisie ou mal
détectée : aucun segment n'est retiré pour son écriture, et le diagnostic
global `suspect_detected_language` donne la commande qui fixe la langue du
cours.

Tout texte retiré rejoint la quarantaine avec son objet source. Une copie ou la
partie retirée d'une boucle arrive avec la décision `discard` ; un défaut
probable arrive avec `"decision": null` et la proposition du détecteur
(`proposal`). `nemo transcript reconcile` confirme les retraits décidés,
réintègre à sa place ce que l'utilisateur passe à `reintegrate`, corrigé au
besoin, et laisse en attente ce qui n'a pas de décision. Une boucle est le seul
cas où Nemo réécrit le texte d'un segment conservé ; le texte retiré reste en
quarantaine et `whisper-output.json` reste immuable.
Nemo vérifie aussi les bornes temporelles par rapport à la durée du WAV
normalisé : un dépassement de fin d'au plus 1 ms est ramené à la durée exacte
comme correction d'arrondi déterministe et consigné dans `automatic_repairs` ;
un dépassement plus important, ou un début situé après la fin de l'audio, est
isolé en quarantaine sans troncature automatique.

Chaque diagnostic porte un code stable, repris dans le JSON du résultat, le
transcript et la quarantaine :

| Code | Cause | Sort du texte |
|---|---|---|
| `missing_segment_text` | texte absent | isolé en quarantaine |
| `invalid_segment_text_type` | champ texte qui n'est pas une chaîne | isolé en quarantaine |
| `empty_segment_text` | texte vide après suppression des espaces | isolé en quarantaine |
| `invalid_segment_text` | caractère de contrôle interdit | isolé en quarantaine |
| `invalid_segment_offsets` | horodatage absent ou invalide | isolé en quarantaine |
| `invalid_segment_duration` | fin qui ne suit pas le début | isolé en quarantaine |
| `out_of_order_segment` | début antérieur au segment précédent | isolé en quarantaine |
| `segment_starts_after_audio_end` | début après la fin de l'audio | isolé en quarantaine |
| `timestamp_out_of_audio_range` | fin au-delà de l'audio de plus de 1 ms | isolé en quarantaine |
| `empty_after_audio_bound_repair` | plus de durée positive après bornage | isolé en quarantaine |
| `segment_limit_exceeded` | segments au-delà de 250 000 | non chargés ; JSON brut conservé |
| `truncated_final_segment_discarded` | JSON tronqué au milieu d'un segment (récupération) | dernier objet incomplet abandonné |
| `truncated_json_containers_closed` | JSON tronqué après des segments complets (récupération) | rien n'est perdu ; fermetures ajoutées |
| `invalid_detected_language` | code de langue invalide | diagnostic global ; langue indéterminée |
| `unicode_repaired` | séquences Unicode invalides remplacées par U+FFFD | diagnostic global |
| `repeated_segment_sequence` | copie consécutive d'un segment | retirée, décision `discard` |
| `repeated_phrase_in_segment` | séquence répétée en boucle | répétitions retirées, décision `discard` |
| `prompt_echo` | écho probable du prompt | retiré, en attente de décision |
| `unexpected_script` | écriture étrangère à la langue | retiré, en attente de décision |
| `cleanup_suspended` | défauts probables au-delà de la limite | diagnostic global ; rien n'est retiré |
| `suspect_detected_language` | langue probablement mal détectée | diagnostic global ; rien n'est retiré pour l'écriture |

Le fichier `whisper-output.json` reste la sortie brute du moteur. Le fichier
`transcript.json` contient uniquement les segments structurellement exploitables
et les métadonnées de validation. Quand des anomalies localisées sont présentes,
`transcript-quarantine.json` est créé séparément : chaque entrée porte son index
source, l'objet brut d'origine lorsqu'il est encore lisible (sinon `null`, jamais
reconstruit à partir d'un diagnostic), tous les motifs associés, son statut et un
emplacement réservé à la correction. Les anomalies globales restent dans
`global_issues`. Les identifiants, objets d'origine et diagnostics sont en lecture
seule ; seules les corrections, décisions et suppressions d'entrées sont
éditables. Le chemin de quarantaine est référencé
depuis `transcript.json` et dans le résultat CLI. Un fichier de quarantaine n'est
pas créé lorsqu'aucun segment n'a été isolé. Les corrections automatiques
appliquées par Nemo sont conservées dans le transcript, le run et le résumé CLI.
`nemo transcript edit` prépare un document de travail persistant et peut l'ouvrir
dans l'éditeur choisi. `nemo transcript path` affiche son chemin absolu sans
lancer d'éditeur. Les documents peuvent être modifiés dans Nano, Vim, Emacs,
VS Code, Zed, Sublime Text, Notepad/Notepad++ ou tout autre éditeur externe ;
Nemo ne dépend d'aucun éditeur particulier. `NEMO_EDITOR` est prioritaire sur
`VISUAL` et `EDITOR`, puis l'application système associée est utilisée si
aucun exécutable explicite n'est configuré.

L'enregistrement ou la fermeture d'un éditeur ne valide rien.
`nemo transcript validate` relit le fichier sur disque, vérifie son identité
(job, run, matériel, hash source et révision parente), puis applique les
invariants : intervalles positifs, débuts chronologiques, fin dans la durée
audio connue, texte non vide, caractères de contrôle et confiance finie entre
0 et 1. Les chevauchements restent permis. Une liste vide est une décision
utilisateur valide. Seule cette validation crée une nouvelle révision
approuvée, sans modifier le JSON brut ni les révisions précédentes.

La quarantaine dispose d'un document éditable indépendant (`edit --quarantine`).
`nemo transcript reconcile` revalide chaque correction, réintègre uniquement
les blocs valides et conserve les autres avec leurs erreurs. Les identifiants et
métadonnées sources sont vérifiés contre le sidecar canonique. Un journal permet
de terminer les remplacements atomiques si la réconciliation est interrompue.
Elle ne crée pas de révision approuvée ; la validation explicite du document
principal reste nécessaire. L'utilisateur peut aussi approuver le principal
avec des exclusions sans traiter les blocs restants. Les brouillons obsolètes
sont refusés et les accès concurrents aux révisions sont sérialisés. Les
documents édités sont limités à 64 Mio. Voir
[Révisions de transcription](./transcription-revisions.md) pour les contrats
détaillés.

Les adaptateurs `whisper-cli` et faster-whisper ne suppriment plus leur fichier
brut lorsqu'une exécution, une lecture ou une validation échoue. Ils préservent
l'artefact qu'ils ont effectivement écrit ; la politique d'inspection et de
récupération appartient à `nemo-app`, indépendamment du moteur choisi.

Après un échec ASR, `nemo-app` inspecte automatiquement le chemin de sortie prévu.
Si un fichier régulier non vide existe, Nemo tente de le parser et, si nécessaire,
de récupérer un préfixe JSON sûr. Une récupération réussie crée un nouveau
job/run `nemo-asr-recovery` sans nouvelle inférence. Le job échoué, son run et le
JSON brut restent conservés. Si l'inspection échoue, Nemo garde le fichier et
signale que la commande explicite `nemo transcript recover JOB_REF` peut être
retentée après inspection.

Pour un JSON tronqué dans le tableau `transcription`, Nemo ne fabrique jamais le
contenu d'un segment. Il remonte jusqu'au dernier objet de segment complet et
individuellement analysable, abandonne le bloc terminal incomplet ainsi que son
suffixe, puis ajoute uniquement les fermetures de conteneurs prescrites par le
schéma (`]}` lorsque le tableau et l'objet racine sont ouverts, ou `}` lorsque
le tableau est déjà fermé). Si aucun objet complet n'existe, si la structure
contient une fermeture incohérente ou si un suffixe inattendu empêche de garantir
le préfixe, la récupération est refusée et le JSON brut reste disponible.

Le rapport de récupération expose le nombre de segments retenus, l'index du bloc
terminal écarté lorsqu'il avait commencé, la dernière position représentée et
l'union des intervalles temporels couverts par les segments. Le pourcentage est
une mesure de couverture temporelle des segments, pas une estimation de la
proportion de parole reconnue ni de l'exactitude linguistique. Les segments aux
timestamps ou textes localement incohérents restent signalés dans les diagnostics.

Le protocole JSONL du worker faster-whisper valide également les événements de
progression. Si un événement `segment_processed` annonce une position audio
supérieure à la durée déclarée au-delà de la tolérance du protocole, le validateur
`nemo-asr` émet un avertissement non bloquant : cette mesure et son pourcentage
sont ignorés et la transcription continue. Seules une erreur de séquence, de
corrélation, de structure ou d'événement terminal arrête le worker. Cet
avertissement concerne les métadonnées de progression ; il ne prouve pas que les
segments déjà produits sont incorrects. Après un échec du worker, la couche
applicative inspecte le fichier de résultat attendu : elle récupère ce qui est
réellement présent et structurellement exploitable. Si le worker n'a pas encore
écrit de fichier, aucun segment ne peut être reconstitué et une nouvelle
transcription complète est nécessaire. Cette inspection ne crée aucun checkpoint
et ne reprend pas l'inférence à l'intérieur du moteur.

```bash
# Après un échec non récupéré automatiquement, inspecter/reprendre le JSON brut
nemo transcript recover JOB_REF

# Ouvrir ensuite le brouillon récupéré pour révision
nemo transcript edit RESOURCE
```

`jobs retry` ne relance pas une transcription (il le dit et nomme `nemo transcribe
<ressource> --recompute`) ; `transcript recover` réutilise uniquement les
artefacts déjà écrits, et accepte un job échoué, interrompu ou annulé. Un job
resté « en cours » après un arrêt brutal (`kill -9`, coupure de courant) s'annule
d'abord (`nemo jobs cancel`) : un job de transcription, de normalisation ou
d'extraction n'est jamais réconcilié automatiquement, contrairement aux captures
audio.

`nemo jobs cancel` sur un job de normalisation ou de transcription qui tourne
dans un autre terminal l'arrête en cours de route : FFmpeg et Whisper sont
terminés, la transcription distante s'arrête après le morceau en cours d'envoi
(conservé) sans en demander d'autre, aucun résultat partiel n'est enregistré, et
les morceaux déjà reçus d'une transcription distante restent utilisables à la
reprise.
