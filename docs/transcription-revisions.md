# Révisions de transcription

Ce guide décrit le cycle de travail des transcriptions, les documents modifiables,
la validation explicite et la réconciliation de la quarantaine. Le principe est
commun à tous les moteurs ASR : **enregistrer ou fermer un éditeur ne valide
jamais un transcript**. Seule la commande `nemo transcript validate` crée une
nouvelle révision approuvée. Le transcript brut du moteur et les révisions
précédentes restent immuables.

## Cycle édition / validation

Nemo conserve un document de travail JSON sous `.nemo/transcript-workspaces/`
dans le vault. Ce fichier persiste entre les commandes ; il n'est plus un
temporaire supprimé à la fermeture de l'éditeur. La fermeture de Nano, VS Code,
Zed ou de tout autre éditeur ne déclenche aucune validation.

```bash
# Préparer et ouvrir le document principal
nemo transcript edit <RESOURCE>

# Obtenir son chemin absolu sans lancer d'éditeur
nemo transcript path <RESOURCE>

# Valider explicitement le document après édition
nemo transcript validate <RESOURCE>
```

`edit` ouvre l'éditeur configuré lorsqu'il en existe un. Sinon, dans un terminal
interactif, Nemo demande au système d'ouvrir le fichier avec l'application
associée ; en mode non interactif, il affiche simplement le chemin. `path`
prépare le document s'il n'existe pas, puis affiche son chemin absolu.

La validation relit le fichier sur disque, vérifie son format, ses métadonnées
de provenance, le job/run, l'empreinte du transcript source et la révision
parente. Elle applique ensuite les invariants métier de la transcription. Un
document obsolète, déplacé vers un autre run ou mal formé est refusé. Une
validation réussie crée une nouvelle révision immuable. Elle ne réécrit ni le
JSON brut ASR ni les révisions précédentes.

## Choix de l'éditeur et compatibilité multiplateforme

Nemo n'impose pas Nano et n'exige pas une interface terminal. L'éditeur peut
être choisi avec cette priorité : option `--editor`, variable `NEMO_EDITOR`,
variable `VISUAL`, variable `EDITOR`, puis application système associée.

```bash
# Linux / macOS : éditeurs qui attendent la fermeture du document
export NEMO_EDITOR='code --wait'
export NEMO_EDITOR='zed --wait'
export NEMO_EDITOR='nano'

nemo transcript edit <RESOURCE>

# Éditeur et arguments explicites
nemo transcript edit <RESOURCE> --editor code --editor-arg=--wait

# Ouvrir la quarantaine dans le même éditeur
nemo transcript edit <RESOURCE> --quarantine
```

Exemples Windows PowerShell :

```powershell
$env:NEMO_EDITOR = '"C:\Users\Public\Programs\Microsoft VS Code\Code.exe" --wait'
nemo transcript edit <RESOURCE>

# Avec le Bloc-notes Windows
nemo transcript edit <RESOURCE> --editor notepad.exe
```

Exemples macOS :

```bash
export NEMO_EDITOR='code --wait'
# L'application TextEdit peut également être lancée via l'association système
nemo transcript edit <RESOURCE>
```

Exemples d'éditeurs utilisables lorsqu'ils sont installés :

- **Linux** : Nano, Vim, Neovim, Emacs, VS Code (`code --wait`), VSCodium,
  Zed (`zed --wait`), Sublime Text (`subl --wait`), Kate, Gedit et tout éditeur
  exécutable disponible dans le `PATH`.
- **Windows** : Bloc-notes (`notepad.exe`), Notepad++ (`notepad++.exe`),
  VS Code, VSCodium, Zed, Sublime Text, Vim/Neovim et les exécutables accessibles
  dans le `PATH` ou via un chemin complet.
- **macOS** : TextEdit via l'application système, VS Code, VSCodium, Zed,
  Sublime Text, Vim/Neovim, Emacs et les exécutables accessibles dans le `PATH`.

