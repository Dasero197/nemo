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
nemo course transcription-profile-set --language fr \
  --prompt "Cours de bases de données distribuées" \
  --lexicon ~/.config/nemo/lexicons/bases-distribuees.txt

# Cibler explicitement un autre cours
nemo course transcription-profile-set COURSE --language en

# Effacer uniquement le prompt du cours courant
nemo course transcription-profile-set --clear-prompt

# Réinitialiser le profil complet du cours courant
nemo course transcription-profile-reset
```

La référence de cours est facultative pour `transcription-profile-set` et
`transcription-profile-reset`. Sans référence, Nemo utilise d'abord le cours du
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
- `speech` : amélioration équilibrée et profil par défaut ;
- `lecture-room` : réduction du bruit et contrôle dynamique plus poussés pour
  une salle difficile.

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

## Qualité et récupération ASR

Le parseur Whisper conserve les segments dont le texte et les timestamps sont
cohérents. Les segments localement invalides (timestamp absent/invalide, durée
nulle ou négative, ordre chronologique invalide, texte absent/non textuel ou
caractère de contrôle interdit) sont placés dans les diagnostics avec leur texte
d'origine lorsqu'il est disponible, sans bloquer les segments voisins. Les
segments au-delà de 250 000 sont signalés et ne sont pas adoptés. Les séquences
de phrases répétées sont signalées mais ne sont pas supprimées automatiquement.

Le fichier `whisper-output.json` reste la sortie brute de l'engine. Le fichier
`transcript.json` contient les segments exploitables et les diagnostics.
`nemo transcript edit` permet de corriger le texte, les timestamps, les
intervenants et la confiance, d'ajouter ou de supprimer des blocs (objet omis ou
texte vide), de fusionner, diviser et réordonner les segments. Nemo exige des
intervalles positifs, un ordre croissant des débuts, une fin dans la durée de
l'audio source lorsqu'elle est connue, un texte non vide pour chaque bloc
conservé, l'absence de caractères de contrôle non blancs dans le texte,
l'absence de tout caractère de contrôle dans le libellé d'intervenant et une
confiance finie comprise entre 0 et 1. Les chevauchements restent possibles. Une liste vide est
une décision utilisateur valide. La validation crée une nouvelle révision
approuvée, sans modifier le JSON brut ni les révisions précédentes. Les accès
concurrents à la même révision sont sérialisés et un brouillon obsolète est
refusé. Les JSON bruts, les révisions et les retours éditeur sont limités à
64 Mio ; Digest utilise une limite spécifique de 32 Mio pour un transcript
source inclus dans son paquet de contexte. Voir
[Révisions de transcription](./transcription-revisions.md) pour
le contrat complet.

Un JSON globalement illisible, tronqué ou sans tableau `transcription` ne peut
pas être reconstruit automatiquement ; le JSON brut reste disponible pour
inspection. Les anomalies localisées au niveau des segments sont, elles,
récupérées sans relancer l'inférence, tant que le JSON brut, le manifeste de
normalisation et le WAV associé sont présents et vérifiables :

```bash
# Crée un nouveau job à partir du JSON brut d'un job échoué
nemo transcript recover JOB_REF

# Ouvre ensuite la transcription récupérée dans l'éditeur configuré
nemo transcript edit RESOURCE
```

La récupération crée un nouveau job/run `nemo-asr-recovery`, conserve le job
historique et le JSON Whisper original, puis écrit un brouillon avec les segments
valides et les diagnostics. Les segments invalides restent disponibles dans
`diagnostics` pour être replacés ou supprimés par l'utilisateur. Une sortie JSON
complètement illisible ou tronquée ne peut pas être récupérée automatiquement :
le JSON brut reste conservé pour inspection. `jobs retry` reste une relance du
traitement, pas une récupération de la sortie brute.
