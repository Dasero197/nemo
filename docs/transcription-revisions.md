# Révisions de transcription

Ce guide décrit le contrat de `nemo transcript edit`, les règles appliquées par
l'application et la manière de récupérer un passage mis en quarantaine. Le
transcript brut Whisper reste une preuve immuable ; une correction humaine
produit une nouvelle révision approuvée.

## Ouvrir un brouillon

```bash
# Éditer la transcription la plus récente de la ressource
nemo transcript edit <RESOURCE>

# Compatibilité : cibler explicitement un job et un run
nemo transcript edit <JOB_REF> <RUN_REF>

# Choisir un exécutable d'éditeur
nemo transcript edit <RESOURCE> --editor /usr/bin/nano
```

Nemo utilise `VISUAL`, puis `EDITOR`, si `--editor` n'est pas fourni. La
commande requiert un terminal interactif. Le document temporaire est créé avec
des permissions privées sous Unix, puis supprimé après l'édition. Le chemin de
l'éditeur est exécuté sans shell ; `VISUAL` et `EDITOR` sont découpés en
exécutable et arguments séparés par des espaces.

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

À l'enregistrement, Nemo :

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
est préservé lorsqu'il était une chaîne. Les segments répétés sont signalés,
mais jamais supprimés automatiquement. Une sortie JSON globale illisible ou
tronquée ne peut pas être reconstruite automatiquement : le JSON brut reste
disponible pour inspection.

Après récupération, écoute le passage et ajoute manuellement les blocs dont le
texte et les positions temporelles peuvent être confirmés. N'invente pas un
horodatage pour un segment dont la position n'est pas connue.