Sans éditeur explicite, Nemo peut ouvrir le document avec l'application associée
au type JSON : `xdg-open` sous Linux, `open` / Launch Services sous macOS et
l'association Windows via l'Explorateur. Cette ouverture par association est un
confort ; elle ne signifie pas que le processus éditeur reste attaché au terminal.
Pour les éditeurs graphiques qui rendent immédiatement la main, configure leur
option d'attente lorsqu'elle existe (`--wait` pour VS Code, Zed ou Sublime Text).
La validation demeure toujours séparée, même si l'éditeur ferme ou détache son
processus.

`NEMO_EDITOR`, `VISUAL` et `EDITOR` sont analysées en arguments, sans exécuter
une commande via un shell. Les chemins contenant des espaces doivent être
protégés par des guillemets. Pour les éditeurs graphiques qui rendent la main
avant la fin de l'édition, configure leur option d'attente (`--wait` lorsqu'elle
est disponible) ; dans tous les cas la validation reste une commande séparée.
Entre guillemets doubles, seul `\"` est un échappement : les autres antislashs
restent tels quels, si bien qu'un chemin Windows ou réseau
(`"\\serveur\partage\editeur.exe"`) s'écrit sans les doubler.

Nemo cherche l'éditeur dans le `PATH` avant de le lancer, avec les suffixes de
`PATHEXT` sous Windows : `code` y trouve `code.cmd`. Un éditeur introuvable
donne une erreur qui nomme `NEMO_EDITOR`, `VISUAL` et `EDITOR`.

`--editor` accepte le chemin de l'exécutable, tandis que chaque
`--editor-arg` ajoute un argument. L'option peut être répétée. Exemple Windows
avec un chemin contenant des espaces :

```powershell
nemo transcript edit <RESOURCE> `
  --editor 'C:\Program Files\Microsoft VS Code\Code.exe' `
  --editor-arg=--wait
```

Les commandes d'éditeur ne sont jamais exécutées par un shell. Les variables
`NEMO_EDITOR`, `VISUAL` et `EDITOR` sont découpées en exécutable et arguments ;
protège les chemins contenant des espaces avec des guillemets. Les éditeurs
qui n'offrent pas de mode d'attente peuvent être ouverts par association système
ou lancés directement ; dans ces cas, Nemo ne déduit jamais que l'édition est
terminée et la commande de validation reste une action distincte.

## Document principal de travail

```bash
# Éditer la transcription la plus récente de la ressource
nemo transcript edit <RESOURCE>

# Compatibilité : cibler explicitement un job et un run
nemo transcript edit <JOB_REF> <RUN_REF>

# Choisir un exécutable d'éditeur
nemo transcript edit <RESOURCE> --editor /usr/bin/nano
```

Le document de travail est persistant dans le vault. L'éditeur est lancé sans
shell ; aucun enregistrement ni aucune fermeture ne déclenche la validation.

Le document transmis à l'éditeur est un objet JSON contenant :

| Champ | Rôle | Modification |
|---|---|---|
| `instructions` | Rappel des opérations admises | Informatif |
| `audio_duration_ms` | Durée connue de l'audio source, en millisecondes | Lecture seule |
| `segments` | Liste complète proposée pour la prochaine révision | Oui |
| `diagnostics` | Anomalies provenant du parseur Whisper ou d'une récupération | Lecture seule |

Chaque objet de `segments` possède exactement les champs suivants. Les propriétés
inconnues sont refusées pour qu'une faute de frappe ne soit pas silencieusement
ignorée.

| Champ | Type | Rôle |
|---|---|---|
| `start_ms` | entier non signé | Début du segment dans la timeline de l'audio source |
| `end_ms` | entier non signé | Fin du segment dans la timeline de l'audio source |
| `text` | chaîne | Texte retenu pour le segment |
| `speaker_label` | chaîne ou `null` | Libellé facultatif de l'intervenant |
| `confidence` | nombre ou `null` | Confiance facultative, entre 0 et 1 |

