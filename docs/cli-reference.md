# Référence complète de la CLI Nemo

> Référence statique générée à partir des sorties Clap (`nemo <commande> --help`). Les commandes, arguments, options, valeurs possibles et defaults proviennent du binaire construit dans ce dépôt. Certains defaults affichés par Clap sont lus dans `config/defaults.json` par le crate `nemo-config` au démarrage. Pour une version installée différente, `nemo --help` et `nemo <commande> --help` sont la source de vérité. La configuration centrale et ses priorités sont décrites dans [defaults-configuration.md](./defaults-configuration.md).

## Options globales

- `--vault <VAULT>` (ou `NEMO_VAULT`) sélectionne le vault.
- `--json` écrit une enveloppe `PresentationModel` sur `stdout` (`title`, `badge`, `sections` et, lorsqu'elle existe, `data`). `data` est le contrat pour les scripts : ses champs ne changent pas sans mention dans le CHANGELOG ; `title`, `badge` et `sections` décrivent l'affichage et peuvent changer. Les événements de progression des commandes longues restent sur `stderr`.
- Toutes les sorties Nemo, y compris l'aide Clap, les diagnostics textuels, les tableaux, les prompts et les résumés d'opérations, passent par `nemo-cli::cli::output` et les renderers `PrettyRenderer`/`JsonRenderer` de `nemo-core`. Aucun format JSON historique n'est maintenu : le contrat structuré unique est volontairement breaking pendant le développement.
- `nemo ingest record` est une commande interactive réservée à un TTY ; ses panneaux, états, prompts et progression utilisent le même renderer. Le mode JSON est refusé pour cette capture non bornée.
- Les serveurs temporaires de quiz web et d’import mobile retournent leurs informations de démarrage à la CLI ; ils n’écrivent jamais directement dans le terminal. L’adaptateur CLI les présente avec le renderer commun.
- `--quiet` demande au renderer de masquer les progressions et notifications routinières ; les débuts/fins de tâche, résultats, interactions, avertissements et erreurs restent visibles.
- Par défaut, WARN/ERROR sont enregistrés dans `.nemo/logs/nemo-AAAA-MM-JJ.log` (rotation quotidienne, segments de 10 Mio et conservation de 14 jours). Les événements techniques ne sont jamais imprimés directement dans le terminal.
- `--info` active l’enregistrement des événements techniques INFO et supérieurs dans les fichiers journaux.
- `--debug` active l’enregistrement des événements techniques DEBUG et supérieurs dans les fichiers journaux.
- `--info` et `--debug` n’affectent pas l’interface et restent applicables avec `--quiet` ou `--json`.
- Sans option de verbosité explicite, `RUST_LOG` fournit le filtre avancé du fichier ; `--info` et `--debug` ont priorité sur cette variable. `NEMO_LOG_DIR` permet de choisir explicitement le dossier des journaux.
- `--no-interactive` refuse toute question interactive.
- `--yes` confirme les opérations qui affichent un aperçu et demandent normalement un accord ; il saute aussi la proposition de l'accueil.
- Toutes les confirmations suivent la même règle : Nemo ne pose la question que sans `--json`, sans `--no-interactive`, et avec un terminal en entrée comme en sortie. Sinon il n'exécute rien ou demande `--yes`. Sur un terminal sans touches de fonction (`TERM` absent ou `dumb`, `stty` absent), tape `o`, `oui`, `y` ou `yes` pour accepter ; sinon F1 = Oui et F2 = Non, et Échap vaut « non » (la commande dit alors que rien n'a été modifié, avec la commande de reprise quand il y en a une). Sur les questions dont « non » laisserait la commande se poursuivre (bruit de `nemo ingest` et de l'enregistrement, audio, `nemo config providers refresh`), Échap annule la commande ; dans `nemo setup` et l'accueil, il met le parcours en pause. Sans terminal, Nemo ne pose pas la question. Quand la sortie est un terminal, les tableaux s'adaptent à sa largeur : les colonnes les plus larges passent à la ligne, et un tableau qui ne tient pas s'affiche en fiches, une valeur par ligne.
- La vérification périodique des releases se configure avec `nemo config defaults set update.check false|true`. `nemo upgrade` (alias `nemo update`) ignore ce réglage et le cache, vérifie en ligne puis lance l'installateur officiel à jour.
- `NO_COLOR` (valeur non vide) désactive les couleurs. `TERM` absent ou égal à `dumb` désactive aussi les couleurs, les touches F1–F12 et les lignes réécrites sur place : les choix se font alors au numéro. Sous Windows, l'absence de `TERM` est normale et n'a pas cet effet.
- `-h/--help` affiche l’aide ; `-V/--version` affiche la version.

## Codes de sortie

| Code | Sens |
| --- | --- |
| 0 | Succès, aide (`--help`) ou version (`--version`), accueil terminé, en pause (Échap) avec `nemo onboarding` seul, ou interrompu par Échap dans `nemo setup` (la section à reprendre est nommée) ; lancé depuis la proposition du premier lancement, l'accueil est suivi de la page « Ta commande » (voir 75). |
| 1 | Les valeurs par défaut livrées avec Nemo ne se chargent pas (réinstalle Nemo). |
| 2 | Commande en erreur (message `erreur: …`) ou arguments invalides, dont le refus, sans terminal ni `--yes`, d'un traitement IA très volumineux (`digest run`, `digest resume`, `topics suggest`, `questions generate`). |
| 75 | Premier lancement : tu as suivi l'accueil, puis choisi « Pas maintenant » (ou Échap) à la page « Ta commande » : la commande que tu avais tapée n'a pas été lancée. Une chaîne de commandes avec `&&` s'arrête là. |
| 129 | Fermeture du terminal (SIGHUP). |
| 130 | Ctrl+C, ou commande interrompue (programme lancé par Nemo interrompu, saisie interrompue). |
| 141 | La sortie est lue par un programme qui s'est arrêté avant la fin (par exemple `\| head`) : aucun message. |
| 143 | SIGTERM. |

Une commande relancée après l'accueil (« Lancer maintenant ») rend son propre code. Pour
`nemo history -- …`, le code est celui de Git. Dans les deux cas, un code qui ne tient
pas sur un octet devient 1.

## Interruption (Ctrl+C) et arrêt propre

- **Rien d'important en cours** : Ctrl+C quitte immédiatement (code 130).
- **Travail long en cours** : génération IA, transcription, normalisation audio,
  extraction PDF et OCR, préparation du digest, compilation PDF, reconstruction de
  l'index, téléchargement d'un modèle ASR, serveur web local. Nemo affiche ce qui tourne
  et demande « Quitter Nemo ? ».
  - Avec « non », le travail continue. Whisper, FFmpeg, Typst et les outils PDF ne
    reçoivent pas le Ctrl+C du terminal : c'est Nemo qui décide de les arrêter.
  - Avec « oui », le travail s'arrête à son prochain point sûr et tu peux le relancer :
    - les traitements (transcription, normalisation, extraction) sont marqués
      **interrompus**, pas échoués ; Nemo affiche la commande à relancer
      (`nemo extract <ressource>`, `nemo transcribe <ressource>`…), qui refait le
      traitement depuis le début ;
    - un téléchargement de modèle garde son fichier partiel et reprend à cet octet ;
    - un digest, une compaction, une suggestion de notions ou de questions affichent
      la commande qui reprend les étapes déjà validées.
- **Capture audio (`nemo ingest record`)** : Ctrl+C, SIGTERM ou la fermeture du terminal
  arrêtent la capture sans question. Le WAV est finalisé puis importé, comme avec
  « arrêter » ; Nemo affiche la ressource créée (ou l'objet JSON d'une capture bornée)
  puis sort avec le code 130. `nemo ingest recover` ne sert qu'après un arrêt brutal
  (processus tué, coupure de courant).
- **Écriture sensible en cours** : Nemo attend sa fin, au plus 30 s, avant de quitter.
  Cela concerne l'import, la sauvegarde et la restauration, l'enregistrement d'un
  digest, d'une transcription ou d'une révision, l'extraction PDF, la finalisation
  d'une capture et l'installation d'un modèle.
- **Second Ctrl+C** pendant la question ou l'attente : arrêt forcé immédiat, avec un
  avertissement. Les processus externes encore actifs sont terminés avec Nemo. Relance
  ensuite la commande ; `nemo doctor` vérifie le vault.
- **Sans question** : avec `--json`, `--no-interactive` ou un script, et pour SIGTERM
  (code 143) ou la fermeture du terminal (SIGHUP, code 129), Nemo s'arrête proprement
  directement.

Les programmes interactifs lancés par Nemo partagent le terminal et gèrent Ctrl+C
eux-mêmes : installateurs (`deps tools install`, `upgrade`), `sudo`, éditeur de texte, Git
(`nemo history -- …`), téléchargements lancés par `nemo onboarding` ou `nemo setup`.
Nemo attend leur fin sans poser de question. Interrompus, ils arrêtent la commande avec
le code 130 et la suite n'est pas lancée : une chaîne de téléchargements s'arrête sans
diagnostic, et l'accueil reprend à cette étape.

## Notifications

Quand tu travailles dans une autre fenêtre, Nemo te prévient :

- **Fin d'une commande longue** (réussite ou échec), si elle a travaillé au moins
  `notifications.min_task_seconds` (30 s par défaut). Le temps passé à répondre aux
  questions n'est pas compté.
- **Question en attente** depuis `notifications.input_wait_seconds` (20 s par défaut) :
  confirmation oui/non, choix au clavier, « Quitter Nemo ? », contrôle de
  `nemo ingest record`.

Envoi :

- Le terminal affiche lui-même la notification quand il le sait, et un clic ramène au
  bon onglet : `OSC 9` (iTerm2, WezTerm, Windows Terminal), `OSC 777` (GNOME
  Terminal et autres terminaux VTE, foot, Ghostty), `OSC 99` (kitty).
- Sinon, notification système : `notify-send` (Linux), `osascript` (macOS), toast
  PowerShell (Windows). Le clic n'y ramène pas forcément au terminal.
- Sous tmux ou screen, les séquences du terminal ne sont pas utilisées.

Focus : pendant une opération longue (barre de progression : digest, transcription,
normalisation, extraction, import, questions, sujets, téléchargement de modèle), Nemo
active le *focus reporting* du terminal et ne notifie pas si la fenêtre a le focus.
Sinon le focus est inconnu et `notifications.when_focus_unknown` décide (`notify` par
défaut, ou `skip`). C'est toujours le cas sous Windows, où le focus n'est pas suivi.
Sous tmux, active `set -g focus-events on` pour que le focus soit transmis.

Rien n'est envoyé avec `--json`, `--no-interactive`, hors terminal, sur un
terminal sans capacités (`TERM` absent ou `dumb`), ou avec la variable
d'environnement `NEMO_NO_NOTIFY=1`. Les notifications ne contiennent que des
libellés courts ; un message d'erreur y est expurgé des secrets.

| Clé | Valeurs | Défaut |
|---|---|---|
| `notifications.enabled` | `true`, `false` | `true` |
| `notifications.events` | liste parmi `task_completed`, `task_failed`, `input_required` | les trois |
| `notifications.min_task_seconds` | 0 à 86400 | `30` |
| `notifications.input_wait_seconds` | 0 à 3600 | `20` |
| `notifications.when_focus_unknown` | `notify`, `skip` | `notify` |
| `notifications.backend` | `auto` (terminal puis système), `terminal`, `system` | `auto` |
| `notifications.focus_detection` | `true`, `false` | `true` |

Exemple : `nemo config defaults set notifications.events task_failed,input_required`.

Le délai de « Plus tard » de la proposition d'accueil se règle aussi par un default :

| Clé | Valeurs | Défaut |
|---|---|---|
| `onboarding.postpone_hours` | 1 à 720 (heures) | `24` |

Les seuils qui décident quand un traitement IA est jugé volumineux se règlent aussi par des defaults (`0` désactive un seuil ; un seuil d'accord non nul ne peut pas être inférieur à son seuil d'avertissement) :

| Clé | Valeurs | Défaut |
|---|---|---|
| `workload.warn_calls` | 0 à 1000000 (appels) | `40` |
| `workload.confirm_calls` | 0 à 1000000 (appels) | `500` |
| `workload.warn_amplification` | 0 à 1000 (× la taille des sources) | `8` |
| `workload.confirm_amplification` | 0 à 1000 (× la taille des sources) | `20` |

## Organisation des commandes

`nemo --help` présente les commandes dans l'ordre du parcours d'étude ; les sections générées plus bas suivent le même ordre.

| Groupe | Commandes | Rôle |
|---|---|---|
| Démarrage et configuration | `onboarding`, `guide`, `setup`, `init`, `doctor`, `storage`, `deps`, `config`, `upgrade` | Découvrir Nemo (`onboarding` enchaîne `guide`, `setup` et les téléchargements), créer le vault, vérifier l'environnement et consulter l'occupation locale. `config` configure (ASR, audio, PDF, fournisseurs IA, defaults) ; `deps` télécharge (outils, modèles ASR, débruiteurs vocaux) ; `upgrade` met à jour le binaire Nemo. |
| Organisation académique | `year`, `course`, `session`, `context`, `today` | Structurer années, cours et séances ; choisir le contexte courant. |
| Sources | `ingest`, `doc`, `audio`, `transcribe`, `transcript`, `extract` | Importer ou enregistrer, préparer l'audio, transcrire et valider, extraire le texte des PDF. |
| Étude assistée par IA et revue | `compact`, `digest`, `review`, `runs`, `topics`, `questions`, `iter`, `quiz`, `stats`, `ai` | Compacter les sources, générer le digest, le relire, organiser les notions, produire des questions, réviser, suivre les opérations IA. |
| Recherche | `search`, `index`, `open` | Retrouver une année, un cours, une séance, un document ou un passage de texte ; ouvrir une ressource. |
| Documents PDF | `build` | Compiler les fiches PDF ; les thèmes Typst se gèrent avec `nemo config pdf theme`. |
| Traitements, sauvegardes, historique | `jobs`, `backup`, `restore`, `export`, `import`, `history` | Piloter les jobs, sauvegarder, restaurer et échanger le vault, versionner avec Git. |
| Découverte | `discover` | Décrire toute la CLI (aussi en JSON). |

Parcours type d'une séance : `nemo context set …` → `nemo ingest add <fichier>` ou `nemo ingest record` → `nemo transcribe <audio>` → `nemo transcript validate <audio>` → `nemo digest prepare` (après `nemo compact run --mode nettoyage|condensation`, facultatif) → `nemo digest plan` → `nemo digest run` → `nemo review …` ou `nemo iter start digest` → `nemo topics suggest` → `nemo questions generate` → `nemo quiz` → `nemo build`.

## Découverte et contexte

- `nemo discover [--json] [--command <commande>]` expose récursivement les commandes réelles, leurs arguments, descriptions et sous-commandes.
- `nemo context set --year <année> [--course <cours>] [--session <séance>]` sélectionne plusieurs dimensions du contexte actif. Les trois références sont vérifiées ensemble avant toute écriture : une référence introuvable ne change rien, `--course` désigne un cours (pas une séance), `--session` une séance, et le cours doit appartenir à l'année, la séance au cours.
- `nemo context use <référence>` sélectionne un cours ou une séance.
- `nemo context show [--course <référence>]` affiche le contexte courant et l'état de la journée : chaque élément (année, cours, séance) avec son nom, le slug du cours et son identifiant court, réutilisables comme références ; `nemo context clear` conserve l'historique.

## Recherche

`nemo search <termes…>` retrouve les éléments du vault et renvoie des références directement réutilisables.

- **Ce qui est cherché.**
  - Par leurs métadonnées : années, cours, séances, documents et audios. Cela couvre le nom ou le titre, le slug, l'extension, la date, ainsi que l'année, le cours et les séances de rattachement.
  - Par le texte indexé (`--type content`) : documents, extractions PDF, transcriptions et notes approuvées.
- **Correspondance tolérante.**
  - Tous les termes doivent correspondre, mais chacun peut porter sur un champ différent : `nemo search audit 2026` trouve le cours d'audit de 2026-2027, ses séances et ses documents.
  - La casse et les accents sont ignorés, un début de mot suffit (`aud`) et une faute de frappe légère est tolérée sur les mots de cinq lettres ou plus (`audti`).
  - Un nombre à deux chiffres désigne la fin d'une année (`27` trouve `2027`).
  - Les mots vides (`de`, `la`, `du`…) sont ignorés.
- **Classement.** Dans chaque type, les résultats du contexte actif (`nemo context`) viennent d'abord, puis ceux liés à une sélection récente, puis les autres. Viennent ensuite le score de correspondance (le nom de l'élément pèse plus qu'un parent), puis la récence.
- **Un peu de tout.** Sans `--type`, les listes de chaque type sont mélangées tour à tour : une page montre quelques résultats de chaque type. L'affichage les regroupe en blocs (années, cours, séances, documents, audios, extraits), chacun avec ses colonnes.
- **Pagination.**
  - `--limit` fixe le nombre de résultats par page (défaut `cli.search_limit` = 20, de 1 à 100) et `--page` choisit la page.
  - Le pied de page indique la page, le total, le détail par type et la commande de la page suivante.
  - Le numéro `#` d'un résultat est son rang global, stable d'une page à l'autre.
- **Réutilisation.**
  - La colonne `Réf.` (ou `id` en `--json`) et le slug d'un cours s'utilisent dans les autres commandes, par exemple `nemo context use audit-financier`.
  - `--use N` fait du résultat `N` de la page le contexte de travail. Pour un document, un audio ou un extrait, c'est sa séance, sinon son cours.
  - `--use` sans numéro propose un choix interactif dans un terminal. Les numéros de résultat, `--page` et `--limit` doivent être des entiers à partir de 1 (`--limit` : 1 à 100).
  - Le texte d'un fichier qui n'est pas en UTF-8 ou qui dépasse 2 Mio n'est pas indexé : `nemo doc add` et `nemo index rebuild` le signalent, et seul son nom est trouvé.

Exemples :

```bash
nemo search audit 2026                       # un peu de tout, contexte d'abord
nemo search audit 2026 --type document,audio # seulement les ressources
nemo search "contrôle interne" --type content --limit 5 --page 2
nemo search audit fin --type course --use 1  # sélectionne le cours trouvé
```

`nemo search` remplace l'ancienne commande `find`, qui ne cherchait que dans le texte indexé ; c'est aujourd'hui `nemo search … --type content`. `nemo index rebuild` reconstruit l'index du texte.

## Années, cours et audio

- `nemo year rename <référence> <nouveau-label>` renomme une année sans changer ses dépendances.
- `nemo year archive <référence>` désactive une année sans supprimer ses cours, séances ou documents ; `nemo year use <référence>` la réactive.
- `nemo session archive <séance>` met une séance de côté sans supprimer ses ressources ; `nemo session unarchive <séance>` la rend de nouveau utilisable. Les deux exigent un cours en cours.
- `nemo course show <référence>` inclut `active_session_count` dans sa vue JSON.
- Cycle de vie d'un cours : `active` (en cours), `ended` (terminé), `archived` (archivé) ; chaque état peut revenir aux autres.
  - `nemo course end <cours>...` termine un cours (ou le désarchive en terminé) : documents et séances sont figés. Import (`ingest add`, `ingest record`, `--upload`, reprise d'une capture), `doc link`, `doc unlink`, `doc refresh`, `doc remove`, changement de portion de pages, import de paquet qui ajoute des documents, création et archivage de séance sont refusés. Transcription, extraction, digest, compaction, notions, questions, lecture et quiz restent possibles.
  - `nemo course reopen <cours>...` remet en cours un cours terminé ou archivé.
  - `nemo course archive <cours>... [--jobs cancel|interrupt]` rend le cours en lecture seule : plus aucun traitement, revue, nouvelle séance, renommage ni modification ; les quiz restent possibles. Un traitement actif bloque l'archivage, sauf `--jobs cancel` (annulé) ou `--jobs interrupt` (interrompu ; une transcription interrompue se refait avec `nemo transcribe <ressource> --recompute`). Avec `--jobs cancel`, un traitement qui s'exécute dans un autre terminal s'arrête de lui-même s'il s'agit d'une normalisation audio ou d'une transcription (en moins d'une seconde environ ; une transcription distante finit d'abord le morceau en cours d'envoi) ou d'une extraction PDF (à la fin de la page en cours) ; un digest s'arrête aussitôt (le fournisseur peut quand même facturer l'appel déjà parti). Les autres traitements, et tout traitement passé en `--jobs interrupt`, sont seulement marqués : leur processus n'est pas arrêté (Ctrl+C dans ce terminal).
  - La déduction implicite d'un cours ou d'une séance considère les cours non archivés ; une nouvelle séance déduite ne peut naître que dans un cours en cours.
- `nemo audio list [--session <référence>] [--course <référence>] [--year <référence>]` liste les ressources audio persistées.
- `nemo audio show <audio-id> [--session <référence>] [--course <référence>] [--year <référence>]` affiche leurs métadonnées techniques et leur état inspectable.
- `nemo ingest add <fichier.pdf> --session <séance> --pages 3 --pages 7-9` (ou `--pages 1-5,12`) importe le PDF en entier mais ne retient pour la séance que ces pages : digest, compaction et questions de la séance ne lisent qu'elles, et l'extraction ne traite et ne passe à l'OCR que l'union des pages retenues par les séances liées. Les bornes sont vérifiées à l'import (`pdfinfo`) : une page hors du document est refusée et rien n'est importé. Sans `--pages`, la séance utilise tout le document. `--pages` est répétable, exige une séance et ne s'applique qu'aux PDF. `nemo doc link <ressource> --session <séance> --pages …` fixe ou change la portion d'un lien (un même PDF peut servir des pages différentes à plusieurs séances) ; `--pages all` rend le document entier ; sans `--pages`, un lien existant garde sa portion. `nemo doc list` affiche la portion de chaque séance.
- `nemo ingest add <fichier> [--noise-sample-seconds 5|10|15|20]` et `nemo ingest record [--noise-sample-seconds 5|10|15|20]` associent facultativement un préambule de bruit conservé dans le fichier ; en interactif, Nemo demande si le préambule est présent.
- `nemo audio normalize <ressource> [--enhance minimal|speech|lecture-room] [--noise-sample-seconds <secondes>] [--voice-enhancement none|rnnoise|deep-filter] [--open]` produit une dérivation indépendante de l'original. Sans `--enhance` ni `--voice-enhancement`, le profil et le débruiteur viennent de `nemo config audio` (voir [Configuration audio](#configuration-audio)). Les alias `passthrough` et `broadcast` restent acceptés. Avec `deep-filter`, la commande est refusée avant tout travail s'il manque environ 0,8 Go libres par heure d'audio dans le dossier de travail du vault, et la progression atteint 100 % seulement une fois la sortie vérifiée.
- `nemo audio play <ressource> [--normalized]` ouvre l'original ou la dernière dérivation normalisée.

## Transcriptions

- `nemo transcribe <ressource> [--language <code>] [--prompt <texte>] [--lexicon <fichier>] [--replace-prompt] [--replace-lexicon] [--enhance minimal|speech|lecture-room] [--voice-enhancement none|rnnoise|deep-filter]` utilise le profil ASR du cours propriétaire puis les options explicites de l'exécution ; le profil audio et le débruiteur viennent de `nemo config audio` quand les options sont absentes. En mode interactif, l'audio est préparé et présenté à l'écoute avant le lancement de Whisper.
- `nemo transcript recover <job>` crée une récupération locale depuis le JSON brut d'un job Whisper échoué/interrompu, sans relancer l'inférence. Le job historique et le JSON brut restent intacts.
- `nemo transcript show <ressource>` affiche la révision approuvée du run le plus récent (son brut s'il n'en a pas). Après `nemo transcribe --recompute`, `show`, `edit`, `validate` et `reconcile` visent le nouveau run ; les digests gardent l'ancienne révision approuvée jusqu'à la validation du nouveau run.
- `nemo transcript edit <ressource>` prépare/ouvre un document de travail persistant ; enregistrer ou fermer un éditeur ne valide jamais. `path` affiche son chemin, `validate` approuve explicitement une nouvelle révision et `reconcile` réévalue la quarantaine sans valider le transcript principal.

## Configuration ASR

Toute la configuration de la transcription est centralisée sous `nemo config asr` : les commandes communes à tous les moteurs, puis les groupes `local` (faster-whisper, whisper.cpp), `remote` et `course-profile`. `nemo config defaults set asr.*` est refusé et indique la commande à utiliser. Les modèles se téléchargent avec `nemo deps asr-models` (voir [Dépendances et ressources](#dépendances-et-ressources)). `nemo transcribe <ressource>` reste la commande d'exécution.

- `nemo config asr show` affiche le moteur actif, la langue, l'état des moteurs locaux (modèle, chemin de cache, profil technique, délai, exécutable whisper.cpp) et celui du moteur distant (profil résolu, modèle, durée des morceaux).
- `nemo config asr engine show` affiche le moteur actif ; `nemo config asr engine set faster-whisper|whisper.cpp|remote` change le moteur après validation de la compatibilité du profil technique par défaut. Pour `remote`, un profil de capacité `transcription` (Gemini) doit être résolu. Le moteur distant n'a pas de modèle local : `nemo deps asr-models` demande alors `--engine` et `--model` est refusé à la transcription (voir [asr.md](asr.md#moteur-distant)).
- `nemo config asr set-language auto|<code>` définit la langue parlée, commune à tous les moteurs.
- `nemo config asr local show` résume les moteurs locaux ; `local set-model <model>` choisit l'ID logique du modèle par défaut (il peut être choisi avant son installation : le préflight de transcription signalera alors son absence) ; `local set-timeout <secondes>` (1 à 86400) et `local set-whisper-cpp-program <programme>` règlent le délai d'exécution et l'exécutable whisper.cpp.
- `nemo config asr remote show` affiche le profil de transcription résolu ; `remote set-provider <profil>` en fait le profil par défaut de la capacité `transcription` (même réglage que `nemo config providers defaults set transcription <profil>`) ; `remote set-segment-seconds <secondes>` (60 à 1800) règle la durée des morceaux.
- `nemo config asr local transcribe-set list` et `nemo config asr local transcribe-set show <id>` consultent les profils intégrés et personnalisés ; `clone <source> <id>` crée une copie éditable.
- `nemo config asr local transcribe-set validate <id> [--engine <engine>]` vérifie le schéma et les capacités du moteur actif (ou explicitement choisi) ; `set-default <id>` refuse un profil incompatible.
- `nemo config asr local transcribe-set import <fichier.toml>` importe sans écraser un profil existant ; `export <id> <fichier.toml>` exporte vers un nouveau fichier.
- `nemo config asr course-profile set [<référence>] [--language <code>] [--prompt <texte>] [--lexicon <fichier>]` modifie uniquement les champs fournis du profil ASR ; `--clear-language`, `--clear-prompt` et `--clear-lexicon` effacent un champ sans toucher aux autres. Sans référence, Nemo utilise le cours courant ou, à défaut, le cours unique actif de l'année courante/active ; une sélection ambiguë est refusée. `nemo config asr course-profile reset [<référence>]` applique la même résolution puis rétablit entièrement l'héritage global Nemo.

Les préférences `asr.*` sont persistées dans `defaults.toml`, les profils techniques personnalisés dans le répertoire utilisateur `transcribe-sets/`, les profils de cours dans le vault et les modèles dans le magasin de ressources `resources/asr-models/` du répertoire de données. La sortie `--json` et `nemo discover --command config.asr` décrivent les mêmes commandes réellement exposées par Clap.

## Configuration audio

`nemo config audio` règle la préparation audio appliquée quand `nemo audio normalize` ou `nemo transcribe` ne la précisent pas. Les valeurs vivent dans `defaults.toml` (clés `audio.*`) ; `nemo config defaults set audio.*` est refusé et indique la commande à utiliser. Une option de la commande prime toujours sur la configuration.

- `nemo config audio show` affiche le profil audio, le débruiteur par défaut, les réglages de chaque débruiteur et l'état de leurs ressources.
- `nemo config audio set-profile minimal|speech|lecture-room` choisit le profil de normalisation appliqué sans `--enhance` (livré : `speech`).
- `nemo config audio voice-enhancement set none|rnnoise|deep-filter` choisit le débruiteur vocal appliqué à chaque normalisation (livré : `none`). Le choix est enregistré même si ses ressources manquent ; la commande le signale, et chaque normalisation échoue ensuite : si les ressources manquent ou sont altérées, le message nomme `nemo deps voice-enhancement install <débruiteur>` ; si le FFmpeg utilisé ne sait pas les lire, il le dit sans proposer de réinstaller. `--voice-enhancement none` écarte le débruiteur par défaut pour une commande.
- `nemo config audio voice-enhancement rnnoise [--model std|sh|bd|cb|lq|mp] [--mix-percent <1-100>]` et `nemo config audio voice-enhancement deep-filter [--attenuation-limit-db <1-100>] [--post-filter true|false]` règlent chaque débruiteur ; sans option, ils affichent leurs réglages (livrés : `sh` à 50 %, 6 dB sans post-filtre).
- Un débruiteur remplace la réduction de bruit du profil : `--noise-sample-seconds` est alors refusé, et avec un débruiteur par défaut il faut ajouter `--voice-enhancement none` pour s'en servir.

## Opérations IA communes

Toute fonctionnalité IA (digest, questions sources, enrichissement, questions, suggestions de topics) s'exécute dans le moteur `nemo-ai` : choix one-shot ou Map-Reduce selon les budgets du profil, lots, checkpoints, reprise et enregistrement de l'usage. Il n'existe pas de reprise locale séparée.

Règle de relance, identique pour toutes ces opérations :

- **Entrées identiques, opération terminée** : la commande renvoie le résultat existant (`reused_existing`) ; aucun appel IA, rien n'est recalculé ni repersisté. Les entrées comprennent les sources, les options métier et le couple profil/modèle.
- **Entrées identiques, opération incomplète** : seules les unités non validées sont rejouées ; les checkpoints validés sont réutilisés.
- **`--recompute`** (`digest run`, `questions generate`, `topics suggest`) force un nouveau calcul. Le résultat est fusionné avec l'existant : les nouveaux éléments s'ajoutent, et pour les topics une proposition qui vise la même cible qu'une suggestion encore en attente la remplace. Les brouillons de questions existants sont transmis au modèle pour éviter les doublons ; un digest recalculé crée un nouveau run comparable avec `nemo runs diff`.
- Changer de sources, d'options, de profil ou de modèle produit une nouvelle empreinte, donc une nouvelle opération, sans `--recompute`.

Suivi des opérations :

- `nemo ai list [--type <type>] [--limit <n>]` liste les opérations du moteur dans le vault, les plus récentes d'abord (`digest`, `digest_source_questions`, `digest_enrichment`, `question_drafts`, `topic_suggestions`, `source_compaction_cleaning`, `source_compaction_condensation`) ; `--limit` va de 1 à 100 (défaut 20).
- `nemo ai show <opération>` (identifiant complet ou référence courte de `nemo ai list`) affiche l'état, le rapport d'exécution et les unités validées (checkpoints) : étape, profil, modèle, version de prompt, appel fournisseur et usage.
- `nemo ai usage [--days <n>] [--operation <id>] [--type <type>] [--provider <profil>] [--model <modèle>] [--by profile|kind|model|capability|operation|day]` totalise la consommation enregistrée par `nemo-ai` pour tous les vaults (requêtes, jetons estimés et rapportés, durée, attentes de quota, coûts connus) et peut la regrouper. `--operation` accepte l'identifiant complet ou la référence courte de `nemo ai list` (résolue dans le vault courant ; une référence inconnue est une erreur). Les coûts n'apparaissent que si un tarif est déclaré pour le profil (`nemo config providers set-pricing`). `--by day` compte les jours UTC ; `--by operation` regroupe par type d'opération. L'affichage est un tableau (une ligne par groupe, puis le total) ; le document `--json` garde les champs complets.
- `nemo digest runs show <run>` donne le diagnostic d'un run Digest précis (étapes, budgets, usage, opération nemo-ai).

## Comparaison des ressources

- `nemo questions compare [--course <référence>] [--limit <nombre>]` signale les doublons normalisés et similitudes.
- `nemo topics compare [--course <référence>]` signale les formulations proches dans la taxonomie.
- Ces commandes ne suppriment ni ne fusionnent automatiquement les ressources.

## Dépendances et ressources

`nemo deps` télécharge et entretient tout ce que Nemo installe, rangé par
domaine ; les réglages qui s'en servent vivent dans `nemo config`. Aucune de
ces commandes n'ouvre le vault.

- `nemo deps list` donne la vue d'ensemble : outils (statut, méthode retenue et
  replis pour la plateforme courante), modèles ASR installés ou par défaut,
  artefacts ASR partagés et débruiteurs vocaux. Avec `--json`, `data` porte
  `target`, `resources`, `asr_models`, `asr_auxiliary_artifacts` et
  `voice_enhancement`.
- `nemo deps verify` revérifie, hors ligne et domaine par domaine, ce que Nemo a
  installé : les reçus du magasin (outils, modèles), le VAD et les modèles RNNoise
  contre les empreintes figées dans Nemo, `deep-filter` par son reçu. Il indique
  la commande qui répare une ressource altérée et n'échoue que dans ce cas. Un
  modèle ASR jamais vérifié donne un avertissement qui renvoie vers
  `nemo deps asr-models verify <modèle>`, un contrôle en ligne. Avec `--json`,
  `data` porte `resources`, `domains` et `summary` (ressources intactes, à
  avertissement et altérées).

### Outils : `nemo deps tools`

Le catalogue compilé de `nemo-deps` est la source de vérité pour les contrôles
et les méthodes d'installation (paquets système, releases GitHub, téléchargements
épinglés, compilation depuis une archive de sources épinglée, guides). Aucun
script n'est exécuté. `nemo doctor` vérifie les dépendances `Required` et
`Optional`, puis les prérequis `Conditional` réellement nécessaires au plan de
résolution sur la plateforme courante. Il reste en lecture seule.

- `nemo deps tools list` affiche le plan des outils seul.
- `nemo deps tools install --needed` propose les entrées `Required` absentes et leurs
  prérequis conditionnels.
- `nemo deps tools install --all` inclut aussi les entrées `Optional`.
- `nemo deps tools install <outil>…` installe les outils nommés (par exemple
  `tesseract typst`) et leurs prérequis, qu'ils soient requis ou optionnels.
- `nemo deps tools remove <ressource>` retire un outil installé par Nemo, et
  `nemo deps tools remove --all` les retire tous (modèles ASR et débruiteurs restent).
- `nemo deps tools upgrade [ressource…]` installe la version que le catalogue
  installerait aujourd'hui (dernière release du worker, version épinglée de
  Typst ou de whisper.cpp) pour les outils installés par Nemo. Nemo ne
  désinstalle ni ne met à jour un paquet système : son gestionnaire s'en charge.
- Nemo présente les actions, les sources et les étapes manuelles avant de
  demander confirmation, et redemande confirmation si un repli exige de
  nouveaux droits ou prérequis. `--yes` confirme explicitement le plan ; cette option
  est nécessaire lorsque le mode interactif n'est pas disponible ou est
  désactivé.

Les options globales `--json` et `--no-interactive` exigent `--yes` pour exécuter un plan d'installation.

Dans tout `nemo deps`, répondre non à une confirmation (installation, mise à jour ou suppression, y compris `asr-models remove`) ne modifie rien et se termine avec le code 0 ; le JSON porte `{"status":"cancelled"}`.

### Modèles ASR : `nemo deps asr-models`

- `nemo deps asr-models list [--engine <engine>]` et `show <model> [--engine <engine>]` exposent le catalogue logique, le format physique, la quantification, le chemin et l'état local ; `show` indique aussi l'intégrité connue (`verified`, `altered`, `unverified` ou `missing`).
- `nemo deps asr-models verify <model> [--engine <engine>]` interroge en ligne la révision Hugging Face épinglée, compare la taille et le SHA-256 de chaque fichier installé, puis contrôle la structure du fichier GGML ou du répertoire CTranslate2. Elle nécessite une connexion à Hugging Face et ne modifie aucun fichier du modèle. Un modèle complet que Nemo n'avait pas encore enregistré (copie manuelle, installation antérieure) l'est alors avec l'empreinte de son manifeste (`status` `recorded`, sinon `verified`) ; `nemo doctor` le reconnaît ensuite comme vérifié.
- `nemo deps asr-models remove <model> [--engine <engine>]` demande une confirmation et refuse la suppression si une transcription détient le verrou d'utilisation du modèle. En non-interactif ou avec `--json`, passe `--yes` après avoir vérifié le chemin.
- `silero-vad`, le modèle Silero VAD que whisper.cpp lit à part quand le profil technique active le VAD, se gère avec les mêmes commandes : `list --engine whisper.cpp` l'affiche sous les modèles (`auxiliary_artifacts` en JSON), `show silero-vad` donne son état (`verified`, `altered` ou `missing`) et les sets qui l'exigent (`required_by`), `download silero-vad` l'installe, ou le répare s'il est altéré (il appartient à Nemo et son empreinte est figée ; un modèle Whisper, lui, n'est jamais remplacé en place), `verify silero-vad` le contrôle hors ligne contre la taille et le SHA-256 épinglés dans Nemo, et `remove silero-vad` le retire en prévenant que les transcriptions whisper.cpp avec VAD échoueront jusqu'à sa réinstallation. Son moteur est déduit ; un `--engine` différent est refusé, et `nemo config asr local set-model` ne l'accepte pas. Retirer le dernier modèle whisper.cpp installé retire aussi `silero-vad` (`companions_removed`), et la question de confirmation le dit. `verify <modèle> --engine whisper.cpp` contrôle aussi les artefacts qu'exige le set par défaut : un artefact altéré fait échouer la commande, un absent donne un avertissement.
- `nemo deps asr-models download <model> [--engine <engine>]` télécharge un modèle du catalogue depuis sa révision Hugging Face épinglée (`Systran/faster-whisper-*`, `ggerganov/whisper.cpp`) : les objets LFS sont vérifiés en SHA-256 et les blobs Git en SHA-1 Git, puis le modèle est publié par renommage atomique. Un téléchargement interrompu reprend depuis ses fichiers `.partial`. Un artefact sans révision immuable qualifiée est refusé ; aucun téléchargement n'est tenté depuis une branche ou une URL mutable.

### Débruiteurs vocaux : `nemo deps voice-enhancement`

- `nemo deps voice-enhancement list` indique si les ressources de chaque débruiteur sont installées et intactes. RNNoise y est `inutilisable` (`unusable` en JSON) quand le FFmpeg utilisé n'a pas le filtre `arnndn` ou ne peut pas être interrogé : réinstaller les modèles n'y change rien, `nemo doctor` donne la cause.
- `nemo deps voice-enhancement install rnnoise` télécharge les six modèles RNNoise épinglés (SHA-256 vérifiés) dans le magasin de ressources ; `nemo deps voice-enhancement install deep-filter` installe l'exécutable DeepFilterNet3 de la plateforme (release 0.5.6, SHA-256 épinglé). Relancée, l'installation revérifie les ressources et remplace une version altérée, ou un `deep-filter` du système trop ancien ou qui ne répond pas (`inutilisable`, `unusable` en JSON) ; si `NEMO_DEEP_FILTER_BIN` désigne un exécutable inutilisable, elle est refusée et il faut corriger ou retirer la variable. La copie de `deep-filter` installée par Nemo est vérifiée contre sa version et son SHA-256 épinglés à chaque usage, par `list` et par `nemo doctor` : une copie qui ne correspond plus est `altérée` et `install deep-filter` la remplace. Un `deep-filter` du système (`PATH`, `~/.local/bin`) ou de `NEMO_DEEP_FILTER_BIN` reste accepté à partir de la version 0.5.6, mais il est « non épinglé » : `list` le dit, sa version et son SHA-256 sont consignés avec la mention `(non épinglé …)` dans les options du run, et `install deep-filter` répond `system_provided` (code 0, rien n'est téléchargé). `install deep-filter --managed` installe la copie épinglée de Nemo, qui passe alors avant le `PATH` mais pas avant `NEMO_DEEP_FILTER_BIN`. L'installation de `deep-filter` se termine par un test de fonctionnement (une seconde de silence traitée, sortie relue) : en cas d'échec, ou de Ctrl+C pendant ce test, elle est annulée et la version précédente reste en place ; sans FFmpeg utilisable le test est ignoré (`smoke_test` : `skipped`, `passed` ou `not_run` dans le JSON). `--managed` est refusé pour RNNoise, dont les modèles sont toujours épinglés.
- `nemo deps voice-enhancement remove rnnoise|deep-filter` retire les ressources installées par Nemo, après confirmation (`--yes` hors terminal) ; un `deep-filter` du système n'est jamais touché.

Le débruiteur appliqué par défaut se choisit avec `nemo config audio` (voir [Configuration audio](#configuration-audio)).

### Commandes déplacées

Les anciennes formes restent reconnues, cachées de l'aide, et échouent en nommant leur remplaçante : `nemo deps install|remove|upgrade` (→ `nemo deps tools …`), `nemo config asr local model …` (→ `nemo deps asr-models …`, ou `nemo config asr local set-model` pour `set-default`), `nemo course transcription-profile-set` et `nemo course transcription-profile-reset` (→ `nemo config asr course-profile set|reset`) et `nemo pdf theme …` (→ `nemo config pdf theme …`). Toute autre sous-commande de `nemo pdf` répond que la commande n'existe plus et cite `nemo build` et `nemo extract`.

## Aide de chaque commande

Les blocs suivants reproduisent l’aide Clap de toutes les commandes et sous-commandes, dans l'ordre de `nemo --help` : arguments positionnels, options, valeurs de `ValueEnum`, defaults et règles de conflit/requis. Les options globales (`--vault`, `--json`, `--quiet`, `--info`, `--debug`, `--no-interactive`, `--yes`, `-h/--help`), décrites plus haut, sont acceptées par toutes les commandes et ne sont pas répétées. Les defaults d'application sont validés avant l'analyse des arguments puis lus depuis l'instance partagée en mémoire.

`nemo config defaults show|list|set|add|remove|reset` gère les préférences utilisateur persistées dans `defaults.toml`. `list` décrit les clés prises en charge, leurs types et contraintes. Ce mécanisme est distinct du fichier livré `config/defaults.json` : les valeurs applicatives ne sont pas modifiées par `set` ou `reset`. Les arguments explicites d'une commande priment sur les préférences utilisateur, elles-mêmes prioritaires sur les defaults livrés.

## `nemo`

```text
Assistant académique local-first

Utilisation : nemo [OPTIONS] <COMMAND>

Commandes :
  onboarding  Accueil pas à pas : le guide, la configuration de chaque fonction, puis les téléchargements
  guide       Guide court de Nemo : le vault, l'organisation, chaque fonction et les commandes du quotidien
  setup       Configure Nemo pas à pas : vault, IA, transcription, audio, documents et premier cours
  init        Initialise un nouveau vault
  doctor      Diagnostique l'environnement et, s'il existe, le vault
  storage     Affiche l’occupation locale de Nemo sans modifier les données inspectées
  deps        Télécharge et entretient les ressources de Nemo : outils, modèles ASR, débruiteurs vocaux
  clean       Repère ou retire les restes de travail connus de Nemo
  config      Configure Nemo : ASR, audio, PDF, fournisseurs IA, defaults et vault
  upgrade     Vérifie et installe explicitement la dernière version de Nemo
  year        Gère les années académiques
  course      Gère les cours (matières) d'une année
  session     Gère les séances, occurrences datées d'un cours
  context     Consulte et gère le contexte académique courant
  today       Affiche la vue locale de la journée
  ingest      Importe des fichiers sources (PDF, texte, audio) dans la bibliothèque d'un cours
  doc         Gère les ressources importées et leurs associations aux séances
  audio       Inspecte et prépare les ressources audio locales
  transcribe  Transcrit une ou plusieurs ressources audio importées avec le moteur ASR configuré (local ou distant)
  transcript  Consulte, récupère et corrige les transcriptions
  extract     Extrait le texte natif d'un PDF, avec OCR facultatif
  compact     Compacte les extraits d'une séance par l'IA avant le Digest (nettoyage, condensation)
  digest      Prépare, planifie et génère les digests de séance avec le moteur nemo-ai
  review      Consulte, corrige, approuve ou adopte les éléments d'un digest
  runs        Compare les runs Digest immuables d'une même séance
  topics      Gère la taxonomie des notions et leurs associations
  questions   Gère la banque de questions et ses versions immuables
  iter        Revue humaine itérative, élément par élément, des propositions de digest, topics ou questions
  quiz        Démarre, reprend, consulte et exporte les quiz
  stats       Affiche les statistiques locales
  ai          Consulte les opérations du moteur nemo-ai et la consommation IA enregistrée
  search      Recherche années, cours, séances, documents et audios, ainsi que le texte indexé
  index       Reconstruit l'index de recherche local
  open        Ouvre une ressource Nemo par identifiant, ou un chemin existant
  build       Compile un document PDF ou consulte le catalogue de construction
  jobs        Consulte et pilote les traitements enregistrés
  backup      Crée, liste et vérifie les sauvegardes du vault
  restore     Prévalide ou restaure une sauvegarde du vault
  export      Exporte une année, un cours, une séance ou un document : package Nemo portable, ou ses seuls documents (ZIP, dossier)
  import      Inspecte, vérifie, planifie et applique l'import d'un package Nemo
  history     Consulte et gère l'historique Git du vault
  discover    Découvre récursivement toutes les commandes, options et contraintes
```

## `nemo onboarding`

```text
Accueil pas à pas : le guide, la configuration de chaque fonction, puis les téléchargements

Utilisation : nemo onboarding [OPTIONS]

Options :
      --restart         Recommence l'accueil depuis le guide, même s'il a déjà été suivi ou interrompu
```

## `nemo guide`

```text
Guide court de Nemo : le vault, l'organisation, chaque fonction et les commandes du quotidien

Utilisation : nemo guide [OPTIONS] [PAGE]

Arguments :
  [PAGE]  Page à afficher seule : bienvenue, vault, organisation, fonctions, quotidien ou aide
```

## `nemo setup`

```text
Configure Nemo pas à pas : vault, IA, transcription, audio, documents et premier cours

Utilisation : nemo setup [OPTIONS]

Options :
      --timezone <TIMEZONE>
          Fuseau horaire IANA du nouveau vault ; les vaults existants conservent le leur

      --provider <PROVIDER>
          Type de fournisseur IA à configurer (anthropic, gemini, openai, openai-compatible, ollama, llama-cpp)

      --model <MODEL>
          Identifiant exact du modèle à utiliser

      --provider-id <PROVIDER_ID>
          Identifiant local du profil ; défaut : `<provider>-main`

      --base-url <BASE_URL>
          URL racine personnalisée ; sinon l'URL recommandée du type choisi

      --api-key-env <API_KEY_ENV>
          Nom de la variable d'environnement contenant la clé API, jamais la clé elle-même

      --default-provider
          Fait du profil configuré le défaut de chacune de ses capacités

      --skip-provider
          Ignore l'étape facultative de configuration d'un fournisseur IA

      --section <SECTIONS>
          Section à configurer, option répétable ; sans elle, toutes les sections. Hors terminal, seules vault et ai s'appliquent, avec les options ci-dessus

          Valeurs possibles :
          - vault:         Emplacement du vault et fuseau horaire
          - ai:            Fournisseur IA : connexion, clé, modèles et profil par défaut
          - transcription: Transcription : moteur, langue et modèle
          - audio:         Préparation audio : débruitage vocal
          - documents:     Documents : OCR des PDF scannés et création de PDF
          - first-course:  Première année et premier cours
```

## `nemo init`

```text
Initialise un nouveau vault

Utilisation : nemo init [OPTIONS]

Options :
      --timezone <TIMEZONE>  Fuseau horaire IANA (défaut : Africa/Porto-Novo)
```

## `nemo doctor`

```text
Diagnostique l'environnement et, s'il existe, le vault

Utilisation : nemo doctor [OPTIONS]

Options :
      --full            Contrôle en plus l'empreinte de chaque original et les dossiers inconnus de la base (lecture complète des fichiers)
```

`nemo doctor` exécute toujours les contrôles système du catalogue `nemo-deps`,
même avant l'initialisation d'un vault. Si aucun vault n'existe, un statut
informatif indique que les contrôles propres au vault sont reportés et suggère
`nemo setup` ou `nemo init`. Lorsqu'un vault existe et peut être ouvert, les
contrôles internes (écriture, espace disque et SQLite) sont également exécutés.
Un vault existant mais invalide reste une erreur, mais n'empêche pas les contrôles
système de s'exécuter. En JSON, l'absence de vault est représentée par le statut
`not_configured` et ne provoque pas à elle seule un code de sortie en échec.
Avec `--full`, `nemo doctor` relit aussi chaque original actif pour comparer son
empreinte à celle de l'import (`vault_originals` : un original modifié à la main
se garde avec `nemo doc refresh <référence>`, sinon on le restaure depuis une
sauvegarde) et cherche les dossiers de ressources que la base ne connaît pas
(`vault_orphan_folders` : signe d'une base remplacée par une copie plus ancienne).
Un original absent est toujours signalé, avec la restauration depuis une
sauvegarde ou le retrait du document.
Le modèle ASR par défaut est sain lorsqu'il a été téléchargé ou vérifié par Nemo
et que ses fichiers ont gardé la taille enregistrée ; un modèle jamais vérifié
ou modifié reste un avertissement qui indique la commande
`nemo deps asr-models verify <model>`. Le profil technique par défaut
(`asr_transcribe_set`) et les artefacts qu'il exige pour le moteur par défaut
(`asr_auxiliary_silero_vad` avec whisper.cpp) sont contrôlés comme au préflight :
un set illisible ou incompatible, un artefact altéré, ou absent alors que le
modèle est installé, sont des erreurs. `asr_transcribe_sets` n'apparaît que si
la mise à niveau des anciens sets `legacy-threads-N` a eu quelque chose à faire :
un avertissement pour un set laissé tel quel, une information pour un set
aligné sur le `standard` courant.
Un outil absent est présenté selon son importance et la résolution possible pour
la plateforme : un outil optionnel n'est pas une erreur
bloquante, et les prérequis de build ne sont affichés que lorsqu'ils sont
nécessaires. Pour installer les éléments manquants, utilise
`nemo deps tools install --needed` ou `--all` après avoir consulté le plan.
Les fournisseurs IA sont diagnostiqués sans aucun appel réseau : profil retenu
pour chaque capacité (`ai_defaults`), clé de chaque connexion
(`ai_connection_<id>`), puis pour chaque profil sa clé, sa fenêtre de contexte, sa
sortie maximale et ses quotas (`ai_profile_<id>`). Ces contrôles ne sont jamais
bloquants ; `nemo config providers test <profil>` vérifie un modèle en ligne, coût
annoncé avant l'envoi.

## `nemo storage`

```text
Affiche l’occupation locale de Nemo sans modifier les données inspectées

Utilisation : nemo storage

Options :
      --root <DOSSIER>  Ajoute une racine à la recherche des vaults Nemo (répétable)
      --redact-paths    Masque tous les chemins dans le rapport
      --refresh         Recalcule les mesures au lieu de réutiliser le rapport récent en cache
```

`nemo storage` inspecte les dossiers Nemo utilisateur, les caches externes connus et les vaults
signés trouvés dans le dossier personnel, près du binaire ou sous une racine passée avec
`--root`. Il ne lit pas le contenu des fichiers inspectés. Il garde un rapport privé pendant
dix minutes; `--refresh` recalcule les mesures. `--redact-paths` remplace les chemins du rapport;
`--json` produit le rapport versionné pour les scripts. Pour chaque vault, les fichiers sont
classés par emplacement (base, originaux, extraits, dérivés, travail, sauvegardes, journaux ou
autres); le rapport précise pourquoi Nemo les conserve et, lorsqu’une commande sûre existe, la
commande qui peut libérer l’espace. Nemo ne suit pas les liens symboliques. Les liens durs sont
dédupliqués quand le système fournit une identité de fichier stable; sous Windows, le comptage
se déduplique par chemin canonique et peut donc compter deux fois un même fichier lié sous deux
chemins. Le champ JSON `allocated_bytes` vaut `null` sous Windows, où cette mesure demanderait
une API non sûre.

## `nemo deps`

```text
Télécharge et entretient les ressources de Nemo : outils, modèles ASR, débruiteurs vocaux

Utilisation : nemo deps [OPTIONS] <COMMAND>

Commandes :
  list               Vue d'ensemble : outils, modèles ASR et débruiteurs vocaux, avec leur état
  verify             Vérifie hors ligne l'intégrité de ce que Nemo a installé : outils, modèles, débruiteurs
  prune              Retire les anciennes versions et préparations des ressources gérées par Nemo
  tools              Outils externes : FFmpeg, moteurs ASR, Typst, Tesseract, Node…
  asr-models         Modèles de transcription des moteurs locaux (faster-whisper, whisper.cpp)
  voice-enhancement  Débruiteurs vocaux : modèles RNNoise et exécutable DeepFilterNet
```

`nemo deps prune` affiche les dossiers connus comme retirables et leur taille apparente.
`--yes` applique la purge après reprise d'un verrou par ressource; une ressource utilisée
par un traitement en cours reste protégée.

## `nemo deps prune`

```text
Retire les anciennes versions et préparations des ressources gérées par Nemo

Utilisation : nemo deps prune [OPTIONS]
```

## `nemo deps list`

```text
Vue d'ensemble : outils, modèles ASR et débruiteurs vocaux, avec leur état

Utilisation : nemo deps list [OPTIONS]
```

## `nemo deps verify`

```text
Vérifie hors ligne l'intégrité de ce que Nemo a installé : outils, modèles, débruiteurs

Utilisation : nemo deps verify [OPTIONS]
```

## `nemo clean`

```text
Repère ou retire les restes de travail connus de Nemo

Utilisation : nemo clean

Options :
      --level <LEVEL>              Niveau : 0 (restes d'arrêt brutal), 1 (WAV validés), 2 (reproductibles), 3 (anciens résultats IA) [défaut : 0]
      --deps                       Ajoute l'aperçu de `nemo deps prune` (appliqué avec `--yes`)
      --operation <OPERATION>      Opération IA à retirer en quarantaine (niveau 3)
      --restore-operation <ID>     Restaure le résultat d'une opération IA mise en quarantaine
      --run <RUN>                  Run de normalisation à reproduire puis mettre en quarantaine (niveau 2)
      --restore-run <ID>           Restaure un WAV L2 mis en quarantaine
      --include-paid               Autorise explicitement le retrait d'une sortie IA issue d'appels fournisseur
      --confirm-operation <ID>     Confirmation textuelle : doit répéter exactement l'identifiant de `--operation`
      --confirm-run <ID>           Confirmation textuelle : doit répéter exactement l'identifiant de `--run`
```

Sans `--yes`, `nemo clean` ne supprime rien. Le niveau 0 inventorie les temporaires dont
l'abandon est établi par les verrous et l'âge; le niveau 1 ajoute les restes audio historiques
et les WAV normalisés dont toutes les transcriptions associées sont réussies et validées. Les
WAV requis par un job en attente, en cours ou incomplet restent protégés; l'aperçu est rescanné
avant application et les empreintes sont contrôlées. `--deps` ajoute la purge gérée par
`nemo deps prune`. Le niveau 3 vise une seule opération par appel avec `--operation`; il exige
`--include-paid`, `--yes` et la répétition de l'identifiant complet avec `--confirm-operation`.
Le résultat est mis en quarantaine; son manifeste, son historique d'usage et ses checkpoints
restent disponibles. `--restore-operation ID --yes` remet le résultat en place. Le dernier
résultat terminé d'une même identité et les sorties dont le coût n'est pas connu restent protégés.
Le niveau 2 accepte un run de normalisation audio seulement si le manifeste source, les versions
FFmpeg/FFprobe, les options, le SHA et la taille d'entrée/sortie concordent après reproduction.
Le WAV part en quarantaine et se restaure avec `--restore-run ID --yes`; la quarantaine n'est pas
comptée comme espace libéré.

## `nemo deps tools`

```text
Outils externes : FFmpeg, moteurs ASR, Typst, Tesseract, Node…

Utilisation : nemo deps tools [OPTIONS] <COMMAND>

Commandes :
  list     Liste les outils, leur statut et les méthodes de résolution connues
  install  Installe les outils manquants après affichage du plan
  upgrade  Met à jour les outils installés par Nemo vers la version du catalogue
  remove   Supprime un outil installé par Nemo, ou tous (jamais un paquet système)
```

## `nemo deps tools list`

```text
Liste les outils, leur statut et les méthodes de résolution connues

Utilisation : nemo deps tools list [OPTIONS]
```

## `nemo deps tools install`

```text
Installe les outils manquants après affichage du plan

Utilisation : nemo deps tools install [OPTIONS] [OUTIL]...

Arguments :
  [OUTIL]...  Outils à installer, avec leurs prérequis (identifiants de `nemo deps tools list --json`, par exemple typst ou tesseract)

Options :
      --needed          Installe les outils requis par les fonctionnalités disponibles
      --all             Installe aussi les outils optionnels
```

## `nemo deps tools upgrade`

```text
Met à jour les outils installés par Nemo vers la version du catalogue

Utilisation : nemo deps tools upgrade [OPTIONS] [RESOURCES]...

Arguments :
  [RESOURCES]...  Outils à mettre à jour ; tous ceux installés par Nemo si omis
```

## `nemo deps tools remove`

```text
Supprime un outil installé par Nemo, ou tous (jamais un paquet système)

Utilisation : nemo deps tools remove [OPTIONS] [RESOURCE]

Arguments :
  [RESOURCE]  Identifiant de l'outil, tel qu'affiché par `nemo deps tools list --json`

Options :
      --all             Supprime tous les outils installés par Nemo (modèles et débruiteurs restent)
```

## `nemo deps asr-models`

```text
Modèles de transcription des moteurs locaux (faster-whisper, whisper.cpp)

Utilisation : nemo deps asr-models [OPTIONS] <COMMAND>

Commandes :
  list      Liste les modèles logiques d'un moteur, l'état de leurs artefacts et ceux qu'ils partagent
  show      Affiche les métadonnées et le chemin résolu d'un modèle
  download  Télécharge un modèle depuis sa révision Hugging Face épinglée et vérifie chaque fichier
  verify    Vérifie en ligne les SHA-256 de l'artefact installé contre sa révision épinglée, puis sa structure ; enregistre un modèle encore inconnu. silero-vad est vérifié hors ligne contre l'empreinte épinglée dans Nemo
  remove    Supprime un modèle ASR installé, après confirmation ; le dernier modèle whisper.cpp emmène silero-vad
```

## `nemo deps asr-models list`

```text
Liste les modèles logiques d'un moteur, l'état de leurs artefacts et ceux qu'ils partagent

Utilisation : nemo deps asr-models list [OPTIONS]

Options :
      --engine <ENGINE>  Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
```

## `nemo deps asr-models show`

```text
Affiche les métadonnées et le chemin résolu d'un modèle

Utilisation : nemo deps asr-models show [OPTIONS] <MODEL>

Arguments :
  <MODEL>  Modèle logique (tiny, base, small, medium ou large-v3), ou silero-vad, le VAD partagé des modèles whisper.cpp

Options :
      --engine <ENGINE>  Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
```

## `nemo deps asr-models download`

```text
Télécharge un modèle depuis sa révision Hugging Face épinglée et vérifie chaque fichier

Utilisation : nemo deps asr-models download [OPTIONS] <MODEL>

Arguments :
  <MODEL>  Modèle logique (tiny, base, small, medium ou large-v3), ou silero-vad, le VAD partagé des modèles whisper.cpp

Options :
      --engine <ENGINE>  Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
```

## `nemo deps asr-models verify`

```text
Vérifie en ligne les SHA-256 de l'artefact installé contre sa révision épinglée, puis sa structure ; enregistre un modèle encore inconnu. silero-vad est vérifié hors ligne contre l'empreinte épinglée dans Nemo

Utilisation : nemo deps asr-models verify [OPTIONS] <MODEL>

Arguments :
  <MODEL>  Modèle logique (tiny, base, small, medium ou large-v3), ou silero-vad, le VAD partagé des modèles whisper.cpp

Options :
      --engine <ENGINE>  Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
```

## `nemo deps asr-models remove`

```text
Supprime un modèle ASR installé, après confirmation ; le dernier modèle whisper.cpp emmène silero-vad

Utilisation : nemo deps asr-models remove [OPTIONS] <MODEL>

Arguments :
  <MODEL>  Modèle logique (tiny, base, small, medium ou large-v3), ou silero-vad, le VAD partagé des modèles whisper.cpp

Options :
      --engine <ENGINE>  Moteur ciblé : faster-whisper ou whisper.cpp ; sinon moteur par défaut
```

## `nemo deps voice-enhancement`

```text
Débruiteurs vocaux : modèles RNNoise et exécutable DeepFilterNet

Utilisation : nemo deps voice-enhancement [OPTIONS] <COMMAND>

Commandes :
  list     Affiche l'état des débruiteurs vocaux et de leurs ressources
  install  Installe ou met à jour les ressources d'un débruiteur (téléchargements épinglés et vérifiés)
  remove   Supprime les ressources d'un débruiteur installées par Nemo
```

## `nemo deps voice-enhancement list`

```text
Affiche l'état des débruiteurs vocaux et de leurs ressources

Utilisation : nemo deps voice-enhancement list [OPTIONS]
```

## `nemo deps voice-enhancement install`

```text
Installe ou met à jour les ressources d'un débruiteur (téléchargements épinglés et vérifiés)

Utilisation : nemo deps voice-enhancement install [OPTIONS] <METHOD>

Arguments :
  <METHOD>
          Débruiteur : rnnoise ou deep-filter

          Valeurs possibles :
          - rnnoise:     RNNoise, par le filtre arnndn de FFmpeg
          - deep-filter: DeepFilterNet3, par l'exécutable deep-filter

Options :
      --managed
          Installe la copie épinglée de Nemo même si un deep-filter du système est déjà présent (deep-filter seulement)
```

## `nemo deps voice-enhancement remove`

```text
Supprime les ressources d'un débruiteur installées par Nemo

Utilisation : nemo deps voice-enhancement remove [OPTIONS] <METHOD>

Arguments :
  <METHOD>
          Débruiteur : rnnoise ou deep-filter

          Valeurs possibles :
          - rnnoise:     RNNoise, par le filtre arnndn de FFmpeg
          - deep-filter: DeepFilterNet3, par l'exécutable deep-filter
```

## `nemo config`

```text
Configure Nemo : ASR, audio, PDF, fournisseurs IA, defaults et vault

Utilisation : nemo config [OPTIONS] <COMMAND>

Commandes :
  show       Affiche la configuration du vault courant (`nemo-vault.toml`)
  asr        Configure toute la transcription : moteur, langue, moteurs locaux et moteur distant
  audio      Configure la préparation audio : profil de normalisation et débruitage vocal par défaut
  pdf        Configure les documents PDF : thèmes Typst
  defaults   Consulte et modifie les choix par défaut, séparés du contexte courant
  providers  Gère les profils LLM dans la configuration utilisateur, hors du vault
```

## `nemo config show`

```text
Affiche la configuration du vault courant (`nemo-vault.toml`)

Utilisation : nemo config show [OPTIONS]
```

## `nemo config asr`

```text
Configure toute la transcription : moteur, langue, moteurs locaux et moteur distant

Utilisation : nemo config asr [OPTIONS] <COMMAND>

Commandes :
  show            Affiche toute la configuration ASR effective : moteur, langue, moteurs locaux et distant
  engine          Choisit le moteur de transcription par défaut
  set-language    Définit la langue parlée, commune à tous les moteurs
  local           Configure les moteurs locaux : modèles, profils techniques, délai et exécutable
  remote          Configure le moteur distant : profil fournisseur et découpage de l'audio
  course-profile  Profil ASR d'un cours : langue, prompt et lexique propres au cours
```

## `nemo config asr show`

```text
Affiche toute la configuration ASR effective : moteur, langue, moteurs locaux et distant

Utilisation : nemo config asr show [OPTIONS]
```

## `nemo config asr engine`

```text
Choisit le moteur de transcription par défaut

Utilisation : nemo config asr engine [OPTIONS] <COMMAND>

Commandes :
  show  Affiche le moteur par défaut et sa compatibilité avec le set actif
  set   Sélectionne faster-whisper, whisper.cpp ou remote
```

## `nemo config asr engine show`

```text
Affiche le moteur par défaut et sa compatibilité avec le set actif

Utilisation : nemo config asr engine show [OPTIONS]
```

## `nemo config asr engine set`

```text
Sélectionne faster-whisper, whisper.cpp ou remote

Utilisation : nemo config asr engine set [OPTIONS] <ENGINE>

Arguments :
  <ENGINE>  Moteur : faster-whisper, whisper.cpp ou remote (transcription par un profil fournisseur)
```

## `nemo config asr set-language`

```text
Définit la langue parlée, commune à tous les moteurs

Utilisation : nemo config asr set-language [OPTIONS] <LANGUAGE>

Arguments :
  <LANGUAGE>  auto (détection) ou code de langue ISO de deux ou trois lettres (fr, en…)
```

## `nemo config asr local`

```text
Configure les moteurs locaux : modèles, profils techniques, délai et exécutable

Utilisation : nemo config asr local [OPTIONS] <COMMAND>

Commandes :
  show                     Affiche la configuration des moteurs locaux et l'état du modèle par défaut
  set-model                Choisit le modèle logique par défaut des moteurs locaux
  transcribe-set           Gère les profils techniques versionnés de transcription (threads, décodage)
  set-engine               Choisit le moteur local (celui de `transcribe --engine local` quand le moteur par défaut est distant)
  set-timeout              Définit le délai maximal d'une transcription locale
  set-whisper-cpp-program  Définit l'exécutable whisper.cpp à lancer
```

## `nemo config asr local show`

```text
Affiche la configuration des moteurs locaux et l'état du modèle par défaut

Utilisation : nemo config asr local show [OPTIONS]
```

## `nemo config asr local set-model`

```text
Choisit le modèle logique par défaut des moteurs locaux

Utilisation : nemo config asr local set-model [OPTIONS] <MODEL>

Arguments :
  <MODEL>  Modèle logique : tiny, base, small, medium ou large-v3 (pour le moteur par défaut)
```

## `nemo config asr local transcribe-set`

```text
Gère les profils techniques versionnés de transcription (threads, décodage)

Utilisation : nemo config asr local transcribe-set [OPTIONS] <COMMAND>

Commandes :
  list         Liste le profil intégré et les profils personnalisés
  show         Affiche un profil complet
  clone        Clone un profil existant vers un nouvel identifiant utilisateur
  validate     Valide un profil et sa compatibilité avec le moteur demandé ou actif
  set-default  Sélectionne le profil technique par défaut
  export       Exporte un profil vers un nouveau fichier TOML
  import       Importe un profil TOML sans écraser un profil existant
```

## `nemo config asr local transcribe-set list`

```text
Liste le profil intégré et les profils personnalisés

Utilisation : nemo config asr local transcribe-set list [OPTIONS]
```

## `nemo config asr local transcribe-set show`

```text
Affiche un profil complet

Utilisation : nemo config asr local transcribe-set show [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil de transcription
```

## `nemo config asr local transcribe-set clone`

```text
Clone un profil existant vers un nouvel identifiant utilisateur

Utilisation : nemo config asr local transcribe-set clone [OPTIONS] <SOURCE> <ID>

Arguments :
  <SOURCE>  Identifiant du profil à copier
  <ID>      Identifiant du nouveau profil
```

## `nemo config asr local transcribe-set validate`

```text
Valide un profil et sa compatibilité avec le moteur demandé ou actif

Utilisation : nemo config asr local transcribe-set validate [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil de transcription

Options :
      --engine <ENGINE>  Moteur à vérifier : faster-whisper ou whisper.cpp ; sinon moteur par défaut
```

## `nemo config asr local transcribe-set set-default`

```text
Sélectionne le profil technique par défaut

Utilisation : nemo config asr local transcribe-set set-default [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil, compatible avec le moteur par défaut
```

## `nemo config asr local transcribe-set export`

```text
Exporte un profil vers un nouveau fichier TOML

Utilisation : nemo config asr local transcribe-set export [OPTIONS] <ID> <OUTPUT>

Arguments :
  <ID>      Identifiant du profil à exporter
  <OUTPUT>  Chemin du fichier TOML à créer
```

## `nemo config asr local transcribe-set import`

```text
Importe un profil TOML sans écraser un profil existant

Utilisation : nemo config asr local transcribe-set import [OPTIONS] <INPUT>

Arguments :
  <INPUT>  Fichier TOML du profil à importer
```

## `nemo config asr local set-engine`

```text
Choisit le moteur local (celui de `transcribe --engine local` quand le moteur par défaut est distant)

Utilisation : nemo config asr local set-engine [OPTIONS] <ENGINE>

Arguments :
  <ENGINE>  Moteur local : faster-whisper ou whisper.cpp
```

Quand le moteur par défaut est local, il devient ce moteur ; quand il est
distant, ce réglage désigne le moteur de `nemo transcribe --engine local`.

## `nemo config asr local set-timeout`

```text
Définit le délai maximal d'une transcription locale

Utilisation : nemo config asr local set-timeout [OPTIONS] <SECONDS>

Arguments :
  <SECONDS>  Délai en secondes (1 à 86400)
```

## `nemo config asr local set-whisper-cpp-program`

```text
Définit l'exécutable whisper.cpp à lancer

Utilisation : nemo config asr local set-whisper-cpp-program [OPTIONS] <PROGRAM>

Arguments :
  <PROGRAM>  Nom ou chemin de l'exécutable (whisper-cli par défaut)
```

## `nemo config asr remote`

```text
Configure le moteur distant : profil fournisseur et découpage de l'audio

Utilisation : nemo config asr remote [OPTIONS] <COMMAND>

Commandes :
  show                 Affiche le profil de transcription résolu, son modèle et la durée des morceaux
  set-provider         Choisit le profil fournisseur de transcription (défaut de la capacité `transcription`)
  set-segment-seconds  Définit la durée des morceaux d'audio envoyés au fournisseur
```

## `nemo config asr remote show`

```text
Affiche le profil de transcription résolu, son modèle et la durée des morceaux

Utilisation : nemo config asr remote show [OPTIONS]
```

## `nemo config asr remote set-provider`

```text
Choisit le profil fournisseur de transcription (défaut de la capacité `transcription`)

Utilisation : nemo config asr remote set-provider [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant d'un profil qui déclare la capacité transcription
```

## `nemo config asr remote set-segment-seconds`

```text
Définit la durée des morceaux d'audio envoyés au fournisseur

Utilisation : nemo config asr remote set-segment-seconds [OPTIONS] <SECONDS>

Arguments :
  <SECONDS>  Durée en secondes (60 à 1800)
```

## `nemo config asr course-profile`

```text
Profil ASR d'un cours : langue, prompt et lexique propres au cours

Utilisation : nemo config asr course-profile [OPTIONS] <COMMAND>

Commandes :
  set    Modifie les champs fournis du profil ASR persistant d'un cours
  reset  Efface le profil ASR du cours explicite ou du cours courant
```

## `nemo config asr course-profile set`

```text
Modifie les champs fournis du profil ASR persistant d'un cours

Utilisation : nemo config asr course-profile set [OPTIONS] [REFERENCE]

Arguments :
  [REFERENCE]  Cours cible ; à défaut, cours courant ou cours unique de l'année active

Options :
      --language <LANGUAGE>  Langue prioritaire unique du cours : auto, fr, en, pt, etc
      --clear-language       Efface la langue du cours et rétablit l'héritage global
      --prompt <PROMPT>      Contexte permanent du prompt initial de Whisper. Avec le set `standard`, faster-whisper ne l'applique qu'aux 30 premières secondes de parole, whisper.cpp ne le reçoit pas, et le moteur distant ne reçoit que le lexique
      --clear-prompt         Efface le prompt permanent
      --lexicon <LEXICON>    Fichier UTF-8 contenant un terme du lexique par ligne
      --clear-lexicon        Efface le lexique permanent
```

## `nemo config asr course-profile reset`

```text
Efface le profil ASR du cours explicite ou du cours courant

Utilisation : nemo config asr course-profile reset [OPTIONS] [REFERENCE]

Arguments :
  [REFERENCE]  Cours cible ; à défaut, cours courant ou cours unique de l'année active
```

## `nemo config audio`

```text
Configure la préparation audio : profil de normalisation et débruitage vocal par défaut

Utilisation : nemo config audio [OPTIONS] <COMMAND>

Commandes :
  show               Affiche le profil audio, le débruitage par défaut et l'état de ses ressources
  set-profile        Choisit le profil de normalisation appliqué sans `--enhance`
  voice-enhancement  Débruitage vocal : débruiteur appliqué par défaut et réglages de chaque débruiteur
```

## `nemo config audio show`

```text
Affiche le profil audio, le débruitage par défaut et l'état de ses ressources

Utilisation : nemo config audio show [OPTIONS]
```

## `nemo config audio set-profile`

```text
Choisit le profil de normalisation appliqué sans `--enhance`

Utilisation : nemo config audio set-profile [OPTIONS] <PROFILE>

Arguments :
  <PROFILE>  Profil : minimal, speech ou lecture-room [valeurs possibles : minimal, speech, lecture-room]
```

## `nemo config audio voice-enhancement`

```text
Débruitage vocal : débruiteur appliqué par défaut et réglages de chaque débruiteur

Utilisation : nemo config audio voice-enhancement [OPTIONS] <COMMAND>

Commandes :
  show         Affiche le débruiteur par défaut et les réglages de chaque débruiteur
  set          Choisit le débruiteur appliqué à chaque normalisation ; none le désactive
  rnnoise      Règle RNNoise ; sans option, affiche ses réglages
  deep-filter  Règle DeepFilterNet3 ; sans option, affiche ses réglages
```

## `nemo config audio voice-enhancement show`

```text
Affiche le débruiteur par défaut et les réglages de chaque débruiteur

Utilisation : nemo config audio voice-enhancement show [OPTIONS]
```

## `nemo config audio voice-enhancement set`

```text
Choisit le débruiteur appliqué à chaque normalisation ; none le désactive

Utilisation : nemo config audio voice-enhancement set [OPTIONS] <METHOD>

Arguments :
  <METHOD>
          Débruiteur : none, rnnoise ou deep-filter

          Valeurs possibles :
          - none:        Aucun débruiteur neuronal : réduction de bruit du profil audio
          - rnnoise:     RNNoise, par le filtre arnndn de FFmpeg
          - deep-filter: DeepFilterNet3, par l'exécutable deep-filter
```

## `nemo config audio voice-enhancement rnnoise`

```text
Règle RNNoise ; sans option, affiche ses réglages

Utilisation : nemo config audio voice-enhancement rnnoise [OPTIONS]

Options :
      --model <MODEL>          Modèle : std (Xiph), sh, bd, cb, lq ou mp (Gregor Richards) [valeurs possibles : std, sh, bd, cb, lq, mp]
      --mix-percent <PERCENT>  Part du signal débruité dans la sortie, de 1 à 100 %
```

## `nemo config audio voice-enhancement deep-filter`

```text
Règle DeepFilterNet3 ; sans option, affiche ses réglages

Utilisation : nemo config audio voice-enhancement deep-filter [OPTIONS]

Options :
      --attenuation-limit-db <DB>  Réduction maximale du bruit, de 1 à 100 dB (100 : sans limite)
      --post-filter <BOOL>         Post-filtre qui atténue davantage les trames bruitées : true ou false [valeurs possibles : true, false]
```

## `nemo config pdf`

```text
Configure les documents PDF : thèmes Typst

Utilisation : nemo config pdf [OPTIONS] <COMMAND>

Commandes :
  theme  Gère les thèmes Typst stockés dans la configuration utilisateur
```

## `nemo config pdf theme`

```text
Gère les thèmes Typst stockés dans la configuration utilisateur

Utilisation : nemo config pdf theme [OPTIONS] <COMMAND>

Commandes :
  list      Liste les thèmes installés
  init      Crée un nouveau thème de départ sans écraser un thème existant
  validate  Valide le thème et compile un document de fixture complet
  demo      Génère un PDF de démonstration avec toutes les catégories et données Typst
```

## `nemo config pdf theme list`

```text
Liste les thèmes installés

Utilisation : nemo config pdf theme list [OPTIONS]
```

## `nemo config pdf theme init`

```text
Crée un nouveau thème de départ sans écraser un thème existant

Utilisation : nemo config pdf theme init [OPTIONS] <NAME>

Arguments :
  <NAME>  Nom du thème à créer (ASCII alphanumérique, `-` et `_`)
```

## `nemo config pdf theme validate`

```text
Valide le thème et compile un document de fixture complet

Utilisation : nemo config pdf theme validate [OPTIONS] <NAME>

Arguments :
  <NAME>  Nom du thème installé
```

## `nemo config pdf theme demo`

```text
Génère un PDF de démonstration avec toutes les catégories et données Typst

Utilisation : nemo config pdf theme demo [OPTIONS] [NAME]

Arguments :
  [NAME]  Thème installé à prévisualiser ; absent, le renderer intégré est utilisé

Options :
      --output <OUTPUT>  Chemin du PDF à créer ; sans cette option, un nom Nemo est choisi
      --open             Ouvre le PDF après sa création
```

## `nemo config defaults`

```text
Consulte et modifie les choix par défaut, séparés du contexte courant

Utilisation : nemo config defaults [OPTIONS] <COMMAND>

Commandes :
  show    Affiche les valeurs configurées et le fournisseur effectif (ou l'ambiguïté)
  list    Liste les clés prises en charge, leurs types et leurs contraintes
  set     Définit un default (voir `nemo config defaults list`)
  add     Ajoute des éléments à un default qui est une liste (mots, événements)
  remove  Retire des éléments d'un default qui est une liste
  reset   Efface un default ; sans clé, efface toute la table
```

## `nemo config defaults show`

```text
Affiche les valeurs configurées et le fournisseur effectif (ou l'ambiguïté)

Utilisation : nemo config defaults show [OPTIONS]
```

## `nemo config defaults list`

```text
Liste les clés prises en charge, leurs types et leurs contraintes

Utilisation : nemo config defaults list [OPTIONS]
```

Cette commande fonctionne sans vault initialisé et affiche les clés modifiables,
leurs types, les valeurs autorisées et les contraintes. Les clés `digest.model`
et `digest.max_output_tokens` y sont signalées comme obsolètes et non modifiables.

## `nemo config defaults set`

```text
Définit un default (voir `nemo config defaults list`)

Utilisation : nemo config defaults set [OPTIONS] <KEY> <VALUE>

Arguments :
  <KEY>    Clé à définir (voir `nemo config defaults list`)
  <VALUE>  Valeur, validée selon le type et les contraintes de la clé
```

## `nemo config defaults add`

```text
Ajoute des éléments à un default qui est une liste (mots, événements)

Utilisation : nemo config defaults add [OPTIONS] <KEY> <ITEMS>...

Arguments :
  <KEY>       Clé de liste (voir `nemo config defaults list`, types « liste »)
  <ITEMS>...  Éléments à ajouter ; la liste livrée sert de base tant que la clé n'est pas réglée
```

Valable pour toute clé de type « liste » : `notifications.events` et
`transcript.hesitations` (les mots retirés d'une transcription). Un élément déjà
présent est signalé et ne change rien ; un mot invalide est nommé et rien n'est
enregistré. Une virgule sépare plusieurs mots d'un même argument.

## `nemo config defaults remove`

```text
Retire des éléments d'un default qui est une liste

Utilisation : nemo config defaults remove [OPTIONS] <KEY> <ITEMS>...

Arguments :
  <KEY>       Clé de liste (voir `nemo config defaults list`, types « liste »)
  <ITEMS>...  Éléments à retirer
```

Un élément absent de la liste est signalé et ne change rien. La liste de
`transcript.hesitations` peut rester vide (aucun mot n'est alors retiré) ;
`nemo config defaults reset transcript.hesitations` rétablit la liste livrée.

## `nemo config defaults reset`

```text
Efface un default ; sans clé, efface toute la table

Utilisation : nemo config defaults reset [OPTIONS] [KEY]

Arguments :
  [KEY]  Clé à effacer ; absente, toutes les valeurs sont effacées
```

## `nemo config providers`

```text
Gère les profils LLM dans la configuration utilisateur, hors du vault

Utilisation : nemo config providers [OPTIONS] <COMMAND>

Commandes :
  list                    Liste les profils sans tester leur connectivité
  inspect                 Inspecte le contrat de capacités complet d'un profil
  add                     Ajoute ou met à jour un profil fournisseur
  remove                  Supprime un profil ; sa clé reste dans le trousseau, et la commande le signale, sauf avec --with-credential
  models                  Liste les modèles visibles avec une clé et ce que le fournisseur en publie (contexte, sortie, capacités), sans rien générer ni consommer de quota
  test                    Vérifie qu'un modèle répond comme Nemo l'attend, par une requête minimale ; le coût est annoncé avant tout envoi (--yes l'accepte sans question)
  refresh                 Relit la liste des modèles et teste les modèles configurés, puis propose les mises à jour ; une valeur choisie à la main n'est jamais remplacée
  connections             Connexions partagées : une adresse et une clé communes à plusieurs profils
  defaults                Consulte et choisit le profil par défaut de chaque capacité
  set-capabilities        Remplace les capacités déclarées d'un profil
  set-fallbacks           Définit les profils alternatifs dans l'ordre ; sans --fallback, efface la chaîne
  set-context-limit       Modifie la limite de contexte déclarée sans remplacer les autres réglages du profil
  set-pricing             Déclare le tarif du modèle pour calculer le coût dans `nemo ai usage` ; Nemo n'en connaît aucun
  set-model-limits        Déclare les capacités techniques du modèle associé au profil
  set-tokenizer           Configure le décompte des jetons et ses métadonnées locales pour un fournisseur
  set-request-accounting  Configure les surcoûts en jetons ajoutés par le format de requête
  set-budget-ratios       Modifie les ratios de budget one-shot/Map-Reduce du profil, communs à toutes les opérations IA
  set-runtime             Configure les limites RPM/TPM/RPD, la concurrence et le cooldown d'un profil
  set-retry               Configure les nouvelles tentatives d'un profil après une erreur transitoire (délai dépassé, transport, HTTP 408/425/429/500/502/503/504/529)
  set-credential          Enregistre un identifiant dans le trousseau système via une saisie masquée
  credential-status       Vérifie la disponibilité de l'identifiant sans afficher sa valeur
  remove-credential       Supprime l'identifiant d'un profil du trousseau système
  rebind-credential       Garde la clé déjà enregistrée pour l'adresse actuelle du profil, après confirmation
  remove-all-credentials  Supprime du trousseau toutes les clés de Nemo (profils, connexions, clés restées sans propriétaire), après un aperçu et une confirmation (--yes hors terminal)
```

## `nemo config providers list`

```text
Liste les profils sans tester leur connectivité

Utilisation : nemo config providers list [OPTIONS]
```

## `nemo config providers inspect`

```text
Inspecte le contrat de capacités complet d'un profil

Utilisation : nemo config providers inspect [OPTIONS] <PROVIDER>

Arguments :
  <PROVIDER>  Identifiant du profil (casse ignorée)
```

## `nemo config providers add`

```text
Ajoute ou met à jour un profil fournisseur

Utilisation : nemo config providers add [OPTIONS] --model <MODEL> <ID>

Arguments :
  <ID>  Identifiant local stable (par exemple openai-main ou ollama-local)

Options :
      --kind <KIND>
          Type : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp ; facultatif avec --connection, qui le fixe
      --model <MODEL>
          Identifiant exact du modèle sur le fournisseur choisi
      --connection <CONNECTION>
          Connexion partagée dont le profil reprend l'adresse et la clé (voir `nemo config providers connections`)
      --base-url <BASE_URL>
          URL racine facultative ; utile pour les API compatibles OpenAI et les serveurs locaux. Omise, celle du profil existant de même type
      --allow-insecure-http
          Autorise HTTP non chiffré pour cet endpoint distant de confiance. Omise, l'autorisation du profil existant reste tant que son type et son adresse ne changent pas [alias : --force-http]
      --https-only
          Retire l'autorisation HTTP non chiffré du profil existant : HTTPS redevient obligatoire
      --api-key-env <API_KEY_ENV>
          Nom de variable d'environnement contenant la clé API, jamais la clé elle-même. Omise, celle du profil existant reste tant que son type et son adresse ne changent pas
      --no-api-key-env
          Retire la variable d'environnement du profil existant : seule la clé du trousseau sert
      --timeout-seconds <TIMEOUT_SECONDS>
          Délai maximal en secondes (1 à 1800) ; sans elle, celui du profil existant, sinon le défaut de Nemo
      --max-context-tokens <MAX_CONTEXT_TOKENS>
          Taille de contexte maximale déclarée pour ce modèle
      --max-supported-output-tokens <MAX_SUPPORTED_OUTPUT_TOKENS>
          Capacité maximale de sortie déclarée par le fournisseur pour ce modèle
      --temperature <TEMPERATURE>
          Température (0 à 2) ; sans elle, celle du profil existant, sinon le défaut de Nemo
      --capability <CAPABILITIES>
          Capacité déclarée : text_generation, decision, transcription ou embeddings ; option répétable. Sans elle, les capacités d'un profil existant de même modèle sont conservées, sinon text_generation
      --default
          Définit ce profil comme fournisseur par défaut de chacune de ses capacités
```

## `nemo config providers remove`

```text
Supprime un profil ; sa clé reste dans le trousseau, et la commande le signale, sauf avec --with-credential

Utilisation : nemo config providers remove [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --with-credential  Retire aussi la clé propre du profil du trousseau
```

## `nemo config providers models`

```text
Liste les modèles visibles avec une clé et ce que le fournisseur en publie (contexte, sortie, capacités), sans rien générer ni consommer de quota

Utilisation : nemo config providers models [OPTIONS]

Options :
      --connection <CONNECTION>    Connexion partagée dont l'adresse et la clé sont utilisées
      --profile <PROFILE>          Profil dont l'adresse et la clé sont utilisées
      --kind <KIND>                Type de fournisseur, sans rien enregistrer : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp
      --base-url <BASE_URL>        URL racine, avec --kind ; sinon l'URL du type
      --allow-insecure-http        Autorise HTTP non chiffré pour cet endpoint distant de confiance, avec --kind [alias : --force-http]
      --api-key-env <API_KEY_ENV>  Variable d'environnement contenant la clé API, avec --kind
      --capability <CAPABILITY>    Ne garde que les modèles qui peuvent remplir cette capacité (annoncée ou à vérifier) : text_generation, decision, transcription ou embeddings
      --search <SEARCH>            Ne garde que les modèles dont l'identifiant contient ce texte (casse ignorée)
```

## `nemo config providers test`

```text
Vérifie qu'un modèle répond comme Nemo l'attend, par une requête minimale ; le coût est annoncé avant tout envoi (--yes l'accepte sans question)

Utilisation : nemo config providers test [OPTIONS] [ID]

Arguments :
  [ID]  Profil à tester : son modèle, son adresse, sa clé et ses capacités

Options :
      --connection <CONNECTION>    Connexion partagée dont l'adresse et la clé sont utilisées
      --profile <PROFILE>          Profil dont l'adresse et la clé sont utilisées
      --kind <KIND>                Type de fournisseur, sans rien enregistrer : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp
      --base-url <BASE_URL>        URL racine, avec --kind ; sinon l'URL du type
      --allow-insecure-http        Autorise HTTP non chiffré pour cet endpoint distant de confiance, avec --kind [alias : --force-http]
      --api-key-env <API_KEY_ENV>  Variable d'environnement contenant la clé API, avec --kind
      --model <MODELS>             Modèle à tester ; option répétable. Obligatoire avec --connection ou --kind
      --capability <CAPABILITIES>  Capacité à tester ; option répétable. Par défaut, celles du profil, sinon text_generation (le même test vaut pour decision)
```

## `nemo config providers refresh`

```text
Relit la liste des modèles et teste les modèles configurés, puis propose les mises à jour ; une valeur choisie à la main n'est jamais remplacée

Utilisation : nemo config providers refresh [OPTIONS]

Options :
      --connection <CONNECTION>  Rafraîchit les profils de cette connexion
      --kind <KIND>              Rafraîchit tous les profils de ce type : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp
      --profile <PROFILES>       Rafraîchit ce profil ; option répétable. Sans cible, tous les profils
      --no-probe                 Relit seulement la liste des modèles : aucun test, aucun coût
      --remove-missing           Retire sans question les profils dont la disparition du modèle est confirmée, par la liste ou par un test ; les autres sont demandés un par un dans un terminal (--yes ne retire rien)
```

## `nemo config providers connections`

```text
Connexions partagées : une adresse et une clé communes à plusieurs profils

Utilisation : nemo config providers connections [OPTIONS] <COMMAND>

Commandes :
  list               Liste les connexions, l'état de leur clé et les profils qui les utilisent
  add                Ajoute ou met à jour une connexion ; ses profils reprennent sa nouvelle adresse, après confirmation (ou --yes) quand elle change
  remove             Supprime une connexion qu'aucun profil n'utilise, avec sa clé du trousseau
  set-credential     Enregistre la clé de la connexion dans le trousseau, par saisie masquée
  remove-credential  Supprime la clé de la connexion du trousseau
  rebind-credential  Garde la clé déjà enregistrée pour l'adresse actuelle de la connexion, après confirmation
  attach             Rattache des profils à la connexion : ils utilisent son adresse et sa clé
  detach             Détache des profils de leur connexion ; chacun garde son adresse et une clé propre valable pour elle
```

## `nemo config providers connections list`

```text
Liste les connexions, l'état de leur clé et les profils qui les utilisent

Utilisation : nemo config providers connections list [OPTIONS]
```

## `nemo config providers connections add`

```text
Ajoute ou met à jour une connexion ; ses profils reprennent sa nouvelle adresse, après confirmation (ou --yes) quand elle change

Utilisation : nemo config providers connections add [OPTIONS] --kind <KIND> <ID>

Arguments :
  <ID>  Identifiant local stable (par exemple google ou ollama-local)

Options :
      --kind <KIND>                Type : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp
      --base-url <BASE_URL>        URL racine ; obligatoire pour openai-compatible, sinon l'URL du type. Omise, celle de la connexion existante de même type
      --allow-insecure-http        Autorise HTTP non chiffré pour cet endpoint distant de confiance. Omise, l'autorisation de la connexion existante reste tant que son adresse ne change pas [alias : --force-http]
      --https-only                 Retire l'autorisation HTTP non chiffré de la connexion : HTTPS redevient obligatoire
      --api-key-env <API_KEY_ENV>  Nom de variable d'environnement contenant la clé API, jamais la clé elle-même. Omise, celle de la connexion existante reste tant que son adresse ne change pas
      --no-api-key-env             Retire la variable d'environnement de la connexion : seule la clé du trousseau sert
```

Avec `--json`, le résultat porte aussi `retargeted_profiles`, `target_changes`, `credential_cleanup`, `next_step` et `next_step_advice` ; `connections attach` porte `target_changes` et `dropped_transport`. Leur forme est décrite dans [llm-providers.md](llm-providers.md).

## `nemo config providers connections remove`

```text
Supprime une connexion qu'aucun profil n'utilise, avec sa clé du trousseau

Utilisation : nemo config providers connections remove [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant de la connexion
```

## `nemo config providers connections set-credential`

```text
Enregistre la clé de la connexion dans le trousseau, par saisie masquée

Utilisation : nemo config providers connections set-credential [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant de la connexion

Options :
      --from-profile <FROM_PROFILE>  Reprend la clé déjà enregistrée pour ce profil, s'il vise la même adresse, sans la ressaisir
```

## `nemo config providers connections remove-credential`

```text
Supprime la clé de la connexion du trousseau

Utilisation : nemo config providers connections remove-credential [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant de la connexion
```

## `nemo config providers connections rebind-credential`

```text
Garde la clé déjà enregistrée pour l'adresse actuelle de la connexion, après confirmation

Utilisation : nemo config providers connections rebind-credential [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant de la connexion
```

Une clé saisie pour une autre adresse ne part vers l'adresse actuelle qu'avec
un accord explicite (question, ou `--yes`). Voir
[Chaque clé reste liée à son adresse](./llm-providers.md#chaque-clé-reste-liée-à-son-adresse).

## `nemo config providers connections attach`

```text
Rattache des profils à la connexion : ils utilisent son adresse et sa clé

Utilisation : nemo config providers connections attach [OPTIONS] <ID> <PROFILES>...

Arguments :
  <ID>           Identifiant de la connexion
  <PROFILES>...  Profils à rattacher, du même type que la connexion
```

## `nemo config providers connections detach`

```text
Détache des profils de leur connexion ; chacun garde son adresse et une clé propre valable pour elle

Utilisation : nemo config providers connections detach [OPTIONS] <PROFILES>...

Arguments :
  <PROFILES>...
          Profils à détacher

Options :
      --key <KEY>
          Clé que garde chaque profil quand la sienne et celle de la connexion valent et diffèrent ; sans elle, la question est posée, ou la commande s'arrête hors terminal

          Valeurs possibles :
          - own:        Sa clé propre, liée à l'adresse qu'il garde même si elle a été saisie pour une autre
          - connection: La clé de la connexion, recopiée dans son entrée propre
```

## `nemo config providers defaults`

```text
Consulte et choisit le profil par défaut de chaque capacité

Utilisation : nemo config providers defaults [OPTIONS] <COMMAND>

Commandes :
  show   Affiche, pour chaque capacité, le profil par défaut et l'origine du choix
  set    Fait d'un profil le défaut d'une capacité qu'il déclare
  clear  Retire le défaut d'une capacité
```

## `nemo config providers defaults show`

```text
Affiche, pour chaque capacité, le profil par défaut et l'origine du choix

Utilisation : nemo config providers defaults show [OPTIONS]
```

## `nemo config providers defaults set`

```text
Fait d'un profil le défaut d'une capacité qu'il déclare

Utilisation : nemo config providers defaults set [OPTIONS] <CAPABILITY> <ID>

Arguments :
  <CAPABILITY>  Capacité : text_generation, decision, transcription ou embeddings
  <ID>          Identifiant du profil fournisseur
```

## `nemo config providers defaults clear`

```text
Retire le défaut d'une capacité

Utilisation : nemo config providers defaults clear [OPTIONS] <CAPABILITY>

Arguments :
  <CAPABILITY>  Capacité : text_generation, decision, transcription ou embeddings
```

## `nemo config providers set-capabilities`

```text
Remplace les capacités déclarées d'un profil

Utilisation : nemo config providers set-capabilities [OPTIONS] --capability <CAPABILITIES> <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --capability <CAPABILITIES>  Capacité : text_generation, decision, transcription ou embeddings ; option répétable
```

## `nemo config providers set-fallbacks`

```text
Définit les profils alternatifs dans l'ordre ; sans --fallback, efface la chaîne

Utilisation : nemo config providers set-fallbacks [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --fallback <FALLBACK_PROFILES>  Profil alternatif, essayé dans l'ordre donné ; option répétable
```

## `nemo config providers set-context-limit`

```text
Modifie la limite de contexte déclarée sans remplacer les autres réglages du profil

Utilisation : nemo config providers set-context-limit [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --tokens <TOKENS>  Taille de contexte déclarée, en jetons
      --clear            Efface la limite déclarée ; le profil n'a plus de taille de contexte connue
```

## `nemo config providers set-pricing`

```text
Déclare le tarif du modèle pour calculer le coût dans `nemo ai usage` ; Nemo n'en connaît aucun

Utilisation : nemo config providers set-pricing [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --currency <CURRENCY>
          Devise du tarif, code ISO à trois lettres (EUR, USD...)
      --input-per-million <INPUT_PER_MILLION>
          Prix d'un million de jetons d'entrée, dans cette devise (virgule ou point décimal)
      --output-per-million <OUTPUT_PER_MILLION>
          Prix d'un million de jetons de sortie, dans cette devise (virgule ou point décimal)
      --pricing-version <PRICING_VERSION>
          Nom du barème, gardé avec chaque coût calculé ; par défaut le mois courant (AAAA-MM)
      --clear
          Retire le tarif : le coût n'est plus calculé pour ce profil
```

## `nemo config providers set-model-limits`

```text
Déclare les capacités techniques du modèle associé au profil

Utilisation : nemo config providers set-model-limits [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --max-context-tokens <MAX_CONTEXT_TOKENS>
          Taille de la fenêtre de contexte du modèle, en jetons
      --max-input-tokens <MAX_INPUT_TOKENS>
          Capacité d'entrée maximale du modèle, en jetons (bornée par la fenêtre de contexte)
      --max-output-capacity-tokens <MAX_OUTPUT_CAPACITY_TOKENS>
          Capacité de sortie maximale du modèle, en jetons
      --context-accounting <CONTEXT_ACCOUNTING>
          shared-window ou separate-input-output
      --context-utilization-percent <CONTEXT_UTILIZATION_PERCENT>
          Pourcentage maximal de contexte utilisable (1 à 100)
      --output-utilization-percent <OUTPUT_UTILIZATION_PERCENT>
          Pourcentage maximal de sortie utilisable (1 à 100)
      --max-estimation-error-percent <MAX_ESTIMATION_ERROR_PERCENT>
          Incertitude maximale autorisée pour un estimateur non exact
      --context-safety-reserve-tokens <CONTEXT_SAFETY_RESERVE_TOKENS>
          Réserve fixe non allouable côté contexte/entrée
      --output-safety-reserve-tokens <OUTPUT_SAFETY_RESERVE_TOKENS>
          Réserve fixe non allouable côté sortie
```

## `nemo config providers set-tokenizer`

```text
Configure le décompte des jetons et ses métadonnées locales pour un fournisseur

Utilisation : nemo config providers set-tokenizer [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --backend <BACKEND>
          Backend : provider-estimate, tiktoken, hugging-face, sentencepiece ou provider-reported
      --encoding <ENCODING>
          Nom de l'encodage tiktoken ; obligatoire avec le backend tiktoken
      --tokenizer-file <TOKENIZER_FILE>
          Fichier local de découpage en jetons, relatif au dossier `ai/` de la configuration de Nemo ; requis par hugging-face et sentencepiece
      --revision <REVISION>
          Révision déclarée du découpage en jetons, conservée comme métadonnée
      --sha256 <SHA256>
          Empreinte SHA-256 attendue du fichier de découpage (64 caractères hexadécimaux) ; requise avec --tokenizer-file
      --counting-scope <COUNTING_SCOPE>
          Partie de la requête comptée : text-only, chat-messages, chat-messages-and-tools ou provider-specific
      --allow-estimator-fallback <ALLOW_ESTIMATOR_FALLBACK>
          true ou false : autorise l'estimateur local si le décompte exact est indisponible [valeurs possibles : true, false]
      --uncertainty-percent <UNCERTAINTY_PERCENT>
          Incertitude des estimations non exactes (0 à 100), plafonnée par max-estimation-error-percent
```

## `nemo config providers set-request-accounting`

```text
Configure les surcoûts en jetons ajoutés par le format de requête

Utilisation : nemo config providers set-request-accounting [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --fixed-overhead-tokens <FIXED_OVERHEAD_TOKENS>
          Surcoût fixe ajouté à chaque requête, en jetons
      --per-message-overhead-tokens <PER_MESSAGE_OVERHEAD_TOKENS>
          Surcoût ajouté par message, en jetons
      --per-tool-overhead-tokens <PER_TOOL_OVERHEAD_TOKENS>
          Surcoût ajouté par outil déclaré, en jetons
```

## `nemo config providers set-budget-ratios`

```text
Modifie les ratios de budget one-shot/Map-Reduce du profil, communs à toutes les opérations IA

Utilisation : nemo config providers set-budget-ratios [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --context-overhead-divisor <CONTEXT_OVERHEAD_DIVISOR>
          Réserve pour instructions, schémas et métadonnées : contexte ÷ ce diviseur
      --single-shot-input-context-divisor <SINGLE_SHOT_INPUT_CONTEXT_DIVISOR>
          Budget d'entrée one-shot (seuil de bascule Map-Reduce) : entrée utilisable ÷ ce diviseur
      --single-shot-output-capacity-divisor <SINGLE_SHOT_OUTPUT_CAPACITY_DIVISOR>
          Plafond de sortie one-shot : sortie utilisable ÷ ce diviseur
      --single-shot-output-compression-divisor <SINGLE_SHOT_OUTPUT_COMPRESSION_DIVISOR>
          Sortie one-shot attendue : jetons d'entrée ÷ ce diviseur (taux de compression)
      --map-input-context-divisor <MAP_INPUT_CONTEXT_DIVISOR>
          Budget d'entrée d'une unité Map : entrée utilisable ÷ ce diviseur
      --map-output-capacity-divisor <MAP_OUTPUT_CAPACITY_DIVISOR>
          Plafond de sortie d'une réponse Map : sortie utilisable ÷ ce diviseur
      --reduce-input-context-divisor <REDUCE_INPUT_CONTEXT_DIVISOR>
          Budget d'entrée d'un groupe Reduce : entrée utilisable ÷ ce diviseur
      --reduce-output-capacity-divisor <REDUCE_OUTPUT_CAPACITY_DIVISOR>
          Plafond de sortie d'une réponse Reduce : sortie utilisable ÷ ce diviseur
      --reduce-fan-in-multiplier <REDUCE_FAN_IN_MULTIPLIER>
          Multiplicateur du fan-in Reduce : enfants max = map-input × ce facteur ÷ reduce-input ÷ fan-in
      --reduce-fan-in-divisor <REDUCE_FAN_IN_DIVISOR>
          Diviseur du fan-in Reduce théorique (enfants max par groupe, au moins 2)
      --output-escalation-multiplier <OUTPUT_ESCALATION_MULTIPLIER>
          Multiplicateur du plafond de sortie quand une réponse tronquée est relancée (> 1)
      --tokens-per-byte-numerator <TOKENS_PER_BYTE_NUMERATOR>
          Numérateur du ratio d'estimation jetons par octet UTF-8
      --tokens-per-byte-denominator <TOKENS_PER_BYTE_DENOMINATOR>
          Dénominateur du ratio d'estimation jetons par octet UTF-8
```

## `nemo config providers set-runtime`

```text
Configure les limites RPM/TPM/RPD, la concurrence et le cooldown d'un profil

Utilisation : nemo config providers set-runtime [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --rpm <RPM>
          Requêtes maximales sur une fenêtre glissante de 60 secondes
      --tpm <TPM>
          Jetons maximaux sur une fenêtre glissante de 60 secondes
      --rpd <RPD>
          Requêtes maximales par jour (quota journalier du fournisseur)
      --daily-reset-timezone <FUSEAU>
          Fuseau IANA de la remise à zéro des quotas journaliers du fournisseur (America/Los_Angeles, Europe/Paris, UTC…) ; sans fuseau, fenêtre glissante de 24 h
      --daily-reset-time <HH:MM>
          Heure locale de cette remise à zéro, HH:MM dans le fuseau (défaut : 00:00)
      --concurrency <CONCURRENCY>
          Nombre maximal de requêtes simultanées (au moins 1)
      --cooldown-base-seconds <COOLDOWN_BASE_SECONDS>
          Cooldown de base après un échec définitif, en secondes (au moins 1)
      --cooldown-max-seconds <COOLDOWN_MAX_SECONDS>
          Plafond du cooldown exponentiel, en secondes (au moins la base)
      --clear-rpm
          Retire la limite RPM
      --clear-tpm
          Retire la limite TPM
      --clear-rpd
          Retire la limite de requêtes par jour
      --clear-daily-reset
          Retire fuseau et heure de remise à zéro : fenêtre glissante de 24 h
```

## `nemo config providers set-retry`

```text
Configure les nouvelles tentatives d'un profil après une erreur transitoire (délai dépassé, transport, HTTP 408/425/429/500/502/503/504/529)

Utilisation : nemo config providers set-retry [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur

Options :
      --max-attempts <MAX_ATTEMPTS>
          Nombre total d'appels, tentative initiale incluse (au moins 1)
      --base-delay-ms <BASE_DELAY_MS>
          Délai de base avant la première nouvelle tentative, en millisecondes ; doublé à chaque essai
      --max-delay-ms <MAX_DELAY_MS>
          Plafond du délai entre deux tentatives, en millisecondes (au moins la base)
      --max-retry-after-seconds <MAX_RETRY_AFTER_SECONDS>
          Retry-After maximal accepté pour réessayer le même profil, en secondes
      --jitter-percent <JITTER_PERCENT>
          Réduction aléatoire du délai, en pourcentage (0 à 50)
      --reset
          Revient à la politique par défaut de Nemo avant d'appliquer les autres options
```

## `nemo config providers set-credential`

```text
Enregistre un identifiant dans le trousseau système via une saisie masquée

Utilisation : nemo config providers set-credential [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur
```

## `nemo config providers credential-status`

```text
Vérifie la disponibilité de l'identifiant sans afficher sa valeur

Utilisation : nemo config providers credential-status [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur
```

## `nemo config providers remove-credential`

```text
Supprime l'identifiant d'un profil du trousseau système

Utilisation : nemo config providers remove-credential [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur
```

## `nemo config providers rebind-credential`

```text
Garde la clé déjà enregistrée pour l'adresse actuelle du profil, après confirmation

Utilisation : nemo config providers rebind-credential [OPTIONS] <ID>

Arguments :
  <ID>  Identifiant du profil fournisseur
```

Une clé saisie pour une autre adresse ne part vers l'adresse actuelle qu'avec
un accord explicite (question, ou `--yes`). Voir
[Chaque clé reste liée à son adresse](./llm-providers.md#chaque-clé-reste-liée-à-son-adresse).

## `nemo config providers remove-all-credentials`

```text
Supprime du trousseau toutes les clés de Nemo (profils, connexions, clés restées sans propriétaire), après un aperçu et une confirmation (--yes hors terminal)

Utilisation : nemo config providers remove-all-credentials [OPTIONS]

Options :
      --dry-run  Montre les clés qui seraient retirées, sans rien retirer
```

## `nemo upgrade`

```text
Vérifie et installe explicitement la dernière version de Nemo

Utilisation : nemo upgrade [OPTIONS]
```

La commande `upgrade` n'accepte pas `--json`, car les sorties de l'installateur
sont relayées directement. Elle télécharge l'installateur de la dernière
release GitHub et vérifie sa somme SHA-256 avant de l'exécuter ; sur Windows,
le processus d'installation attend la fermeture de Nemo avant de remplacer le
binaire en cours d'utilisation.

## `nemo year`

```text
Gère les années académiques

Utilisation : nemo year [OPTIONS] <COMMAND>

Commandes :
  new      Crée une année académique
  list     Liste les années académiques
  use      Active une année
  show     Affiche une année
  rename   Renomme une année sans modifier ses dépendances
  archive  Retire une année de la sélection active sans supprimer ses ressources ; `year use` la réactive
```

## `nemo year new`

```text
Crée une année académique

Utilisation : nemo year new [OPTIONS] <LABEL>

Arguments :
  <LABEL>  Libellé de l'année (par exemple 2025-2026)

Options :
      --start <START>        Date de début (AAAA-MM-JJ)
      --end <END>            Date de fin (AAAA-MM-JJ), postérieure ou égale au début
      --timezone <TIMEZONE>  Fuseau horaire IANA (par exemple Europe/Paris) ; sinon fuseau du vault. Il fixe la date du jour des séances de l'année
```

## `nemo year list`

```text
Liste les années académiques

Utilisation : nemo year list [OPTIONS]
```

## `nemo year use`

```text
Active une année

Utilisation : nemo year use [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Année : libellé, identifiant complet ou court
```

## `nemo year show`

```text
Affiche une année

Utilisation : nemo year show [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Année : libellé, identifiant complet ou court
```

## `nemo year rename`

```text
Renomme une année sans modifier ses dépendances

Utilisation : nemo year rename [OPTIONS] <REFERENCE> <LABEL>

Arguments :
  <REFERENCE>  Année : libellé, identifiant complet ou court
  <LABEL>      Nouveau libellé
```

## `nemo year archive`

```text
Retire une année de la sélection active sans supprimer ses ressources ; `year use` la réactive

Utilisation : nemo year archive [OPTIONS] <YEAR>...

Arguments :
  <YEAR>...  Années : libellé, identifiant complet ou court ; plusieurs références archivent chacune
```

## `nemo course`

```text
Gère les cours (matières) d'une année

Utilisation : nemo course [OPTIONS] <COMMAND>

Commandes :
  new      Crée un cours dans l'année active ou avec --year
  list     Liste les cours
  show     Affiche un cours
  rename   Renomme un cours sans changer son identifiant
  end      Termine un ou plusieurs cours (ou les désarchive en terminé) : documents et séances sont figés ; traitements, lecture et quiz restent possibles
  reopen   Remet en cours un ou plusieurs cours terminés ou archivés
  archive  Archive un ou plusieurs cours sans supprimer leur historique : lecture seule, quiz exceptés. Réversible avec `course reopen` ou `course end`
```

## `nemo course new`

```text
Crée un cours dans l'année active ou avec --year

Utilisation : nemo course new [OPTIONS] <NAME>

Arguments :
  <NAME>  Nom du cours

Options :
      --year <YEAR>     Année : libellé, identifiant complet ou court ; sinon année active
```

## `nemo course list`

```text
Liste les cours

Utilisation : nemo course list [OPTIONS]

Options :
      --year <YEAR>     Année : libellé, identifiant complet ou court ; sinon toutes les années
```

## `nemo course show`

```text
Affiche un cours

Utilisation : nemo course show [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Cours : nom, identifiant complet ou court
```

## `nemo course rename`

```text
Renomme un cours sans changer son identifiant

Utilisation : nemo course rename [OPTIONS] <REFERENCE> <NAME>

Arguments :
  <REFERENCE>  Cours : nom, identifiant complet ou court
  <NAME>       Nouveau nom
```

## `nemo course end`

```text
Termine un ou plusieurs cours (ou les désarchive en terminé) : documents et séances sont figés ; traitements, lecture et quiz restent possibles

Utilisation : nemo course end [OPTIONS] <COURSE>...

Arguments :
  <COURSE>...  Cours : nom, identifiant complet ou court ; plusieurs références terminent chacune
```

## `nemo course reopen`

```text
Remet en cours un ou plusieurs cours terminés ou archivés

Utilisation : nemo course reopen [OPTIONS] <COURSE>...

Arguments :
  <COURSE>...  Cours : nom, identifiant complet ou court ; plusieurs références rouvrent chacune
```

## `nemo course archive`

```text
Archive un ou plusieurs cours sans supprimer leur historique : lecture seule, quiz exceptés. Réversible avec `course reopen` ou `course end`

Utilisation : nemo course archive [OPTIONS] <COURSE>...

Arguments :
  <COURSE>...
          Cours : nom, identifiant complet ou court ; plusieurs références archivent chacune

Options :
      --jobs <ACTION>
          Traitements actifs du cours : `cancel` les annule, `interrupt` interrompt ceux en cours (un digest se relance, une transcription se refait avec `--recompute`). Sans option, l'archivage est refusé tant qu'un traitement est actif

          Valeurs possibles :
          - cancel:    Annule les traitements en attente ou en cours
          - interrupt: Interrompt ceux en cours, annule ceux en attente
```

## `nemo session`

```text
Gère les séances, occurrences datées d'un cours

Utilisation : nemo session [OPTIONS] <COMMAND>

Commandes :
  new        Crée une séance pour un cours
  list       Liste les séances du cours courant ou de --course
  show       Affiche une séance
  rename     Renomme une séance
  archive    Archive une ou plusieurs séances sans supprimer leurs ressources. Réversible avec `session unarchive`
  unarchive  Désarchive une ou plusieurs séances ; leur cours doit être en cours
```

## `nemo session new`

```text
Crée une séance pour un cours

Utilisation : nemo session new [OPTIONS]

Options :
      --course <COURSE>  Cours propriétaire ; à défaut, cours courant ou cours unique de l'année active
      --date <DATE>      Date de la séance (AAAA-MM-JJ) ; sinon date du jour dans le fuseau de l'année du cours
      --title <TITLE>    Titre ; sinon « Séance du `DATE` »
```

## `nemo session list`

```text
Liste les séances du cours courant ou de --course

Utilisation : nemo session list [OPTIONS]

Options :
      --course <COURSE>  Cours : nom, identifiant complet ou court ; sinon cours courant, ou toutes les séances
```

## `nemo session show`

```text
Affiche une séance

Utilisation : nemo session show [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Séance : titre, identifiant complet ou court
```

## `nemo session rename`

```text
Renomme une séance

Utilisation : nemo session rename [OPTIONS] <REFERENCE> <TITLE>

Arguments :
  <REFERENCE>  Séance : titre, identifiant complet ou court
  <TITLE>      Nouveau titre
```

## `nemo session archive`

```text
Archive une ou plusieurs séances sans supprimer leurs ressources. Réversible avec `session unarchive`

Utilisation : nemo session archive [OPTIONS] <SESSION>...

Arguments :
  <SESSION>...  Séances : titre, identifiant complet ou court ; plusieurs références archivent chacune
```

## `nemo session unarchive`

```text
Désarchive une ou plusieurs séances ; leur cours doit être en cours

Utilisation : nemo session unarchive [OPTIONS] <SESSION>...

Arguments :
  <SESSION>...  Séances : titre, identifiant complet ou court ; plusieurs références désarchivent chacune
```

## `nemo context`

```text
Consulte et gère le contexte académique courant

Utilisation : nemo context [OPTIONS] <COMMAND>

Commandes :
  show   Affiche le contexte courant et l'état de la journée
  use    Sélectionne un cours ou une séance par référence
  set    Configure une ou plusieurs dimensions du contexte actif
  clear  Efface le contexte actif sans supprimer l'historique des sélections récentes
```

## `nemo context show`

```text
Affiche le contexte courant et l'état de la journée

Utilisation : nemo context show [OPTIONS]

Options :
      --course <COURSE>  Filtre les informations sur un cours
```

## `nemo context use`

```text
Sélectionne un cours ou une séance par référence

Utilisation : nemo context use [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Cours ou séance : nom, identifiant complet ou court, préfixe course:/session:, last ou @N
```

## `nemo context set`

```text
Configure une ou plusieurs dimensions du contexte actif

Utilisation : nemo context set [OPTIONS]

Options :
      --year <YEAR>        Année académique à sélectionner
      --course <COURSE>    Cours à sélectionner
      --session <SESSION>  Séance à sélectionner
```

## `nemo context clear`

```text
Efface le contexte actif sans supprimer l'historique des sélections récentes

Utilisation : nemo context clear [OPTIONS]
```

## `nemo today`

```text
Affiche la vue locale de la journée

Utilisation : nemo today [OPTIONS]
```

## `nemo ingest`

```text
Importe des fichiers sources (PDF, texte, audio) dans la bibliothèque d'un cours

Utilisation : nemo ingest [OPTIONS] <COMMAND>

Commandes :
  add      Importe un fichier et calcule signature, SHA-256 et taille
  record   Enregistre le microphone dans une séance avec des contrôles adaptés au terminal
  recover  Liste les captures récupérables ; l'import nécessite une sélection explicite
  discard  Supprime une ou plusieurs captures récupérables encore présentes en staging
```

## `nemo ingest add`

```text
Importe un fichier et calcule signature, SHA-256 et taille

Utilisation : nemo ingest add --source <SOURCE> [PATH]

Arguments :
  [PATH]  Fichier source local à importer ; l'original n'est jamais modifié

Options :
      --upload                          Reçoit un seul fichier depuis un appareil du réseau local au lieu d'un chemin local
      --upload-tunnel                   Expose l'import LAN via un Cloudflare Quick Tunnel HTTPS temporaire
      --source <SOURCE>                 Provenance intellectuelle : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other
      --sensitive                       Marque la ressource et ses copies de même empreinte comme confidentielles dès l'import
      --course <COURSE>                 Cours propriétaire ; facultatif si --session est fourni
      --session <SESSION>               Séance cible ; permet de déduire le cours propriétaire
      --noise-sample-seconds <SECONDS>  Le début du fichier contient 5, 10, 15 ou 20 secondes de bruit ambiant sans parole
      --pages <PAGES>                   Pages d'un PDF retenues pour la séance, répétable : `--pages 3 --pages 7-9` ou `--pages 1-5,12`. Sans --pages, la séance utilise tout le document. Le fichier est toujours importé en entier ; exige une séance
```

## `nemo ingest record`

```text
Enregistre le microphone dans une séance avec des contrôles adaptés au terminal

Utilisation : nemo ingest record [COMMAND]

Commandes :
  devices  Liste les périphériques d'entrée audio locaux

Options :
      --session <SESSION>               Séance cible ; défaut : séance active ou séance unique du contexte
      --source <SOURCE>                 Provenance intellectuelle ; demandée interactivement si elle est absente
      --sensitive                       Marque confidentiel le document capturé, y compris s'il est récupéré plus tard
      --device <DEVICE>                 Identifiant exact d'un périphérique listé par `nemo audio devices`
      --duration <SECONDS>              Arrête automatiquement la capture après cette durée (1 à 86 400 secondes). Obligatoire avec --json, --no-interactive ou sans terminal
      --noise-sample-seconds <SECONDS>  Enregistre ce préambule de bruit avant le début du cours (5, 10, 15 ou 20 secondes). L'audio est conservé en entier et le préambule sert uniquement à l'apprentissage du bruit
```

## `nemo ingest record devices`

```text
Liste les périphériques d'entrée audio locaux

Utilisation : nemo ingest record devices [OPTIONS]
```

## `nemo ingest recover`

```text
Liste les captures récupérables ; l'import nécessite une sélection explicite

Utilisation : nemo ingest recover [OPTIONS]

Options :
      --session <SESSION>    Filtre les captures sur une séance
      --import <CAPTURE_ID>  Importe explicitement une capture par son identifiant exact
```

## `nemo ingest discard`

```text
Supprime une ou plusieurs captures récupérables encore présentes en staging

Utilisation : nemo ingest discard [OPTIONS] <CAPTURE_ID>...

Arguments :
  <CAPTURE_ID>...  Identifiants UUID exacts des captures (voir `nemo ingest recover`)
```

## `nemo doc`

```text
Gère les ressources importées et leurs associations aux séances

Utilisation : nemo doc [OPTIONS] <COMMAND>

Commandes :
  add      Ajoute un support (alias de ingest add)
  list     Liste les ressources
  show     Affiche les métadonnées d'une ressource
  open     Ouvre le fichier original d'une ressource dans l'application système
  mark     Marque une ressource et ses copies de même empreinte comme confidentielles
  unmark   Retire l'étiquette confidentielle d'une ressource et de ses copies de même empreinte
  withhold  Supprime l'original d'une ressource confidentielle en gardant ses données dérivées
  link     Lie une ou plusieurs ressources à une ou plusieurs séances de leur cours
  unlink   Retire l'association d'une ou plusieurs ressources à une séance, sans supprimer de fichier
  refresh  Accepte un original modifié à la main : enregistre son contenu actuel ; extractions et digests faits sur l'ancien contenu ne sont plus réutilisés
  remove   Retire une ou plusieurs ressources du catalogue et supprime leur fichier source ; preuves et runs sont conservés
```

## `nemo doc add`

```text
Ajoute un support (alias de ingest add)

Utilisation : nemo doc add --source <SOURCE> [PATH]

Arguments :
  [PATH]  Fichier source local à importer ; l'original n'est jamais modifié

Options :
      --upload                          Reçoit un seul fichier depuis un appareil du réseau local au lieu d'un chemin local
      --upload-tunnel                   Expose l'import LAN via un Cloudflare Quick Tunnel HTTPS temporaire
      --source <SOURCE>                 Provenance intellectuelle : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other
      --sensitive                       Marque la ressource et ses copies de même empreinte comme confidentielles dès l'import
      --course <COURSE>                 Cours propriétaire ; facultatif si --session est fourni
      --session <SESSION>               Séance cible ; permet de déduire le cours propriétaire
      --noise-sample-seconds <SECONDS>  Le début du fichier contient 5, 10, 15 ou 20 secondes de bruit ambiant sans parole
      --pages <PAGES>                   Pages d'un PDF retenues pour la séance, répétable : `--pages 3 --pages 7-9` ou `--pages 1-5,12`. Sans --pages, la séance utilise tout le document. Le fichier est toujours importé en entier ; exige une séance
```

## `nemo doc list`

```text
Liste les ressources

Utilisation : nemo doc list [OPTIONS]

Options :
      --all                  Affiche toutes les ressources actives du vault, même celles qui ne sont liées à aucune séance
      --archived             Affiche uniquement les ressources archivées ; peut être combiné avec --course ou --session
      --course [<COURSE>]    Limite à un cours ; sans valeur, utilise le cours courant
      --session [<SESSION>]  Limite à une séance ; sans valeur, utilise la séance courante
```

## `nemo doc show`

```text
Affiche les métadonnées d'une ressource

Utilisation : nemo doc show [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Ressource : nom de fichier original, identifiant complet ou court (préfixe material: accepté)
```

## `nemo doc open`

```text
Ouvre le fichier original d'une ressource dans l'application système

Utilisation : nemo doc open [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Ressource : nom de fichier original, identifiant complet ou court (préfixe material: accepté)
```

## `nemo doc mark`

```text
Marque une ressource et ses copies de même empreinte comme confidentielles

Utilisation : nemo doc mark --sensitive <REFERENCE>

Arguments :
  <REFERENCE>  Ressource : nom de fichier original, identifiant complet ou court

Options :
  --sensitive  Confirme que la marque posée est « confidentiel »
```

## `nemo doc unmark`

```text
Retire l'étiquette confidentielle d'une ressource et de ses copies de même empreinte

Utilisation : nemo doc unmark [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Ressource : nom de fichier original, identifiant complet ou court
```

## `nemo doc withhold`

```text
Supprime l'original d'une ressource confidentielle en gardant ses données dérivées

Utilisation : nemo doc withhold [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Ressource confidentielle : nom de fichier original, identifiant complet ou court
```

## `nemo doc link`

```text
Lie une ou plusieurs ressources à une ou plusieurs séances de leur cours

Utilisation : nemo doc link [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...  Ressources : nom de fichier original, identifiant complet ou court (préfixe material: accepté)

Options :
      --session <SESSION>  Séance cible, répétable ; défaut : séance active
      --pages <PAGES>      Pages d'un PDF retenues pour ces séances, répétable : `--pages 3 --pages 7-9` ou `--pages 1-5,12` ; `--pages all` rend tout le document. Sans --pages, un nouveau lien couvre tout le document et un lien existant garde sa portion
```

## `nemo doc unlink`

```text
Retire l'association d'une ou plusieurs ressources à une séance, sans supprimer de fichier

Utilisation : nemo doc unlink [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...  Ressources : nom de fichier original, identifiant complet ou court (préfixe material: accepté)

Options :
      --session <SESSION>  Séance cible ; défaut : séance active
```

## `nemo doc refresh`

```text
Accepte un original modifié à la main : enregistre son contenu actuel ; extractions et digests faits sur l'ancien contenu ne sont plus réutilisés

Utilisation : nemo doc refresh [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...  Ressources : nom de fichier original, identifiant complet ou court (préfixe material: accepté)
```

## `nemo doc remove`

```text
Retire une ou plusieurs ressources du catalogue et supprime leur fichier source ; preuves et runs sont conservés

Utilisation : nemo doc remove [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...  Ressources : nom de fichier original, identifiant complet ou court (préfixe material: accepté)
```

## `nemo audio`

```text
Inspecte et prépare les ressources audio locales

Utilisation : nemo audio [OPTIONS] <COMMAND>

Commandes :
  devices    Liste les périphériques d'entrée audio locaux
  list       Liste les ressources audio persistées
  show       Affiche les métadonnées et l'état de traitement d'une ressource audio
  inspect    Inspecte les flux et métadonnées audio d'une ou plusieurs ressources importées
  play       Ouvre l'original ou la dernière dérivation normalisée dans l'application système
  normalize  Prépare une dérivation WAV PCM 16 kHz mono pour l'ASR (une ou plusieurs ressources) sans modifier l'original
```

## `nemo audio devices`

```text
Liste les périphériques d'entrée audio locaux

Utilisation : nemo audio devices [OPTIONS]
```

## `nemo audio list`

```text
Liste les ressources audio persistées

Utilisation : nemo audio list [OPTIONS]

Options :
      --session <SESSION>  Limite aux ressources liées à cette séance ; combinable avec --course et --year, qui doivent la contenir
      --course <COURSE>    Limite aux ressources de ce cours ; combinable avec --year, qui doit le contenir
      --year <YEAR>        Limite aux ressources des cours de cette année
```

## `nemo audio show`

```text
Affiche les métadonnées et l'état de traitement d'une ressource audio

Utilisation : nemo audio show [OPTIONS] <AUDIO_ID>

Arguments :
  <AUDIO_ID>  Identifiant complet ou court exact de la ressource audio

Options :
      --session <SESSION>  Exige que la ressource soit liée à cette séance ; combinable avec --course et --year, qui doivent la contenir
      --course <COURSE>    Exige que la ressource appartienne à ce cours ; combinable avec --year, qui doit le contenir
      --year <YEAR>        Exige que la ressource appartienne à un cours de cette année
```

## `nemo audio inspect`

```text
Inspecte les flux et métadonnées audio d'une ou plusieurs ressources importées

Utilisation : nemo audio inspect [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...  Ressources audio : nom de fichier original, identifiant complet ou court (préfixe material: accepté)
```

## `nemo audio play`

```text
Ouvre l'original ou la dernière dérivation normalisée dans l'application système

Utilisation : nemo audio play [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Ressource audio : nom de fichier original, identifiant complet ou court (préfixe material: accepté)

Options :
      --normalized      Ouvre la dernière dérivation WAV normalisée au lieu du fichier original
```

## `nemo audio normalize`

```text
Prépare une dérivation WAV PCM 16 kHz mono pour l'ASR (une ou plusieurs ressources) sans modifier l'original

Utilisation : nemo audio normalize [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...
          Ressources audio : nom de fichier original, identifiant complet ou court (préfixe material: accepté)

Options :
      --enhance <ENHANCE>
          Chaîne déterministe appliquée avant la conversion mono 16 kHz ; à défaut, profil de `nemo config audio`

          [valeurs possibles : minimal, speech, lecture-room]

      --open
          Ouvre la dérivation produite avec l'application système

      --noise-sample-seconds <SECONDS>
          Remplace la durée de préambule de bruit associée à la ressource (5, 10, 15 ou 20 secondes)

      --voice-enhancement <METHOD>
          Débruitage vocal neuronal, à la place de la réduction de bruit du profil : none, rnnoise ou deep-filter ; à défaut, celui de `nemo config audio`

          Valeurs possibles :
          - none:        Aucun débruiteur neuronal : réduction de bruit du profil audio
          - rnnoise:     RNNoise, par le filtre arnndn de FFmpeg
          - deep-filter: DeepFilterNet3, par l'exécutable deep-filter
```

## `nemo transcribe`

```text
Transcrit une ou plusieurs ressources audio importées avec le moteur ASR configuré (local ou distant)

Utilisation : nemo transcribe [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...
          Ressources audio importées ; plusieurs références sont transcrites l'une après l'autre

Options :
      --allow-sensitive-remote
          Autorise ponctuellement l'envoi au moteur distant d'un original confidentiel

      --engine <ENGINE>
          Moteur ASR pour cette commande seulement, sans changer la configuration : local (moteur local préféré), remote, faster-whisper ou whisper.cpp

          [valeurs possibles : local, remote, faster-whisper, whisper.cpp]

      --model <MODEL_ID>
          ID logique d'un modèle du catalogue pour cette exécution ; à défaut, modèle configuré

      --threads <THREADS>
          Override ponctuel des threads CPU (1 à 64), non persistant ; sinon valeur du profil technique

      --language <LANGUAGE>
          Langue prioritaire de cette exécution ; remplace celle du cours

      --prompt <PROMPT>
          Contexte additionnel du prompt Whisper (400 caractères max après composition). Avec le set `standard`, faster-whisper ne l'applique qu'aux 30 premières secondes de parole et whisper.cpp ne le reçoit pas ; le résultat indique ce qu'il en a été

      --lexicon <LEXICON>
          Fichier UTF-8 contenant un terme du lexique par ligne

      --enhance <ENHANCE>
          Profil audio préparé avant l'ASR ; à défaut, profil de `nemo config audio`

          [valeurs possibles : minimal, speech, lecture-room]

      --noise-sample-seconds <SECONDS>
          Remplace le préambule de bruit associé à la ressource (5, 10, 15 ou 20 secondes)

      --voice-enhancement <METHOD>
          Débruitage vocal neuronal, à la place de la réduction de bruit du profil : none, rnnoise ou deep-filter ; à défaut, celui de `nemo config audio`

          Valeurs possibles :
          - none:        Aucun débruiteur neuronal : réduction de bruit du profil audio
          - rnnoise:     RNNoise, par le filtre arnndn de FFmpeg
          - deep-filter: DeepFilterNet3, par l'exécutable deep-filter

      --replace-prompt
          Remplace le prompt permanent du cours au lieu de le compléter

      --replace-lexicon
          Remplace le lexique permanent du cours au lieu de le compléter

      --recompute
          Retranscrit même si une transcription réussie existe déjà (en attente de validation ou approuvée) ; sans cette option, Nemo demande confirmation en terminal et refuse sinon
```

## `nemo transcript`

```text
Consulte, récupère et corrige les transcriptions

Utilisation : nemo transcript [OPTIONS] <COMMAND>

Commandes :
  recover    Récupère le JSON Whisper brut d'un job échoué sans relancer l'inférence
  show       Affiche ou exporte la révision approuvée du run le plus récent (ou son brut s'il n'en a pas)
  edit       Prépare ou ouvre le document de travail du run le plus récent ; enregistrer/fermer ne valide jamais
  path       Affiche le chemin absolu d'un document de travail, sans ouvrir d'éditeur
  validate   Valide explicitement le brouillon du run le plus récent et crée une nouvelle révision approuvée
  reconcile  Réévalue la quarantaine du run le plus récent et ajoute les blocs valides au brouillon principal sans l'approuver
```

## `nemo transcript recover`

```text
Récupère le JSON Whisper brut d'un job échoué sans relancer l'inférence

Utilisation : nemo transcript recover [OPTIONS] <JOB_REFERENCE>

Arguments :
  <JOB_REFERENCE>  Référence courte ou complète du job de transcription échoué/interrompu
```

## `nemo transcript show`

```text
Affiche ou exporte la révision approuvée du run le plus récent (ou son brut s'il n'en a pas)

Utilisation : nemo transcript show [OPTIONS] <REFERENCE> [LEGACY_RUN_REFERENCE]

Arguments :
  <REFERENCE>
          Référence du matériau audio ; pour compatibilité, le job peut précéder le run

  [LEGACY_RUN_REFERENCE]
          Référence courte ou complète du run Whisper (ancienne syntaxe job run)

Options :
      --format <FORMAT>
          Format du fichier exporté (avec --output)

          Valeurs possibles :
          - text: Texte lisible avec horodatages
          - srt:  Sous-titres SubRip
          - vtt:  Sous-titres WebVTT
          - json: Objet JSON complet (brouillon courant et métadonnées de provenance)

          [défaut : text]

      --output <OUTPUT>
          Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé

      --open
          Ouvre le fichier exporté avec l'application système associée
```

## `nemo transcript edit`

```text
Prépare ou ouvre le document de travail du run le plus récent ; enregistrer/fermer ne valide jamais

Utilisation : nemo transcript edit [OPTIONS] <REFERENCE> [LEGACY_RUN_REFERENCE]

Arguments :
  <REFERENCE>             Référence du matériau audio ; pour compatibilité, le job peut précéder le run
  [LEGACY_RUN_REFERENCE]  Référence courte ou complète du run Whisper (ancienne syntaxe job run)

Options :
      --editor <EDITOR>           Exécutable de l'éditeur ; sinon NEMO_EDITOR, VISUAL, EDITOR puis l'application système sont consultés
      --editor-arg <EDITOR_ARGS>  Argument répété transmis à l'éditeur (par exemple --editor-arg=--wait pour VS Code/Zed)
      --quarantine                Ouvre le document de quarantaine au lieu du brouillon principal
```

Le document de travail persiste sous `.nemo/transcript-workspaces/` dans le
vault. Sa sauvegarde ou la fermeture de l'éditeur ne crée aucune révision.
Nemo accepte un éditeur explicite, `NEMO_EDITOR`, `VISUAL`, `EDITOR` ou
l'application système associée. `--editor` choisit l'exécutable et
`--editor-arg` peut être répété pour transmettre ses arguments.

## `nemo transcript path`

```text
Affiche le chemin absolu d'un document de travail, sans ouvrir d'éditeur

Utilisation : nemo transcript path [OPTIONS] <REFERENCE> [LEGACY_RUN_REFERENCE]

Arguments :
  <REFERENCE>             Référence du matériau audio ; pour compatibilité, le job peut précéder le run
  [LEGACY_RUN_REFERENCE]  Référence courte ou complète du run Whisper (ancienne syntaxe job run)

Options :
      --quarantine      Retourne le chemin du fichier de quarantaine plutôt que celui du brouillon principal
```

Le document est préparé s'il n'existe pas. Le chemin affiché peut être ouvert
manuellement dans n'importe quel éditeur compatible.

## `nemo transcript validate`

```text
Valide explicitement le brouillon du run le plus récent et crée une nouvelle révision approuvée

Utilisation : nemo transcript validate [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...  Ressources audio dont la transcription est validée, l'une après l'autre ; pour compatibilité, `<job> <run>` reste accepté

Options :
      --document <DOCUMENT>  Document édité ; par défaut, le brouillon Nemo associé au run (une seule ressource)
```

La commande relit le document depuis le disque, vérifie sa provenance et les
invariants de transcription. Seule cette opération crée une révision approuvée.
Si des segments retirés par le nettoyage automatique attendent encore une
décision dans la quarantaine, elle donne leur nombre par détecteur et les
commandes pour les décider, puis demande s'il faut valider sans eux ; hors
terminal, `--yes` confirme. En JSON, `pending_removals` les compte.

## `nemo transcript reconcile`

```text
Réévalue la quarantaine du run le plus récent et ajoute les blocs valides au brouillon principal sans l'approuver

Utilisation : nemo transcript reconcile [OPTIONS] <REFERENCE> [LEGACY_RUN_REFERENCE]

Arguments :
  <REFERENCE>             Référence du matériau audio ; pour compatibilité, le job peut précéder le run
  [LEGACY_RUN_REFERENCE]  Référence courte ou complète du run Whisper (ancienne syntaxe job run)
```

La commande utilise le document de quarantaine persistant fourni par
`nemo transcript path <RESOURCE> --quarantine`. Les entrées `reintegrate`
valides rejoignent le document principal à leur place, les entrées `discard`
sont retirées pour de bon, les corrections invalides restent en quarantaine
(« À corriger », `segments_to_correct` en JSON) et les entrées sans décision y
restent aussi (« En attente de ta décision », `pending_decision_segments`).
Une commande `validate` séparée est nécessaire pour approuver le résultat
principal.

## `nemo extract`

```text
Extrait le texte natif d'un PDF, avec OCR facultatif

Utilisation : nemo extract [OPTIONS] <RESOURCE>...

Arguments :
  <RESOURCE>...  Ressources PDF importées ; plusieurs références sont extraites l'une après l'autre

Options :
      --ocr                            Active l'OCR complémentaire des images intégrées et des pages à texte natif très faible
      --no-ocr                         Désactive l'OCR même si un default l'active
      --ocr-languages <OCR_LANGUAGES>  Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json
      --output <OUTPUT>                Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé (une seule ressource)
      --open                           Ouvre l'extraction dans l'application système
```

## `nemo compact`

```text
Compacte les extraits d'une séance par l'IA avant le Digest (nettoyage, condensation)

Utilisation : nemo compact [OPTIONS] <COMMAND>

Commandes :
  run   Compacte par l'IA les extraits d'une séance (nettoyage ou condensation) ; les extraits déjà compactés dans ce mode sont gardés (`--recompute` pour les refaire)
  show  Affiche, extrait par extrait, les compactions disponibles d'une séance, sans appel IA (les PDF peuvent être extraits)
```

La normalisation déterministe s'applique à chaque `nemo digest prepare` ; `nemo compact` ajoute le nettoyage ou la condensation par l'IA. Voir [Compaction des sources](./source-compaction.md).

## `nemo compact run`

```text
Compacte par l'IA les extraits d'une séance (nettoyage ou condensation) ; les extraits déjà compactés dans ce mode sont gardés (`--recompute` pour les refaire)

Utilisation : nemo compact run [OPTIONS] --mode <MODE> [SESSION]

Arguments :
  [SESSION]  Référence de séance ; sinon contexte courant ou séance unique du contexte

Options :
      --ocr                            Active l'OCR complémentaire, comme `nemo digest prepare --ocr`
      --no-ocr                         Désactive l'OCR même si un default l'active
      --ocr-languages <OCR_LANGUAGES>  Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json
      --exclude <RESSOURCE>            Exclut une ressource liée à la séance ; option répétable
      --mode <MODE>                    nettoyage : retire le bruit, garde tout le contenu ; condensation : retire aussi la redondance, garde tous les faits [valeurs possibles : nettoyage, condensation]
      --provider <PROVIDER>            Profil fournisseur ; défaut : profil par défaut de la capacité `text_generation`
      --model <MODEL>                  Modèle attendu ; doit correspondre à celui du profil
      --recompute                      Recompacte aussi les extraits qui ont déjà une compaction dans ce mode
```

Chaque extrait compacté est contrôlé contre sa source (taille, termes clés, mots nouveaux, aucun nombre inventé) ; un extrait refusé garde sa normalisation et le motif est affiché.

## `nemo compact show`

```text
Affiche, extrait par extrait, les compactions disponibles d'une séance, sans appel IA (les PDF peuvent être extraits)

Utilisation : nemo compact show [OPTIONS] [SESSION]

Arguments :
  [SESSION]  Référence de séance ; sinon contexte courant ou séance unique du contexte

Options :
      --ocr                            Active l'OCR complémentaire, comme `nemo digest prepare --ocr`
      --no-ocr                         Désactive l'OCR même si un default l'active
      --ocr-languages <OCR_LANGUAGES>  Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json
      --exclude <RESSOURCE>            Exclut une ressource liée à la séance ; option répétable
```

## `nemo digest`

```text
Prépare, planifie et génère les digests de séance avec le moteur nemo-ai

Utilisation : nemo digest [OPTIONS] <COMMAND>

Commandes :
  prepare   Prépare les documents et transcriptions approuvées ; aucun LLM n'est appelé
  plan      Plan à blanc du moteur nemo-ai : mode, budgets et unités Map, sans appel fournisseur
  estimate  Estime les jetons d'entrée et de sortie du run, sans appel fournisseur
  run       Génère un digest à relire ; reprend un run incomplet ou réutilise un run terminé aux mêmes entrées (`--recompute`, `--resume`, `--abandon` pour décider autrement)
  resume    Reprend un run Digest échoué ou interrompu : seules les étapes non validées sont rejouées
  runs      Liste, inspecte et sélectionne les runs Digest (reprenables, à vérifier ou valides)
```

## `nemo digest prepare`

```text
Prépare les documents et transcriptions approuvées ; aucun LLM n'est appelé

Utilisation : nemo digest prepare [OPTIONS] [SESSION]

Arguments :
  [SESSION]  Référence de séance ; sinon contexte courant ou séance unique du contexte

Options :
      --ocr                            Active l'OCR complémentaire des images intégrées et des pages PDF à texte natif très faible
      --no-ocr                         Désactive l'OCR même si un default l'active
      --ocr-languages <OCR_LANGUAGES>  Langues Tesseract ; à défaut, surcharge utilisateur puis valeur livrée dans defaults.json
      --exclude <RESSOURCE>            Exclut une ressource liée à la séance ; option répétable
      --compaction <COMPACTION>        Compaction des extraits : auto (compaction IA la plus récente de chaque extrait, sinon normalisation), normalisation, nettoyage ou condensation ; défaut : `digest.compaction` [valeurs possibles : auto, normalisation, nettoyage, condensation]
```

Voir [Compaction des sources](./source-compaction.md).

## `nemo digest plan`

```text
Plan à blanc du moteur nemo-ai : mode, budgets et unités Map, sans appel fournisseur

Utilisation : nemo digest plan [OPTIONS] [SESSION]

Arguments :
  [SESSION]  Référence de séance ; sinon contexte courant ou séance unique du contexte

Options :
      --explain                      Détaille chaque unité Map (éléments regroupés, jetons estimés)
      --provider <PROVIDER>          Profil fournisseur à inspecter ; défaut : fournisseur digest sélectionné
      --model <MODEL>                Modèle attendu ; doit correspondre à celui du profil (un autre modèle exige son propre profil)
      --detail-level <DETAIL_LEVEL>  Niveau de détail planifié : concise, standard ou detailed ; défaut global Nemo [valeurs possibles : concise, standard, detailed]
      --packet <PACKET>              Paquet préparé facultatif ; défaut : dernier paquet de la séance
      --instructions <INSTRUCTIONS>  Consigne ponctuelle qui complète le prompt Nemo
      --instructions-file <FILE>     Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB)
```

Le plan compte aussi la charge du run : appels IA (Map, Reduce par le modèle, questions des sources ; l'enrichissement n'est pas compté), jetons envoyés et rapport à la taille des sources. La ligne « Charge » porte la pastille `VOLUMINEUX` ou `ACCORD REQUIS` quand un seuil `workload.*` est atteint, suivie de l'avis qui nomme les moyens de réduire. Le code de sortie reste 0 ; `--json` ajoute `workload`, `assessment` et `source_questions_plan` à `data`.

## `nemo digest estimate`

```text
Estime les jetons d'entrée et de sortie du run, sans appel fournisseur

Utilisation : nemo digest estimate [OPTIONS] [SESSION]

Arguments :
  [SESSION]  Référence de séance ; sinon contexte courant ou séance unique du contexte

Options :
      --provider <PROVIDER>          Profil fournisseur à estimer ; défaut : fournisseur digest sélectionné
      --model <MODEL>                Modèle attendu ; doit correspondre à celui du profil (un autre modèle exige son propre profil)
      --detail-level <DETAIL_LEVEL>  Niveau de détail planifié : concise, standard ou detailed ; défaut global Nemo [valeurs possibles : concise, standard, detailed]
      --packet <PACKET>              Paquet préparé facultatif ; défaut : dernier paquet de la séance
      --instructions <INSTRUCTIONS>  Consigne ponctuelle qui complète le prompt Nemo
      --instructions-file <FILE>     Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB)
```

L'estimation affiche la même ligne « Charge » et le même avis que `nemo digest plan`.

## `nemo digest run`

```text
Génère un digest à relire ; reprend un run incomplet ou réutilise un run terminé aux mêmes entrées (`--recompute`, `--resume`, `--abandon` pour décider autrement)

Utilisation : nemo digest run [OPTIONS] [SESSION]

Arguments :
  [SESSION]  Référence de séance ; sinon contexte courant ou séance unique du contexte

Options :
      --provider <PROVIDER>          Identifiant du profil dans `nemo config providers`; défaut : profil sélectionné
      --model <MODEL>                Modèle attendu ; doit correspondre à celui du profil (un autre modèle exige son propre profil)
      --detail-level <DETAIL_LEVEL>  Niveau de détail : concise, standard ou detailed ; défaut global Nemo [valeurs possibles : concise, standard, detailed]
      --packet <PACKET_REFERENCE>    Référence complète ou courte du paquet préparé ; défaut : paquet actif (le dernier choisi par `digest prepare`)
      --instructions <INSTRUCTIONS>  Consigne ponctuelle qui complète le prompt Nemo
      --instructions-file <FILE>     Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB)
      --no-fallback                  Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives [alias : --primary-only]
      --recompute                    Recalcule entièrement, même si un run terminé existe aux mêmes entrées
      --abandon                      Abandonne les runs incomplets de la séance, puis recalcule sur les entrées actuelles
      --resume <RUN>                 Reprend ce run incomplet avec ses entrées, son profil et son modèle d'origine ; si les limites du modèle ont changé, aucune étape validée n'est réutilisable et tout est rejoué
      --enrich                       Ajoute des compléments pédagogiques hors sources, marqués et à revoir (default `digest.enrichment`)
      --no-enrich                    Désactive l'enrichissement même si le default `digest.enrichment` l'active
```

Avant toute génération, `digest run` calcule sans appel IA l'empreinte métier des entrées. Cette empreinte couvre la version sémantique Digest, les sources du paquet, le niveau de détail, la consigne et l'activation de l'enrichissement (`--enrich`/`--no-enrich`, default `digest.enrichment`) ; le profil et le modèle sont comparés à part. La commande examine ensuite les runs de la séance :

- **Dans un terminal**, sans `--json` ni `--no-interactive`, Nemo pose une question dès qu'un run existe : reprendre, abandonner, réutiliser, recalculer ou annuler.
- **Sinon**, Nemo applique les règles automatiques :
  - Un run incomplet aux mêmes entrées est repris ; seules ses étapes non validées sont rejouées. Si les limites du profil ont changé depuis, le découpage change et aucune étape validée n'est réutilisable : tout est rejoué, et le résultat l'indique (`disposition: resumed_replayed`).
  - Un run terminé aux mêmes entrées est renvoyé tel quel (`disposition: reused_existing`), sans nouveau run ni appel fournisseur.
  - Un run incomplet sur d'autres entrées bloque la génération jusqu'à `--resume <run>` ou `--abandon`.
- `--recompute` crée toujours un nouveau run. Il est refusé tant qu'un run incomplet attend une décision.
- `--abandon` annule les runs incomplets de la séance, puis recalcule.
- Les runs de l'ancien pipeline ne bloquent jamais une génération.

**Charge et accord.** Avant tout job, dossier de run ou appel fournisseur, `digest run` mesure la charge du plan (voir `nemo digest plan`) :

- à partir de `workload.warn_calls` appels ou `workload.warn_amplification` × la taille des sources (les seuils en × ne comptent qu'à partir de 8 appels), un avis « Digest volumineux » est écrit sur la sortie d'erreur (masqué par `--quiet`) et le digest se lance, avec ou sans terminal ;
- à partir de `workload.confirm_calls` appels ou `workload.confirm_amplification` ×, un terminal pose la question (réponse par défaut « non » : un refus n'envoie rien et se termine par le code 0) ; sans terminal, avec `--json` ou `--no-interactive`, la commande s'arrête avec le code 2 tant que `--yes` manque, sans rien créer ni envoyer ;
- une reprise (`--resume`, `digest resume` ou reprise automatique) mesure seulement les étapes qui restent, et ne redemande pas un accord déjà consigné tant que le plan n'a pas grandi ; un run terminé réutilisé n'envoie rien et n'est pas gardé ;
- l'avis nomme les moyens de réduire (moins de documents avec `digest prepare --exclude`, sources condensées, profil à plus grande fenêtre avec `--provider`, fenêtre déclarée du profil) et rappelle que les petits modèles locaux conviennent mieux à la compaction et à la transcription qu'au digest ;
- `0` désactive un seuil : `nemo config defaults set workload.confirm_calls 0` et `workload.confirm_amplification 0` rétablissent l'ancien comportement sans accord.

`nemo topics suggest` et `nemo questions generate` appliquent la même règle à leur propre plan. `nemo compact run`, la transcription et le quiz ne sont pas gardés.

## `nemo digest resume`

```text
Reprend un run Digest échoué ou interrompu : seules les étapes non validées sont rejouées

Utilisation : nemo digest resume [OPTIONS] <RUN_REFERENCE>

Arguments :
  <RUN_REFERENCE>  Référence courte ou complète du run Digest échoué ou interrompu

Options :
      --no-fallback     Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives [alias : --primary-only]
```

## `nemo digest runs`

```text
Liste, inspecte et sélectionne les runs Digest (reprenables, à vérifier ou valides)

Utilisation : nemo digest runs [OPTIONS] <COMMAND>

Commandes :
  list    Liste les derniers runs Digest reprenables ou nécessitant une vérification
  show    Affiche le diagnostic d'un run : étapes, budgets, usage IA enregistré et opération nemo-ai
  select  Sélectionne un run digest précis ou le dernier run valide d'une séance
```

## `nemo digest runs list`

```text
Liste les derniers runs Digest reprenables ou nécessitant une vérification

Utilisation : nemo digest runs list [OPTIONS]

Options :
      --limit <LIMIT>   Nombre maximal de runs affichés [défaut : 20]
```

## `nemo digest runs show`

```text
Affiche le diagnostic d'un run : étapes, budgets, usage IA enregistré et opération nemo-ai

Utilisation : nemo digest runs show [OPTIONS] <RUN_REF>

Arguments :
  <RUN_REF>  Référence du run Digest (identifiant complet ou court)

Options :
      --budget          Limite l'affichage au profil, au modèle, au mode et au rapport de budget
```

## `nemo digest runs select`

```text
Sélectionne un run digest précis ou le dernier run valide d'une séance

Utilisation : nemo digest runs select [OPTIONS]

Options :
      --session <SESSION>  Référence de séance ; sinon contexte courant ou séance unique du contexte
      --run <RUN>          Run Digest à sélectionner ; absent, le dernier run valide de la séance
```

## `nemo review`

```text
Consulte, corrige, approuve ou adopte les éléments d'un digest

Utilisation : nemo review [OPTIONS] <RUN_REFERENCE> [COMMAND]

Commandes :
  approve  Approuve un élément après vérification humaine
  reject   Rejette un élément avec un motif conservé dans l'historique
  edit     Corrige le contenu, le LaTeX et/ou l'explication ; l'élément repasse en attente
  adopt    Adopte uniquement les éléments approuvés en notes Markdown versionnées

Arguments :
  <RUN_REFERENCE>  Référence courte ou complète du run digest
```

## `nemo review approve`

```text
Approuve un élément après vérification humaine

Utilisation : nemo review <RUN_REFERENCE> approve [OPTIONS] <ITEM_ID>

Arguments :
  <ITEM_ID>  Identifiant exact de l'élément dans le digest du run
```

## `nemo review reject`

```text
Rejette un élément avec un motif conservé dans l'historique

Utilisation : nemo review <RUN_REFERENCE> reject [OPTIONS] <ITEM_ID>

Arguments :
  <ITEM_ID>  Identifiant exact de l'élément dans le digest du run

Options :
      --reason <REASON>  Motif du rejet (2 000 caractères max) ; défaut : « rejeté lors de la revue humaine »
```

## `nemo review edit`

```text
Corrige le contenu, le LaTeX et/ou l'explication ; l'élément repasse en attente

Utilisation : nemo review <RUN_REFERENCE> edit [OPTIONS] <ITEM_ID>

Arguments :
  <ITEM_ID>  Identifiant exact de l'élément dans le digest du run

Options :
      --content <CONTENT>          Contenu corrigé (20 000 caractères max)
      --latex <LATEX>              LaTeX corrigé (20 000 caractères max)
      --explanation <EXPLANATION>  Explication corrigée (20 000 caractères max)
```

## `nemo review adopt`

```text
Adopte uniquement les éléments approuvés en notes Markdown versionnées

Utilisation : nemo review <RUN_REFERENCE> adopt [OPTIONS]
```

## `nemo runs`

```text
Compare les runs Digest immuables d'une même séance

Utilisation : nemo runs [OPTIONS] <COMMAND>

Commandes :
  diff  Compare le run indiqué au précédent run réussi de sa séance ou à une base explicite
```

## `nemo runs diff`

```text
Compare le run indiqué au précédent run réussi de sa séance ou à une base explicite

Utilisation : nemo runs diff [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Run cible à comparer

Options :
      --against <RUN>   Run de base antérieur ; sans cette option, le précédent run valide est choisi
```

## `nemo topics`

```text
Gère la taxonomie des notions et leurs associations

Utilisation : nemo topics [OPTIONS] <COMMAND>

Commandes :
  list         Liste les notions du cours courant ou de --course
  compare      Signale les doublons exacts ou formulations similaires sans les supprimer
  accumulate   Accumule les notions validées sur plusieurs runs d'une séance en conservant la provenance
  new          Crée une notion canonique manuelle
  rename       Renomme une notion et conserve l'ancien nom comme alias
  merge        Fusionne une notion source dans une notion cible du même cours
  relate       Ajoute une relation orientée entre deux notions du même cours
  unrelate     Retire une relation orientée entre deux notions du même cours
  alias        Gère les alias d'une notion
  relations    Liste les relations entrantes et sortantes d'une notion
  attach       Associe une notion à une séance ou à une ressource
  detach       Retire une association sans supprimer la notion
  suggest      Propose des rattachements de topics pour une séance ; sur des entrées identiques, renvoie les suggestions précédentes sans appel IA (`--recompute` pour recalculer)
  suggestions  Liste les suggestions en attente ou déjà décidées
  accept       Accepte une ou plusieurs suggestions et crée/associe le topic si nécessaire
  reject       Rejette une ou plusieurs suggestions sans modifier la taxonomie
```

## `nemo topics list`

```text
Liste les notions du cours courant ou de --course

Utilisation : nemo topics list [OPTIONS]

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics compare`

```text
Signale les doublons exacts ou formulations similaires sans les supprimer

Utilisation : nemo topics compare [OPTIONS]

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics accumulate`

```text
Accumule les notions validées sur plusieurs runs d'une séance en conservant la provenance

Utilisation : nemo topics accumulate [OPTIONS]

Options :
      --session <SESSION>  Référence de séance ; sinon contexte courant ou séance unique du contexte
      --run <RUNS>         Run à inclure (préfixe d'identifiant) ; option répétable ; absent, tous les runs de la séance
```

## `nemo topics new`

```text
Crée une notion canonique manuelle

Utilisation : nemo topics new [OPTIONS] <NAME>

Arguments :
  <NAME>  Nom de la notion

Options :
      --course <COURSE>            Cours propriétaire ; à défaut, cours courant ou cours unique de l'année active
      --parent <PARENT>            Topic parent facultatif, obligatoirement du même cours
      --alias <ALIASES>            Alias de recherche ; l'option peut être répétée
      --description <DESCRIPTION>  Description courte de la notion
```

## `nemo topics rename`

```text
Renomme une notion et conserve l'ancien nom comme alias

Utilisation : nemo topics rename [OPTIONS] <REFERENCE> <NAME>

Arguments :
  <REFERENCE>  Notion : nom, slug, alias, identifiant complet ou court
  <NAME>       Nouveau nom ; l'ancien est conservé comme alias

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics merge`

```text
Fusionne une notion source dans une notion cible du même cours

Utilisation : nemo topics merge [OPTIONS] <SOURCE> <TARGET>

Arguments :
  <SOURCE>  Notion absorbée : nom, slug, alias, identifiant complet ou court
  <TARGET>  Notion conservée : nom, slug, alias, identifiant complet ou court

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics relate`

```text
Ajoute une relation orientée entre deux notions du même cours

Utilisation : nemo topics relate [OPTIONS] --kind <KIND> <SOURCE> <TARGET>

Arguments :
  <SOURCE>  Notion d'origine de la relation : nom, slug, alias, identifiant complet ou court
  <TARGET>  Notion de destination de la relation : nom, slug, alias, identifiant complet ou court

Options :
      --kind <KIND>      related_to, prerequisite_of, part_of ou contrasts_with
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics unrelate`

```text
Retire une relation orientée entre deux notions du même cours

Utilisation : nemo topics unrelate [OPTIONS] --kind <KIND> <SOURCE> <TARGET>

Arguments :
  <SOURCE>  Notion d'origine de la relation : nom, slug, alias, identifiant complet ou court
  <TARGET>  Notion de destination de la relation : nom, slug, alias, identifiant complet ou court

Options :
      --kind <KIND>      related_to, prerequisite_of, part_of ou contrasts_with
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics alias`

```text
Gère les alias d'une notion

Utilisation : nemo topics alias [OPTIONS] <COMMAND>

Commandes :
  add     Ajoute un alias à une notion (32 au plus ; au-delà, retire-en un d'abord)
  remove  Retire un alias d'une notion (le nom et le slug ne se retirent pas)
```

## `nemo topics alias add`

```text
Ajoute un alias à une notion (32 au plus ; au-delà, retire-en un d'abord)

Utilisation : nemo topics alias add [OPTIONS] <REFERENCE> <ALIAS>

Arguments :
  <REFERENCE>  Notion : nom, slug, alias, identifiant complet ou court
  <ALIAS>      Alias à ajouter

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics alias remove`

```text
Retire un alias d'une notion (le nom et le slug ne se retirent pas)

Utilisation : nemo topics alias remove [OPTIONS] <REFERENCE> <ALIAS>

Arguments :
  <REFERENCE>  Notion : nom, slug, alias, identifiant complet ou court
  <ALIAS>      Alias à retirer

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics relations`

```text
Liste les relations entrantes et sortantes d'une notion

Utilisation : nemo topics relations [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Notion : nom, slug, alias, identifiant complet ou court

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo topics attach`

```text
Associe une notion à une séance ou à une ressource

Utilisation : nemo topics attach [OPTIONS] <TOPIC>

Arguments :
  <TOPIC>  Notion : nom, slug, alias, identifiant complet ou court

Options :
      --session <SESSION>    Séance cible ; défaut : séance active ; exclusif avec --material
      --material <MATERIAL>  Ressource cible ; exclusif avec --session
```

## `nemo topics detach`

```text
Retire une association sans supprimer la notion

Utilisation : nemo topics detach [OPTIONS] <TOPIC>

Arguments :
  <TOPIC>  Notion : nom, slug, alias, identifiant complet ou court

Options :
      --session <SESSION>    Séance cible ; défaut : séance active ; exclusif avec --material
      --material <MATERIAL>  Ressource cible ; exclusif avec --session
```

## `nemo topics suggest`

```text
Propose des rattachements de topics pour une séance ; sur des entrées identiques, renvoie les suggestions précédentes sans appel IA (`--recompute` pour recalculer)

Utilisation : nemo topics suggest [OPTIONS] [SESSION]

Arguments :
  [SESSION]  Séance cible ; sinon séance active ou séance unique du contexte

Options :
      --provider <PROVIDER>  Profil fournisseur ; défaut : fournisseur `text_generation` sélectionné
      --model <MODEL>        Modèle attendu ; doit correspondre à celui du profil
      --recompute            Recalcule même si les entrées sont identiques ; une proposition de même cible remplace la suggestion encore en attente
```

## `nemo topics suggestions`

```text
Liste les suggestions en attente ou déjà décidées

Utilisation : nemo topics suggestions [OPTIONS]

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
      --state <STATE>    pending, accepted ou rejected
```

## `nemo topics accept`

```text
Accepte une ou plusieurs suggestions et crée/associe le topic si nécessaire

Utilisation : nemo topics accept [OPTIONS] <SUGGESTION>...

Arguments :
  <SUGGESTION>...  Suggestions : identifiant complet ou court
```

## `nemo topics reject`

```text
Rejette une ou plusieurs suggestions sans modifier la taxonomie

Utilisation : nemo topics reject [OPTIONS] <SUGGESTION>...

Arguments :
  <SUGGESTION>...  Suggestions : identifiant complet ou court
```

## `nemo questions`

```text
Gère la banque de questions et ses versions immuables

Utilisation : nemo questions [OPTIONS] <COMMAND>

Commandes :
  generate    Génère des questions brouillon depuis les éléments approuvés d'un digest
  new         Crée une question en brouillon depuis un fichier JSON validé ou affiche un exemple
  list        Liste les questions du cours courant ou de --course
  compare     Signale les doublons exacts ou formulations similaires sans suppression
  accumulate  Accumule les questions validées sur plusieurs runs d'une séance en conservant la provenance
  show        Affiche une question et toutes ses versions
  versions    Liste les versions immuables d'une question
  revise      Crée une nouvelle version brouillon ou affiche un exemple de fichier
  archive     Archive une ou plusieurs questions et toutes leurs versions sans les supprimer
```

## `nemo questions generate`

```text
Génère des questions brouillon depuis les éléments approuvés d'un digest

Utilisation : nemo questions generate [OPTIONS] --run <RUN>

Options :
      --run <RUN>                      Run digest dont les éléments approuvés serviront de base
      --topic <TOPICS>                 Topics acceptés à utiliser ; sinon ceux acceptés pour la séance du run
      --provider <PROVIDER>            Profil fournisseur ; défaut : fournisseur `text_generation` sélectionné
      --model <MODEL>                  Modèle du profil pour cette génération uniquement
      --max-questions <MAX_QUESTIONS>  Nombre maximal de questions candidates ; défaut global Nemo
      --no-fallback                    Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives [alias : --primary-only]
      --recompute                      Recalcule même si les entrées sont identiques ; les énoncés déjà présents ne sont pas recréés
```

## `nemo questions new`

```text
Crée une question en brouillon depuis un fichier JSON validé ou affiche un exemple

Utilisation : nemo questions new [OPTIONS]

Options :
      --input <INPUT>    Fichier JSON UTF-8 décrivant le contenu de la question (requis sauf avec --example)
      --example          Affiche des exemples valides pour chaque type de question
      --course <COURSE>  Cours propriétaire ; à défaut, cours courant ou cours unique du contexte
```

## `nemo questions list`

```text
Liste les questions du cours courant ou de --course

Utilisation : nemo questions list [OPTIONS]

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
      --state <STATE>    draft, active, disabled ou archived
      --limit <LIMIT>    Nombre maximal de questions (1 à 500) [défaut : 50]
```

## `nemo questions compare`

```text
Signale les doublons exacts ou formulations similaires sans suppression

Utilisation : nemo questions compare [OPTIONS]

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
      --limit <LIMIT>    Nombre maximal de questions comparées (1 à 2000) [défaut : 500]
```

## `nemo questions accumulate`

```text
Accumule les questions validées sur plusieurs runs d'une séance en conservant la provenance

Utilisation : nemo questions accumulate [OPTIONS]

Options :
      --session <SESSION>  Référence de séance ; sinon contexte courant ou séance unique du contexte
      --run <RUNS>         Run à inclure (préfixe d'identifiant) ; option répétable ; absent, tous les runs de la séance
```

## `nemo questions show`

```text
Affiche une question et toutes ses versions

Utilisation : nemo questions show [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Question : identifiant complet ou court

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo questions versions`

```text
Liste les versions immuables d'une question

Utilisation : nemo questions versions [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Question : identifiant complet ou court

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo questions revise`

```text
Crée une nouvelle version brouillon ou affiche un exemple de fichier

Utilisation : nemo questions revise [OPTIONS] [REFERENCE]

Arguments :
  [REFERENCE]  Référence de la question (requise sauf avec --example)

Options :
      --input <INPUT>    Fichier JSON UTF-8 contenant le nouveau contenu complet (requis sauf avec --example)
      --example          Affiche des exemples valides pour chaque type de question
      --course <COURSE>  Cours propriétaire ; à défaut, cours courant ou cours unique du contexte
```

## `nemo questions archive`

```text
Archive une ou plusieurs questions et toutes leurs versions sans les supprimer

Utilisation : nemo questions archive [OPTIONS] <QUESTION>...

Arguments :
  <QUESTION>...  Questions : identifiant complet ou court

Options :
      --course <COURSE>  Cours cible ; sinon cours courant ou cours unique de l'année active
```

## `nemo iter`

```text
Revue humaine itérative, élément par élément, des propositions de digest, topics ou questions

Utilisation : nemo iter [OPTIONS] [COMMAND]

Commandes :
  start    Démarre une itération de revue depuis un type de propositions
  show     Affiche l'itération courante et ses derniers choix
  history  Consulte les dernières itérations, réponses et corrections humaines
  resume   Reprend l'itération suspendue à sa position sauvegardée
  pause    Suspend l'itération courante pour la reprendre plus tard
  choose   Enregistre ou remplace le choix d'un élément sans l'appliquer
  respond  Enregistre une réponse ou un avis libre pour un élément
  correct  Enregistre une correction structurée d'un élément de digest
  all      Applique le même choix provisoire à tous les éléments
  revise   Revoit les choix en conservant les dernières options sélectionnées
  confirm  Confirme le récapitulatif et applique les décisions du type de revue
  cancel   Annule l'itération ; aucun élément métier n'est modifié
```

## `nemo iter start`

```text
Démarre une itération de revue depuis un type de propositions

Utilisation : nemo iter start [OPTIONS] <KIND>

Arguments :
  <KIND>  Adaptateur à revoir : topics, digest ou questions

Options :
      --session <SESSION>  Séance dont revoir les suggestions (`kind=topics` uniquement)
      --course <COURSE>    Cours ciblé (`kind=topics` ou `questions`) ; sinon cours courant ou cours unique de l'année active
      --run <RUN>          Run de digest pour `kind=digest`
```

## `nemo iter show`

```text
Affiche l'itération courante et ses derniers choix

Utilisation : nemo iter show [OPTIONS]
```

## `nemo iter history`

```text
Consulte les dernières itérations, réponses et corrections humaines

Utilisation : nemo iter history [OPTIONS]

Options :
      --limit <LIMIT>   Nombre maximal d'itérations à afficher (1 à 100) [défaut : 10]
```

## `nemo iter resume`

```text
Reprend l'itération suspendue à sa position sauvegardée

Utilisation : nemo iter resume [OPTIONS]
```

## `nemo iter pause`

```text
Suspend l'itération courante pour la reprendre plus tard

Utilisation : nemo iter pause [OPTIONS]
```

## `nemo iter choose`

```text
Enregistre ou remplace le choix d'un élément sans l'appliquer

Utilisation : nemo iter choose [OPTIONS] <ITEM> <OPTION>

Arguments :
  <ITEM>    Élément de l'itération courante : référence complète ou courte
  <OPTION>  Clé d'option proposée : accept ou approve, reject, defer, respond ; correct pour un digest
```

## `nemo iter respond`

```text
Enregistre une réponse ou un avis libre pour un élément

Utilisation : nemo iter respond [OPTIONS] <ITEM> <TEXT>

Arguments :
  <ITEM>  Élément de l'itération courante : référence complète ou courte
  <TEXT>  Réponse ou avis libre (8 000 caractères max)
```

## `nemo iter correct`

```text
Enregistre une correction structurée d'un élément de digest

Utilisation : nemo iter correct [OPTIONS] <ITEM>

Arguments :
  <ITEM>  Élément de l'itération courante : référence complète ou courte

Options :
      --content <CONTENT>          Contenu corrigé (20 000 caractères max)
      --latex <LATEX>              LaTeX corrigé (20 000 caractères max)
      --explanation <EXPLANATION>  Explication corrigée (20 000 caractères max)
```

## `nemo iter all`

```text
Applique le même choix provisoire à tous les éléments

Utilisation : nemo iter all [OPTIONS] <OPTION>

Arguments :
  <OPTION>  Clé d'option appliquée à chaque élément : accept ou approve, reject, defer, respond
```

## `nemo iter revise`

```text
Revoit les choix en conservant les dernières options sélectionnées

Utilisation : nemo iter revise [OPTIONS] [ITEM]

Arguments :
  [ITEM]  Élément à partir duquel reprendre la revue ; absent, le premier élément
```

## `nemo iter confirm`

```text
Confirme le récapitulatif et applique les décisions du type de revue

Utilisation : nemo iter confirm [OPTIONS]
```

## `nemo iter cancel`

```text
Annule l'itération ; aucun élément métier n'est modifié

Utilisation : nemo iter cancel [OPTIONS]
```

## `nemo quiz`

```text
Démarre, reprend, consulte et exporte les quiz

Utilisation : nemo quiz [OPTIONS] [COMMAND]

Commandes :
  resume       Reprend une session en cours par référence complète ou courte
  abandon      Abandonne explicitement une ou plusieurs sessions en cours
  show         Affiche une session et ses réponses enregistrées sans la modifier
  sessions     Liste les sessions récentes
  export-anki  Exporte les questions actives approuvées au format Anki TSV
  web          Démarre un quiz dans le navigateur ou sur un iPhone du réseau local

Options :
      --course <COURSE>
          Cours propriétaire ; à défaut, cours courant ou cours unique du contexte
      --topic <TOPICS>
          Notion incluse ; l'option peut être répétée
      --resource <RESOURCES>
          Ressource utilisée pour filtrer les questions du quiz ; l'option peut être répétée
      --mode <MODE>
          Mode du moteur de composition (seul le mode déterministe est disponible ici) [défaut : deterministic] [valeurs possibles : deterministic]
      --count <COUNT>
          Nombre de questions souhaité (1 à 100) ; défaut global Nemo
      --repeat-after-days <REPEAT_AFTER_DAYS>
          Jours minimum avant de reproposer une question déjà répondue ; défaut global Nemo
      --answer <ANSWERS>
          Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
```

## `nemo quiz resume`

```text
Reprend une session en cours par référence complète ou courte

Utilisation : nemo quiz resume [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Session de quiz : identifiant complet ou court

Options :
      --answer <ANSWERS>      Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
      --resource <RESOURCES>  Ressource utilisée pour filtrer les questions du quiz ; l'option peut être répétée
```

## `nemo quiz abandon`

```text
Abandonne explicitement une ou plusieurs sessions en cours

Utilisation : nemo quiz abandon [OPTIONS] <QUIZ_SESSION>...

Arguments :
  <QUIZ_SESSION>...  Sessions de quiz : identifiant complet ou court

Options :
      --resource <RESOURCES>  Ressource utilisée pour filtrer les questions du quiz ; l'option peut être répétée
```

## `nemo quiz show`

```text
Affiche une session et ses réponses enregistrées sans la modifier

Utilisation : nemo quiz show [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Session de quiz : identifiant complet ou court

Options :
      --resource <RESOURCES>  Ressource utilisée pour filtrer les questions du quiz ; l'option peut être répétée
```

## `nemo quiz sessions`

```text
Liste les sessions récentes

Utilisation : nemo quiz sessions [OPTIONS]

Options :
      --course <COURSE>       Limite aux sessions de ce cours ; sinon tous les cours
      --limit <LIMIT>         Nombre maximal de sessions affichées [défaut : 20]
      --resource <RESOURCES>  Ressource utilisée pour filtrer les questions du quiz ; l'option peut être répétée
```

## `nemo quiz export-anki`

```text
Exporte les questions actives approuvées au format Anki TSV

Utilisation : nemo quiz export-anki [OPTIONS] --output <OUTPUT>

Options :
      --output <OUTPUT>       Fichier TSV de destination ; il doit ne pas exister
      --course <COURSE>       Cours cible ; sinon cours courant ou cours unique de l'année active
      --topic <TOPICS>        Filtre inclusif par notion ; option répétable
      --resource <RESOURCES>  Ressource utilisée pour filtrer les questions du quiz ; l'option peut être répétée
```

## `nemo quiz web`

```text
Démarre un quiz dans le navigateur ou sur un iPhone du réseau local

Utilisation : nemo quiz web [OPTIONS]

Options :
      --lan                   Autorise explicitement les connexions depuis le réseau local
      --ttl <TTL>             Durée de validité du serveur et du jeton (1 à 1440 minutes) [défaut : 30]
      --resource <RESOURCES>  Ressource utilisée pour filtrer les questions du quiz ; l'option peut être répétée
```

## `nemo stats`

```text
Affiche les statistiques locales

Utilisation : nemo stats [OPTIONS]

Options :
      --course <COURSE>  Cours propriétaire ; à défaut, cours courant ou cours unique du contexte
      --topic <TOPICS>   Filtre inclusif par notion ; option répétable
      --sessions         Affiche aussi les sessions individuelles
```

## `nemo ai`

```text
Consulte les opérations du moteur nemo-ai et la consommation IA enregistrée

Utilisation : nemo ai [OPTIONS] <COMMAND>

Commandes :
  list       Liste les opérations du moteur nemo-ai du vault, les plus récentes d'abord
  show       Inspecte une opération : état, rapport et unités validées (checkpoints)
  usage      Consommation enregistrée par nemo-ai (tous vaults), avec filtres et regroupement
  cooldowns  Pauses (cooldowns) actives des profils après des erreurs transitoires répétées
```

## `nemo ai list`

```text
Liste les opérations du moteur nemo-ai du vault, les plus récentes d'abord

Utilisation : nemo ai list [OPTIONS]

Options :
      --type <OPERATION_TYPE>  Type d'opération : digest, digest_source_questions, digest_enrichment, question_drafts, topic_suggestions…
      --limit <LIMIT>          Nombre maximal d'opérations affichées [défaut : 20]
```

## `nemo ai show`

```text
Inspecte une opération : état, rapport et unités validées (checkpoints)

Utilisation : nemo ai show [OPTIONS] <OPERATION_ID>

Arguments :
  <OPERATION_ID>  Identifiant complet ou référence courte de l'opération (voir `nemo ai list`)
```

## `nemo ai usage`

```text
Consommation enregistrée par nemo-ai (tous vaults), avec filtres et regroupement

Utilisation : nemo ai usage [OPTIONS]

Options :
      --days <DAYS>            Fenêtre en jours, jusqu'à maintenant ; défaut : tout l'historique
      --operation <OPERATION>  Une opération précise (toutes ses exécutions et reprises)
      --type <OPERATION_TYPE>  Type d'opération (digest, question_drafts…)
      --provider <PROVIDER>    Profil fournisseur
      --model <MODEL>          Modèle
      --by <BY>                Regroupe les totaux par profil, type de fournisseur, modèle, capacité, type d'opération (digest, question_drafts...) ou jour UTC (le jour d'un appel se compte à minuit UTC, pas à l'heure du coffre) [valeurs possibles : profile, kind, model, capability, operation, day]
```

## `nemo ai cooldowns`

```text
Pauses (cooldowns) actives des profils après des erreurs transitoires répétées

Utilisation : nemo ai cooldowns [OPTIONS] [COMMAND]

Commandes :
  list   Liste les cooldowns actifs (comportement par défaut)
  clear  Lève le cooldown d'un profil, ou de tous avec `--all` ; les quotas ne sont pas touchés
```

## `nemo ai cooldowns list`

```text
Liste les cooldowns actifs (comportement par défaut)

Utilisation : nemo ai cooldowns list [OPTIONS]
```

## `nemo ai cooldowns clear`

```text
Lève le cooldown d'un profil, ou de tous avec `--all` ; les quotas ne sont pas touchés

Utilisation : nemo ai cooldowns clear [OPTIONS] [PROFILE]

Arguments :
  [PROFILE]  Identifiant du profil fournisseur

Options :
      --all             Lève tous les cooldowns actifs
```

## `nemo search`

```text
Recherche années, cours, séances, documents et audios, ainsi que le texte indexé

Utilisation : nemo search [OPTIONS] <TERMS>...

Arguments :
  <TERMS>...
          Termes à rechercher ; tous doivent correspondre. Casse, accents et fautes légères sont ignorés

Options :
      --type <KINDS>
          Types cherchés, séparés par des virgules ; défaut : tous les types

          Valeurs possibles :
          - year:     Années académiques
          - course:   Cours
          - session:  Séances
          - document: Documents (PDF, images, textes…)
          - audio:    Ressources audio
          - content:  Texte indexé des documents, transcriptions et notes

      --page <PAGE>
          Page à afficher, à partir de 1

          [défaut : 1]

      --limit <LIMIT>
          Nombre de résultats par page (1 à 100)

          [défaut : 20]

      --use [<N>]
          Fait du résultat numéro N le contexte de travail ; sans N, choix interactif dans la page
```

## `nemo index`

```text
Reconstruit l'index de recherche local

Utilisation : nemo index [OPTIONS] <COMMAND>

Commandes :
  rebuild  Reconstruit l'index FTS5 depuis ses documents canoniques
```

## `nemo index rebuild`

```text
Reconstruit l'index FTS5 depuis ses documents canoniques

Utilisation : nemo index rebuild [OPTIONS]
```

## `nemo open`

```text
Ouvre une ressource Nemo par identifiant, ou un chemin existant

Utilisation : nemo open [OPTIONS] <TARGET>

Arguments :
  <TARGET>  Identifiant court/complet d'une ressource Nemo ou chemin existant
```

## `nemo build`

```text
Compile un document PDF ou consulte le catalogue de construction

Utilisation : nemo build [OPTIONS] [SESSION] [COMMAND]

Commandes :
  list-builds    Liste les fichiers déjà construits et enregistrés pour un cours
  list-elements  Affiche le catalogue PDF d'une séance sans lancer de rendu

Arguments :
  [SESSION]  Référence d'une séance ; sinon contexte courant ou séance unique du contexte

Options :
      --run <RUN>                    Run Digest précis ; absent, le dernier run valide de la séance est utilisé
      --format <FORMAT>              Format demandé : pdf pour compiler, typst pour écrire la source [défaut : pdf] [valeurs possibles : pdf, typst]
      --profile <PROFILE>            Profil pédagogique ; défaut : understanding [défaut : understanding] [valeurs possibles : essential, understanding, practice, exam, complete]
      --include <INCLUDE>            Catégories à inclure à la place du profil
      --resource <RESOURCES>         Ressource source à conserver dans le document ; l'option peut être répétée
      --exclude <EXCLUDE>            Catégories à retirer du profil
      --detail-level <DETAIL_LEVEL>  Variante de contenu à sélectionner sans modifier le contenu canonique [défaut : standard] [valeurs possibles : compact, standard, detailed]
      --open                         Ouvre le fichier produit avec l'application système associée
      --output <OUTPUT>              Écrit un nouveau fichier de sortie ; sans cette option, un nom Nemo unique est choisi
      --theme <THEME>                Thème personnalisé installé via `nemo config pdf theme init`
      --theme-file <THEME_FILE>      Charge un thème TOML local sans template personnalisé
```

## `nemo build list-builds`

```text
Liste les fichiers déjà construits et enregistrés pour un cours

Utilisation : nemo build list-builds [OPTIONS] --course <COURSE>

Options :
      --course <COURSE>  Référence du cours à inspecter
```

## `nemo build list-elements`

```text
Affiche le catalogue PDF d'une séance sans lancer de rendu

Utilisation : nemo build list-elements [OPTIONS] [SESSION]

Arguments :
  [SESSION]  Référence d'une séance ; sinon contexte courant ou séance unique du contexte

Options :
      --run <RUN>                    Run Digest précis ; absent, le dernier run valide de la séance est utilisé
      --profile <PROFILE>            Profil pédagogique utilisé pour présenter la sélection [valeurs possibles : essential, understanding, practice, exam, complete]
      --include <INCLUDE>            Catégories à inclure à la place du profil
      --exclude <EXCLUDE>            Catégories à retirer du profil
      --resource <RESOURCES>         Ressource source à conserver dans le catalogue ; l'option peut être répétée
      --detail-level <DETAIL_LEVEL>  Variante de contenu à sélectionner sans modifier le contenu canonique [valeurs possibles : compact, standard, detailed]
```

`nemo build list-builds --course <cours>` liste les sorties PDF et Typst cataloguées, leur disponibilité et leur commande `nemo open`. `nemo build list-elements [séance]` montre le catalogue de contenu avant rendu. Les nouvelles sorties sont cataloguées automatiquement; les fichiers créés avant cette fonctionnalité ou en dehors de `nemo build` ne sont pas ajoutés rétroactivement.

## `nemo jobs`

```text
Consulte et pilote les traitements enregistrés

Utilisation : nemo jobs [OPTIONS] <COMMAND>

Commandes :
  list    Liste les jobs récents
  show    Affiche un job et son historique de tentatives
  retry   Indique la commande qui relance un job échoué ou interrompu (aucun job n'est remis en file)
  cancel  Annule un ou plusieurs jobs en attente ou en cours
```

## `nemo jobs list`

```text
Liste les jobs récents

Utilisation : nemo jobs list [OPTIONS]

Options :
      --state <STATE>   Filtre les jobs par état
      --limit <LIMIT>   Nombre maximal de jobs (1 à 100) [défaut : 20]
```

## `nemo jobs show`

```text
Affiche un job et son historique de tentatives

Utilisation : nemo jobs show [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Job : identifiant complet ou préfixe
```

Chaque run réussi conserve dans SQLite l'empreinte SHA-256 et la taille de sa sortie,
ainsi que celles de son manifeste d'entrée quand celui-ci existe. Ces valeurs restent
consultables avec `--json` après le retrait du dossier du run.

## `nemo jobs retry`

```text
Indique la commande qui relance un job échoué ou interrompu (aucun job n'est remis en file)

Utilisation : nemo jobs retry [OPTIONS] <JOB>...

Arguments :
  <JOB>...  Jobs : identifiant complet ou préfixe
```

## `nemo jobs cancel`

```text
Annule un ou plusieurs jobs en attente ou en cours

Une extraction PDF s'arrête à la fin de la page en cours. Une normalisation audio ou une transcription arrête FFmpeg et Whisper ; une transcription distante s'arrête après le morceau en cours d'envoi, sans en demander d'autre. Aucun résultat partiel n'est enregistré ; les morceaux déjà reçus d'une transcription distante sont conservés. Un digest s'arrête aussitôt ; le fournisseur peut quand même facturer l'appel déjà parti.

Utilisation : nemo jobs cancel [OPTIONS] <JOB>...

Arguments :
  <JOB>...  Jobs : identifiant complet ou préfixe
```

## `nemo backup`

```text
Crée, liste et vérifie les sauvegardes du vault

Utilisation : nemo backup [OPTIONS] [COMMAND]

Commandes :
  list    Liste les sauvegardes du vault sans recalculer leurs empreintes
  verify  Vérifie le manifest, les SHA-256 et l'inventaire d'une sauvegarde
  prune   Prévisualise ou applique une rétention de sauvegardes vérifiées
  remove  Retire une sauvegarde locale en protégeant la plus récente vérifiée

Options :
      --exclude-media   Exclut explicitement les fichiers médias d'origine et les dérivations audio
      --exclude-sensitive  Exclut les originaux confidentiels et leurs dérivations audio
      --verify          Relit indépendamment le manifest et vérifie les empreintes après la copie
```

## `nemo backup list`

```text
Liste les sauvegardes du vault sans recalculer leurs empreintes

Utilisation : nemo backup list [OPTIONS]
```

## `nemo backup verify`

```text
Vérifie le manifest, les SHA-256 et l'inventaire d'une sauvegarde

Utilisation : nemo backup verify [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Sauvegarde du vault : référence courte (celle de `nemo backup list`), UUID complet ou préfixe d'au moins 8 caractères
```

## `nemo backup prune`

```text
Prévisualise ou applique une rétention de sauvegardes vérifiées

Utilisation : nemo backup prune [OPTIONS]

Options :
      --keep <KEEP>     Nombre de sauvegardes vérifiées à garder (au moins une est toujours protégée) [défaut : 5]
```

`nemo backup prune` garde cinq sauvegardes vérifiées par défaut; `--keep N` règle ce nombre.
La commande n'efface rien sans `--yes`, et conserve toujours au moins la dernière copie dont
les empreintes et le payload sont valides. Les sauvegardes invalides restent en place pour
permettre un diagnostic manuel.

## `nemo backup remove`

```text
Retire une sauvegarde locale en protégeant la plus récente vérifiée

Utilisation : nemo backup remove [OPTIONS] <REFERENCE>

Arguments :
  <REFERENCE>  Référence affichée par `nemo backup list`
```

`nemo backup remove REF` affiche la sauvegarde visée et la copie protégée. `--yes` applique
la suppression après une nouvelle vérification. La plus récente sauvegarde intégralement
vérifiée est protégée.

## `nemo restore`

```text
Prévalide ou restaure une sauvegarde du vault

Utilisation : nemo restore [OPTIONS] --to <DESTINATION> <BACKUP_PATH>

Arguments :
  <BACKUP_PATH>  Chemin du dossier de sauvegarde (contenant manifest.json et payload/) ou référence affichée par `nemo backup list`

Options :
      --to <DESTINATION>  Nouveau dossier de destination ; il doit ne pas exister
      --dry-run           Vérifie manifest, empreintes, configuration, migrations et index sans créer la destination
```

## `nemo export`

```text
Exporte une année, un cours, une séance ou un document : package Nemo portable, ou ses seuls documents (ZIP, dossier)

Utilisation : nemo export --output <CHEMIN> <year|course|session|document> <REFERENCE>

Arguments :
  <year|course|session|document>
          Portée exportée : year, course, session ou document

          Valeurs possibles :
          - year:     Une année académique, ses cours et tout leur contenu
          - course:   Un cours, ses séances, documents, notions et questions
          - session:  Une séance, ses documents, digests, notes et questions associées
          - document: Un document, ses dérivations et les questions qui s'appuient dessus

  <REFERENCE>
          Année (libellé ou identifiant), cours, séance ou document à exporter

Options :
  -o, --output <CHEMIN>
          Dossier ou nom du package ; l'extension .nemo-pack est toujours appliquée (ajoutée si absente). Un dossier existant reçoit un fichier nommé d'après l'élément exporté. Avec --format zip : archive .zip ou dossier qui la reçoit ; avec --format folder : dossier de destination

      --format <FORMAT>
          `pack` (défaut) : package Nemo complet. `zip` ou `folder` : uniquement les documents sources (ni transcription, ni extraction, ni digest), sous leur nom d'origine, rangés Année/Cours/Séance ; les documents liés à aucune séance vont dans « Documents du cours »

          Valeurs possibles :
          - pack:   Package Nemo (.nemo-pack) : tout le savoir du cours, réimportable dans un vault
          - zip:    Archive ZIP des seuls documents sources, sous leur nom d'origine
          - folder: Dossier des seuls documents sources, sous leur nom d'origine

          [défaut : pack]

      --compression <COMPRESSION>
          Niveau de compression ; sans perte dans tous les cas

          Valeurs possibles :
          - maximum:  Compression la plus forte (zstd 19, longue fenêtre) ; plus lent à produire
          - balanced: Compromis entre taille et vitesse (zstd 12)
          - fast:     Compression rapide (zstd 3)

          [défaut : maximum]

      --force
          Remplace le fichier de sortie s'il existe déjà

      --include-sensitive
          Inclut les originaux marqués confidentiels dans le package

      --encrypt
          Chiffre le package par phrase secrète (format age), demandée deux fois en saisie masquée

      --passphrase-stdin
          Chiffre le package avec la phrase secrète lue sur l'entrée standard (première ligne)

Exemples :
  nemo export year 2026-2027 --output ~/partages/
  nemo export course anglais --output ./anglais
  nemo export session <SESSION_REF> --output ./seance.nemo-pack --encrypt
  nemo export course anglais --format zip --output ~/Documents/
  nemo export year 2026-2027 --format folder --output ~/Cours
```

## `nemo import`

```text
Inspecte, vérifie, planifie et applique l'import d'un package Nemo

Utilisation : nemo import [OPTIONS] [PACKAGE]
       nemo import <COMMAND>

Commandes :
  inspect  Affiche le contenu d'un package (années, cours, séances, documents et leurs références) sans l'extraire
  verify   Vérifie intégralement un package : structure, empreintes et références
  plan     Vérifie et extrait un package, puis calcule et enregistre le plan d'import
  apply    Applique un plan enregistré (confirmation demandée, sauf --yes)
  list     Liste les plans d'import enregistrés
  abandon  Abandonne un plan non appliqué et libère son extraction

Arguments :
  [PACKAGE]  Package à importer en une étape : vérification, plan, confirmation puis application

Options :
      --into-year <INTO_YEAR>        Année locale cible : fusionne une année, ou accueille un cours importé
      --into-course <INTO_COURSE>    Cours local cible : fusionne un cours, ou accueille une séance ou un document
      --into-session <INTO_SESSION>  Séance locale à laquelle rattacher un document importé
      --only <REF>                   Importe seulement cette année, ce cours, cette séance ou ce document du package (référence affichée par `nemo import inspect`), avec ses dépendances. Répétable ; sans cette option, tout le package est importé
      --passphrase-stdin             Lit la phrase secrète d'un package chiffré sur l'entrée standard (première ligne) ; sans cette option, elle est demandée en saisie masquée si le package est chiffré
      --expect <CODE>                Code de contrôle annoncé par l'expéditeur (XXXX-XXXX-XXXX-XXXX) ; refuse le package s'il diffère
      --dry-run                      S'arrête après le plan, sans rien modifier
      --keep-local                   En cas de conflit de fichier, garde la version locale et range la version importée à part
```

## `nemo import inspect`

```text
Affiche le contenu d'un package (années, cours, séances, documents et leurs références) sans l'extraire

Utilisation : nemo import inspect [OPTIONS] <PACKAGE>

Arguments :
  <PACKAGE>  Fichier package

Options :
      --passphrase-stdin  Lit la phrase secrète d'un package chiffré sur l'entrée standard (première ligne) ; sans cette option, elle est demandée en saisie masquée si le package est chiffré
      --expect <CODE>     Code de contrôle annoncé par l'expéditeur (XXXX-XXXX-XXXX-XXXX) ; refuse le package s'il diffère
```

## `nemo import verify`

```text
Vérifie intégralement un package : structure, empreintes et références

Utilisation : nemo import verify [OPTIONS] <PACKAGE>

Arguments :
  <PACKAGE>  Fichier package

Options :
      --passphrase-stdin  Lit la phrase secrète d'un package chiffré sur l'entrée standard (première ligne) ; sans cette option, elle est demandée en saisie masquée si le package est chiffré
      --expect <CODE>     Code de contrôle annoncé par l'expéditeur (XXXX-XXXX-XXXX-XXXX) ; refuse le package s'il diffère
```

## `nemo import plan`

```text
Vérifie et extrait un package, puis calcule et enregistre le plan d'import

Utilisation : nemo import plan [OPTIONS] <PACKAGE>

Arguments :
  <PACKAGE>  Fichier package

Options :
      --into-year <INTO_YEAR>        Année locale cible : fusionne une année, ou accueille un cours importé
      --into-course <INTO_COURSE>    Cours local cible : fusionne un cours, ou accueille une séance ou un document
      --into-session <INTO_SESSION>  Séance locale à laquelle rattacher un document importé
      --only <REF>                   Importe seulement cette année, ce cours, cette séance ou ce document du package (référence affichée par `nemo import inspect`), avec ses dépendances. Répétable ; sans cette option, tout le package est importé
      --passphrase-stdin             Lit la phrase secrète d'un package chiffré sur l'entrée standard (première ligne) ; sans cette option, elle est demandée en saisie masquée si le package est chiffré
      --expect <CODE>                Code de contrôle annoncé par l'expéditeur (XXXX-XXXX-XXXX-XXXX) ; refuse le package s'il diffère
```

## `nemo import apply`

```text
Applique un plan enregistré (confirmation demandée, sauf --yes)

Utilisation : nemo import apply [OPTIONS] <PLAN>

Arguments :
  <PLAN>  Plan d'import : référence courte (celle de `nemo import list`), identifiant complet ou préfixe

Options :
      --keep-local      En cas de conflit de fichier, garde la version locale et range la version importée à part
```

## `nemo import list`

```text
Liste les plans d'import enregistrés

Utilisation : nemo import list [OPTIONS]
```

## `nemo import abandon`

```text
Abandonne un plan non appliqué et libère son extraction

Utilisation : nemo import abandon [OPTIONS] <PLAN>

Arguments :
  <PLAN>  Plan d'import : référence courte (celle de `nemo import list`), identifiant complet ou préfixe
```

## `nemo history`

```text
Consulte et gère l'historique Git du vault

Utilisation : nemo history [OPTIONS] [-- <GIT_ARGUMENTS>...] [COMMAND]

Commandes :
  status      Affiche l'état du dépôt du vault
  log         Liste les derniers jalons Git
  diff        Affiche les différences depuis REF, ou depuis le dernier commit
  checkpoint  Crée un commit des seuls artefacts versionnables autorisés
  sync        Envoie les commits vers l'upstream configuré après aperçu et confirmation
  restore     Copie un artefact versionné vers une nouvelle destination, sans écrasement

Arguments :
  [GIT_ARGUMENTS]...
```

## `nemo history status`

```text
Affiche l'état du dépôt du vault

Utilisation : nemo history status [OPTIONS]
```

## `nemo history log`

```text
Liste les derniers jalons Git

Utilisation : nemo history log [OPTIONS]

Options :
      --limit <LIMIT>   Nombre d'entrées à afficher (1 à 100) [défaut : 20]
```

## `nemo history diff`

```text
Affiche les différences depuis REF, ou depuis le dernier commit

Utilisation : nemo history diff [OPTIONS] [REFERENCE]

Arguments :
  [REFERENCE]  Révision Git de comparaison ; absente, HEAD
```

## `nemo history checkpoint`

```text
Crée un commit des seuls artefacts versionnables autorisés

Utilisation : nemo history checkpoint [OPTIONS]

Options :
      --message <MESSAGE>  Message du commit ; par défaut, un message daté est généré
```

## `nemo history sync`

```text
Envoie les commits vers l'upstream configuré après aperçu et confirmation

Utilisation : nemo history sync [OPTIONS]
```

## `nemo history restore`

```text
Copie un artefact versionné vers une nouvelle destination, sans écrasement

Utilisation : nemo history restore [OPTIONS] --to <DESTINATION> <REFERENCE> <PATH>

Arguments :
  <REFERENCE>  Révision Git contenant l'artefact
  <PATH>       Chemin de l'artefact versionné, relatif à la racine du vault

Options :
      --to <DESTINATION>  Fichier de destination hors du vault ; il ne doit pas exister
```

## `nemo discover`

```text
Découvre récursivement toutes les commandes, options et contraintes

Utilisation : nemo discover [OPTIONS]

Options :
      --command <COMMAND>  Limite l'arbre à une commande ou un chemin imbriqué (ex. `digest.runs.list`). Les segments peuvent aussi être séparés par des espaces ou `/`
```