Exemple de document édité (seul le tableau `segments` est utilisé pour créer la
révision) :

```json
{
  "audio_duration_ms": 12000,
  "segments": [
    {
      "start_ms": 250,
      "end_ms": 1800,
      "text": "La réplication conserve plusieurs copies des données.",
      "speaker_label": "Professeur",
      "confidence": 0.94
    },
    {
      "start_ms": 1900,
      "end_ms": 2600,
      "text": "C'est différent de la fragmentation.",
      "speaker_label": null,
      "confidence": null
    }
  ],
  "diagnostics": []
}
```

Le document peut aussi être remplacé par un tableau JSON de segments. Les
`diagnostics` ne sont jamais utilisés comme entrée d'édition : pour récupérer un
passage mis en quarantaine, copie son texte dans un nouvel objet de `segments`,
puis renseigne des horodatages vérifiés en écoutant l'audio. Nemo ne déduit pas
une position à partir d'un timestamp invalide.

## Opérations autorisées

La liste `segments` est le contenu intégral proposé pour la prochaine révision.
Tu peux donc :

- **Corriger** le texte, le début, la fin, l'intervenant ou la confiance d'un bloc.
- **Supprimer** un bloc en retirant l'objet de la liste ou en vidant son champ
  `text` (espaces seuls compris). Un texte vide est interprété comme une demande
  de suppression et n'est jamais persisté comme segment.
- **Ajouter** un bloc en ajoutant un nouvel objet avec ses cinq champs.
- **Fusionner** plusieurs blocs en les remplaçant par un seul bloc dont les
  bornes couvrent l'extrait voulu et dont le texte rassemble les passages gardés.
- **Diviser** un bloc en le remplaçant par plusieurs blocs dont les textes et les
  intervalles correspondent aux portions audio.
- **Réordonner** les objets dans l'ordre chronologique des débuts. Le validateur
  ne trie pas silencieusement la liste : un ordre final incohérent est refusé.

Les chevauchements sont permis, par exemple lorsque deux personnes parlent en
même temps. Les débuts doivent toutefois rester dans l'ordre chronologique.

## Règles de validation

Nemo valide toute la liste avant d'écrire une révision. Si une règle échoue,
aucune nouvelle révision n'est créée et les versions précédentes restent
inchangées.

1. Au maximum **250 000 segments** peuvent être soumis.
2. Chaque segment conservé doit respecter `start_ms < end_ms` : les intervalles
   nuls ou inversés sont refusés.
3. Les `start_ms` doivent être croissants ou égaux d'un segment au suivant.
   Les intervalles peuvent se chevaucher ; c'est l'ordre de début qui est contrôlé.
4. Le texte doit être non vide après suppression des espaces. Un texte vide est
   une suppression explicite.
5. Le texte ne doit pas contenir de caractères de contrôle non blancs ; les
   retours à la ligne et tabulations du texte restent autorisés. Le libellé
   `speaker_label` ne doit contenir aucun caractère de contrôle.
6. `confidence`, lorsqu'elle est renseignée, doit être finie et comprise entre
   `0` et `1` inclus. Utiliser `null` lorsque la confiance est inconnue.
7. Lorsque `audio_duration_ms` est disponible, aucun `end_ms` ne peut dépasser
   la durée de l'audio source. Une fin exactement égale à la durée est valide.
8. Le document JSON renvoyé par l'éditeur est limité à **64 Mio**, doit être un
   fichier régulier et ne peut pas être un lien symbolique.

Une liste vide est autorisée : elle signifie que l'utilisateur a choisi de ne
conserver aucun segment. Elle produit une révision approuvée avec zéro segment.

Les mêmes invariants canoniques sont appliqués aux sorties ASR exploitables, aux
brouillons édités et aux révisions relues depuis le disque. Les segments bruts
malformés sont isolés avant cette validation et enregistrés dans `diagnostics` ;
ils ne sont pas injectés tels quels dans les révisions approuvées. Les diagnostics
globaux utilisent `source_segment_index: 0` ; les textes de diagnostic provenant
d'un segment sont limités à 2 000 caractères.

## Persistance, historique et recherche

Lors de la validation explicite, Nemo :

1. Recharge le run, le transcript source et la dernière révision.
2. Vérifie l'identité du run, l'empreinte SHA-256 du transcript, le matériel, la
durée audio et l'identifiant de la révision parente. Un brouillon obsolète est
refusé.
3. Verrouille le dossier de révisions pendant la sauvegarde afin que deux
éditeurs ne créent pas deux révisions concurrentes partageant le même parent.
4. Valide les segments puis écrit un nouveau fichier
`revisions/revision-<uuid-v7>.json` sans écraser le JSON Whisper ni les anciennes
révisions.
5. Met à jour l'entrée FTS du run pour refléter la dernière révision approuvée.
   Une révision vide retire donc les anciens termes de transcription de l'index.

Les artefacts bruts, les transcripts et les révisions sont limités à **64 Mio**
à la lecture et à l'écriture ; le document JSON retourné par l'éditeur est soumis
à la même limite. La préparation du contexte Digest applique une limite plus
stricte de **32 Mio** au transcript source. Les révisions sont immuables et chaînées par
`parent_revision_id`. Le JSON brut
Whisper et les diagnostics de la source restent consultables même après une
correction, une suppression ou une récupération manuelle.

Une correction approuvée est celle utilisée par les fonctions qui consomment les
transcriptions approuvées. La suppression de segments dans une révision ne
supprime pas leur texte du JSON brut ; elle signifie uniquement que l'utilisateur
ne souhaite pas les conserver dans la version approuvée.

## Éditer et réconcilier la quarantaine

Lorsqu'un fichier `transcript-quarantine.json` existe, il peut être ouvert comme
un document de travail indépendant :

```bash
nemo transcript path <RESOURCE> --quarantine
nemo transcript edit <RESOURCE> --quarantine
```

Chaque entrée contient le bloc source, ses diagnostics et un objet `correction`
modifiable (`start_ms`, `end_ms`, `text`, `speaker_label`, `confidence`). Les
champs d'identité, l'objet `original` et les motifs `issues` restent en lecture
seule, comme `repetition` et `proposal` : Nemo les compare au sidecar canonique.
Seules les valeurs de `correction`, la décision ou la suppression d'une entrée
peuvent être modifiées. Le document est en version 2 (`schema_version`) ;
`decision` y prend trois valeurs :

- `"reintegrate"` : la correction rejoint le document principal à sa place ;
- `"discard"` : le segment est retiré pour de bon ;
- `null` : en attente de décision ; l'entrée reste en quarantaine.

Supprimer une entrée du tableau `entries` revient à la décision `discard`, et
ces décisions sont conservées dans l'historique `resolved_entries`. Dans un
document de version 1, produit par une version antérieure de Nemo, `null`
garde son ancien sens et réintègre la correction. Nemo ne considère pas la
sauvegarde de ce JSON comme une réconciliation.

Un segment isolé pour une anomalie de structure arrive avec `"reintegrate"` :
il suffit de corriger son texte ou ses horodatages. Le nettoyage automatique
prérenseigne ses propres retraits :

- une copie d'un segment (`repeated_segment_sequence`) arrive avec `"discard"` ;
- la partie retirée d'une boucle (`repeated_phrase_in_segment`) a sa propre
  entrée, `source-segment-<n>-repetition-<k>` : le champ `repetition` donne sa
  position dans le texte brut du segment, `correction.text` le texte retiré, et
  la décision vaut `"discard"`. La passer à `"reintegrate"` remet ce texte en
  bloc distinct juste après le segment conservé, avec le même horodatage ;
- un défaut probable (`prompt_echo`, `unexpected_script`) arrive avec
  `"decision": null` et la proposition du détecteur dans `proposal` : rien
  n'est retiré pour de bon tant que l'utilisateur n'a pas choisi.

Après l'édition, demander explicitement :

```bash
nemo transcript reconcile <RESOURCE>
```

Nemo revalide chaque correction indépendamment. Les entrées valides sont
réintégrées au document principal dans l'ordre temporel ; les entrées encore
invalides restent dans la quarantaine avec `validation_issues`, et les entrées
sans décision y restent en attente. Les décisions de réintégration et de
suppression sont conservées dans `resolved_entries`. Cette commande ne crée pas
de révision approuvée. Il faut ensuite examiner le document principal et lancer
`nemo transcript validate <RESOURCE>`. La réconciliation peut être répétée tant
qu'il reste des entrées à corriger ou à décider.

L'utilisateur peut aussi valider le transcript principal sans traiter la
quarantaine : les segments exclus restent exclus de la révision approuvée, et
les artefacts source restent disponibles. Quand des retraits automatiques
attendent encore une décision, `validate` le signale et demande confirmation
(`--yes` hors terminal) avant de les laisser de côté.

## Récupérer une sortie Whisper échouée

Quand Whisper a écrit `whisper-output.json` mais qu'un segment localement invalide
a fait échouer l'adoption initiale, la récupération peut repartir de ce JSON
sans exécuter une nouvelle inférence :

```bash
nemo transcript recover <JOB_REF>
nemo transcript edit <RESOURCE>
```

La récupération exige que le JSON brut, le manifeste de normalisation et le WAV
normalisé existent toujours et que leurs empreintes soient vérifiables. Elle crée
un nouveau job/run `nemo-asr-recovery`; elle ne modifie pas le job échoué.

Les segments ayant des offsets absents, une durée nulle ou négative, un ordre
invalide, un texte absent/non textuel ou un caractère de contrôle interdit sont
isolés dans les diagnostics lorsque les voisins restent exploitables. Leur texte
est préservé lorsqu'il était une chaîne. Le nettoyage automatique est celui
d'une transcription, avec le prompt et sa transmission consignés par le run source :
copies retirées, boucles raccourcies, défauts probables en attente de décision,
tout texte retiré restant en quarantaine (voir
[transcription-quality-pipeline.md](transcription-quality-pipeline.md)). Si le
JSON est tronqué dans le tableau
`transcription`, Nemo peut récupérer les objets de segments complets situés avant
la coupure. Le dernier objet incomplet est entièrement abandonné ; Nemo n'invente
ni champ ni texte pour le fermer. Il ajoute seulement les fermetures `]}` requises
par le schéma, ou `}` si le tableau était déjà complet. Aucun préfixe n'est adopté
si aucun objet complet n'a été trouvé ou si la structure est ambiguë.

La récupération automatique après échec suit les mêmes règles et peut être
retentée explicitement avec `nemo transcript recover <JOB_REF>`. Son rapport
indique la dernière position audio représentée et la couverture temporelle
cumulée des intervalles conservés. Cette couverture n'est pas une mesure du taux
de parole reconnue. Après récupération, écoute le passage et ajoute manuellement
les blocs dont le texte et les positions temporelles peuvent être confirmés.
N'invente pas un horodatage pour un segment dont la position n'est pas connue.


## Reprise d'une réconciliation interrompue

La réconciliation prépare d'abord un journal versionné dans l'espace de travail,
puis remplace atomiquement le brouillon principal et les documents de quarantaine.
Si Nemo s'interrompt entre ces remplacements, la prochaine commande qui ouvre ou
expose les documents de ce run rejoue le journal et termine la mise à jour. Le
journal n'approuve jamais la transcription et ne remplace pas `nemo transcript
validate`.
