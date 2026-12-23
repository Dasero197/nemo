# Budgets adaptatifs des digests

Un digest est la synthèse structurée d'une séance (définitions, formules,
points clés…), où chaque élément cite ses preuves dans les sources. Cette page
explique comment le produire, comment Nemo découpe le travail selon les
capacités du modèle, ce qui est persisté et comment relancer ou reprendre un
run. Le moteur sous-jacent est décrit dans [Moteur IA `nemo-ai`](./nemo-ai-engine.md),
la configuration des profils dans [Fournisseurs IA](./llm-providers.md) et la
liste exhaustive des options dans la [Référence CLI](./cli-reference.md).

## Flux d'usage typique

Les sous-commandes `nemo digest` s'enchaînent dans cet ordre :

```bash
# 1. Préparer le paquet de sources (documents, transcriptions approuvées) ; aucun appel IA
nemo digest prepare <session-ref>

# 2. (Facultatif) Voir le plan d'exécution et les budgets, sans appel IA
nemo digest plan <session-ref> --explain
nemo digest estimate <session-ref>

# 3. Générer le digest à relire
nemo digest run <session-ref>

# 4. En cas d'échec ou d'interruption : lister puis reprendre
nemo digest runs list
nemo digest resume <run-ref>

# 5. Diagnostic d'un run : étapes, budgets, usage IA, opération nemo-ai
nemo digest runs show <run-ref>
```

Ensuite, le digest se relit avec `nemo iter start digest --run <run-ref>` (ou
`nemo review <run-ref>`), avant d'en tirer des topics et des questions :
voir [Revue humaine interactive](./review-iterations.md),
[Taxonomie des topics](./topics.md) et [Questions et quiz](./questions-and-quizzes.md).

| Commande | Quand l'utiliser | Appel IA |
|---|---|---|
| `digest prepare` | Après avoir importé ou approuvé des sources. Un paquet aux sources inchangées est réutilisé tel quel. `--ocr`, `--exclude <ressource>` ajustent la préparation. | non |
| `digest plan` | Pour savoir si le run sera One-Shot ou Map-Reduce, combien d'unités Map seront envoyées et avec quels budgets (`--explain` détaille chaque unité). | non |
| `digest estimate` | Pour estimer les jetons d'entrée et de sortie avant de lancer un run payant. | non |
| `digest run` | Pour générer, réutiliser ou reprendre le digest de la séance. | oui, sauf réutilisation |
| `digest resume` | Pour reprendre un run échoué ou interrompu avec ses entrées, son profil et son modèle d'origine ; si les limites du profil ont changé depuis, aucune étape validée n'est réutilisable et tout est rejoué (annoncé « étapes rejouées »). | oui, pour les étapes non validées |
| `digest runs list` / `show` / `select` | Lister les runs reprenables ou à vérifier, diagnostiquer un run (étapes, budgets, usage enregistré, opération nemo-ai ; `--budget` pour le seul rapport de budget), sélectionner le run de travail d'une séance. | non |

`plan`, `estimate` et `run` acceptent les mêmes options de profil
(`--provider`, `--model`), de paquet (`--packet`), de niveau de détail
(`--detail-level concise|standard|detailed`) et de consigne
(`--instructions <texte>` ou `--instructions-file <fichier>`), pour que le plan
décrive exactement le run qui sera lancé.

## Ce que produit un run

`nemo digest run` enchaîne trois opérations du moteur `nemo-ai` :

1. **`digest`** : le digest lui-même (One-Shot ou Map-Reduce, Reduce par le modèle).
2. **`digest_source_questions`** : repérage des questions et exercices déjà
   présents dans les sources (toujours).
3. **`digest_enrichment`** : compléments pédagogiques hors sources
   (seulement si l'enrichissement est activé).

Le run est un dossier immuable `.nemo/digests/runs/<session-id>/run-<run-id>/`
(`request.json`, `raw-response.json`, `digest.json`, `manifest.json`,
`user-instructions.txt`, `source-questions/`, `enrichment/`, puis `reviews/` à
la revue) ; son contenu est détaillé dans
[Fournisseurs IA](./llm-providers.md#exécution-dun-digest). Le digest reste
`needs_review` : rien n'est adopté sans revue humaine.

### Consigne ponctuelle

`--instructions` et `--instructions-file` sont mutuellement exclusifs. Le
fichier doit être un fichier régulier UTF-8 sans lien symbolique et ne peut
dépasser 16 KiB. La consigne complète le prompt Nemo : elle ne remplace ni les
règles de provenance, ni les preuves, ni les contraintes de validation. Elle
est conservée dans `user-instructions.txt` ; une reprise utilise ce snapshot et
ne permet pas de substituer une autre consigne. Les rapports `plan` et
`estimate` présentent son coût séparément.

### Questions sources

L'extraction (`digest_source_questions`) suit ces règles :

- Si toutes les sources tiennent dans le budget One-Shot, une seule requête
  multi-sources est envoyée.
- Sinon, le moteur regroupe autant d'extraits par lot que le prompt réel le
  permet. Il subdivise un extrait trop grand aux frontières sémantiques ; la
  seconde moitié reprend au plus un quart de la première, pour ne pas couper
  un énoncé.
- Chaque lot est validé contre ses propres preuves avant d'être checkpointé.
  Une preuve qui désigne une ressource absente du lot est refusée.
- Les lots sont consolidés localement, sans Reduce IA. La déduplication par
  empreinte a lieu à la persistance.
- `source-questions/manifest.json` (version 2) référence l'opération nemo-ai,
  le mode, le nombre de lots et l'usage.

Les propositions valides sont créées dans la banque en brouillon
(`source_extracted`), avec leurs preuves et le lien au run ; une formulation
sans réponse dans la source reste sans corrigé. Elles ne deviennent jamais
utilisables par un quiz sans revue et approbation via
`nemo iter start questions --course <course-ref>`.

### Enrichissement pédagogique

L'enrichissement hors sources est activé explicitement :
`nemo digest run --enrich` (ou `--no-enrich`), sinon le default
`digest.enrichment` (`false` livré). Aucune formulation de la consigne ne
l'active ; la consigne, si elle existe, oriente seulement les compléments.
L'activation entre dans l'empreinte du run : relancer le même run avec
`--enrich` après un run sans enrichissement produit un nouveau run. Une reprise
conserve l'activation du run source. L'opération `digest_enrichment` :

- envoie les éléments sources du digest validé en une requête s'ils tiennent
  dans le budget One-Shot, sinon en lots Map formés par le moteur ;
- valide chaque lot avant checkpoint : un complément ne peut se rattacher
  qu'aux éléments de son lot et aux topics autorisés ;
- consolide les lots localement, sans Reduce IA, puis les renumérote
  (`digest-enrich-NNNNNN`) ;
- écrit `enrichment/validated.json` (version 2) ; le manifeste du run reprend
  `digest_enrichment`, `enrichment_ai_operation_id` et `enrichment_token_usage`.

Chaque complément est lié à un ou plusieurs éléments sources, sans preuve
documentaire, reste à relire et est étiqueté comme contenu généré non présent
dans les sources.

## Relancer un digest : réutilisation, reprise, recalcul

Avant toute génération, `digest run` calcule sans appel IA l'**empreinte
métier** des entrées (version sémantique du Digest, extraits du paquet, niveau
de détail, consigne, activation de l'enrichissement) et la compare, avec le
profil et le modèle, aux runs existants de la séance :

| Situation | Sans option | Pour décider autrement |
|---|---|---|
| Run terminé aux mêmes entrées, même profil et modèle | Run existant renvoyé tel quel, **aucun appel IA**, rien n'est réécrit | `--recompute` : nouveau run complet |
| Run incomplet aux mêmes entrées | Reprise : seules les étapes non validées sont rejouées | `--abandon` : abandon puis recalcul |
| Run incomplet sur d'autres entrées (sources, consigne, niveau, profil ou modèle) | Refus explicite, rien n'est lancé | `--resume <run-ref>` (entrées d'origine) ou `--abandon` (entrées actuelles) |
| Aucun run | Nouveau run | — |

Dans un terminal interactif, ces situations donnent lieu à une question
(reprendre, abandonner, réutiliser, recalculer ou annuler) ; avec `--json` ou
`--no-interactive`, les règles du tableau s'appliquent. Les runs produits par
l'ancien pipeline ne sont ni repris ni bloquants : relance `nemo digest run`.

Exemples :

```bash
# Le run a échoué (quota, réseau) : relancer la même commande reprend là où il s'est arrêté
nemo digest run <session-ref>
# ou explicitement
nemo digest runs list
nemo digest resume <run-ref>

# Changer d'avis sur la consigne alors qu'un run incomplet existe
nemo digest run <session-ref> --instructions "Insister sur les preuves" --abandon

# Obtenir une autre version du digest sur des entrées inchangées
nemo digest run <session-ref> --recompute

# Ajouter des compléments pédagogiques (nouvelle empreinte, donc nouveau run)
nemo digest run <session-ref> --enrich
```

`nemo digest resume <run-ref>` crée une nouvelle tentative du même job sur la
même opération nemo-ai, avec le profil, le modèle, la consigne et
l'enrichissement du run source ; le run source n'est pas modifié. Aucune
limite métier de tentatives ne s'applique ; le nombre d'exécutions reste
visible. `--no-fallback` limite la reprise au profil principal.

Quand le modèle ne renvoie aucun élément pour toutes les sources, le run échoue
avec le code `digest_empty` : le reprendre rejouerait le même résultat vide.
`nemo digest runs list` l'annonce, `nemo digest resume` le refuse et nomme la
sortie : vérifier les sources (`nemo doc list`), préciser au besoin
`--instructions`, puis `nemo digest run <session-ref> --abandon`. De même,
`nemo jobs retry` ne remet aucun job en file : pour un digest, il nomme
`nemo digest resume <run-ref>`, sauf pour un digest vide, où il ne propose
que l'abandon (`nemo digest run <session-ref> --abandon`).

## Mécanismes de budget

### Profils provider

Chaque profil déclare les limites qui s'appliquent réellement à son endpoint :

- fenêtres de contexte, d'entrée et de sortie ;
- comptabilisation du contexte partagé ou de capacités d'entrée/sortie séparées ;
- backend, identité, version, portée et empreinte du tokenizer ;
- format de requête et overhead des messages/outils ;
- taux d'utilisation, réserves fixes de sécurité et incertitude maximale ;
- estimation des sorties, regroupement Reduce et escalade de sortie.

Les champs génériques sont chargés depuis `config/defaults.json` (bloc `ai`)
et fusionnés avec les valeurs spécifiques du profil. Les capacités propres à
un modèle ne sont pas déduites du nom du fournisseur ou du modèle : il faut
les déclarer. Les chemins tokenizer relatifs dans `ai/providers.toml` sont
résolus depuis le répertoire de ce fichier (`ai/`).

```bash
nemo config providers inspect <profile-id>
nemo config providers set-model-limits <profile-id> \
  --max-context-tokens <tokens> --max-output-capacity-tokens <tokens> \
  --context-safety-reserve-tokens <tokens> \
  --output-safety-reserve-tokens <tokens>
nemo config providers set-tokenizer <profile-id> \
  --backend provider-estimate|tiktoken|hugging-face|sentencepiece|provider-reported \
  --counting-scope text-only|chat-messages|chat-messages-and-tools|provider-specific
nemo config providers set-request-accounting <profile-id> --fixed-overhead-tokens <tokens>
```

### Comptage

Le comptage local couvre les encodages tiktoken, les fichiers `tokenizer.json`
Hugging Face, SentencePiece et l'estimateur local configuré. Les vocabulaires
locaux sont validés par SHA-256 et gardés en cache pendant l'exécution. Le
compteur indique sa précision et sa portée ; un estimateur ne se présente pas
comme un tokenizer exact.

Il n'existe pas de backend Gemini local déclaré : sa compatibilité doit être
validée différentiellement par modèle avant d'être revendiquée. Le protocole
réseau Gemini reste pris en charge. `provider-reported` ne peut pas mesurer une
requête avant son envoi ; il nécessite un repli local explicitement autorisé.

La représentation canonique mesure la requête structurée, et non le texte source
seul : consignes système, prompt rendu, source, schéma JSON, métadonnées,
définitions d'outils, overhead de conversation et descripteurs multimodaux
configurés. Les catégories sont présentées séparément pour le diagnostic ; un
même contenu n'est pas ajouté deux fois au total.

Le moteur applique d'abord les plafonds d'utilisation et réserves configurés,
puis les budgets One-Shot, Map et Reduce issus des capacités et ratios du profil.
Les décisions de sécurité utilisent la borne supérieure du compteur et
l'incertitude déclarée. Une requête structurée qui dépasse le budget sûr est
refusée avant l'appel provider. Aucun diviseur codé en dur par modèle ne décide
la taille d'un fragment.

### Planification

- **One-Shot** est choisi lorsque le comptage de la requête complète et
  l'estimation de sortie respectent leurs budgets sûrs.
- **Map** regroupe des extraits contigus en unités aussi grandes que possible
  tout en respectant le budget sûr de la requête complète. Un extrait trop
  grand est subdivisé aux frontières sémantiques ; la seconde moitié reprend
  au plus un quart de la première comme contexte de continuité. Instructions,
  schéma, identifiants, plages sources et preuves sont conservés.
- **Reduce** regroupe les fragments adjacents en préservant leur ordre, selon
  le fan-in calculé et le budget d'entrée Reduce ; un groupe d'un seul
  fragment passe au niveau suivant sans appel. Reduce ne peut ajouter ni
  preuve ni topic absents de ses enfants.

`nemo digest plan` et `nemo digest estimate` appellent le plan à blanc du
moteur (`AiExecutionEngine::plan`), qui applique le même code que l'exécution :
calibration, choix One-Shot/Map-Reduce, regroupement et subdivision des unités
Map. Il annonce donc exactement les unités Map qu'un `digest run` aux mêmes
entrées exécutera, sans appel fournisseur ni écriture. Les groupes Reduce
dépendent des sorties Map réellement produites : le plan n'en donne qu'une
estimation (entrée cumulée et nombre minimal de niveaux au fan-in théorique).
Les étapes Map et Reduce validées sont checkpointées par le moteur et immuables.

### Sortie tronquée

Après une sortie tronquée (`MAX_TOKENS`), le moteur augmente le budget de
sortie selon la politique du profil jusqu'au plafond déclaré. Si un groupe
Reduce reste tronqué, il réduit le fan-in selon `reduce_group_shrink_percent`
et replanifie le niveau ; les checkpoints déjà validés ne sont réutilisés que
si leurs entrées sont identiques. Une paire encore tronquée fait échouer le run
avec un diagnostic : il faut alors un modèle à plus grande capacité de sortie,
un niveau de détail plus concis ou une consigne plus ciblée.

### Limite connue : digest plus grand que la sortie du modèle

Une séance volumineuse peut échouer au dernier niveau Reduce avec
`cannot_reduce` (« aucun regroupement ne réduit le nombre de résultats au
niveau N »). Ce n'est pas une erreur transitoire : relancer ne change rien.

La Reduce dédoublonne les fragments, elle ne les résume pas. Les parties d'un
cours traitent de sujets différents, donc presque rien ne fusionne, et chaque
niveau recopie les éléments de ses enfants. Le dernier appel doit réécrire le
digest entier ; quand sa taille estimée dépasse la sortie sûre du modèle (par
exemple 54 705 tokens pour un modèle limité à 65 536), aucun regroupement ne
tient et le moteur s'arrête avant un appel voué à la troncature. Changer de
profil de fallback n'aide que si sa sortie maximale est plus grande.

Contournements :

- `--detail-level standard` ou `concise` : des éléments plus courts ;
- `nemo compact` sur la séance : des sources condensées, donc moins d'éléments ;
- découper le contenu : plages de pages, ou plusieurs séances.

Les corrections prévues (fusion déterministe en dernier recours, mode de digest
`plan`) sont décrites dans le
[plan d'évolution](./evolution-plan.md#51-digest--échec-cannot_reduce-sur-une-séance-volumineuse).

### Charge d'un digest

Un digest n'est pas un seul appel : chaque unité Map est un appel, la
consolidation par le modèle en ajoute, et `digest run` extrait aussi les
questions des sources avec le même découpage. Sur une petite fenêtre, chaque
appel renvoie les instructions fixes (environ 3 800 jetons) : le digest envoie
plusieurs fois la taille des sources, en centaines d'appels. `nemo digest plan`,
`nemo digest estimate`, `nemo digest run` et `nemo digest resume` mesurent cette
charge avant tout appel.

- **Appels** : une requête fournisseur planifiée. Digest One-Shot : 1 ; Map :
  une par unité ; Reduce par le modèle : au minimum la somme des groupes de
  chaque niveau (17 unités avec un fan-in de 4 : 5 + 2 + 1 = 8) ; questions des
  sources : leur propre plan (1 appel en One-Shot, sinon une par unité Map).
  Le total est une borne basse : les nouvelles tentatives et les profils de
  secours ne sont pas comptés, ni l'enrichissement (`--enrich`), dont les
  éléments n'existent qu'après le digest (la ligne « Charge » le dit).
- **Rapport aux sources** : jetons d'entrée planifiés (bornes hautes de tous les
  appels, digest et questions des sources) divisés par la taille des sources en
  jetons. Il est stocké en dixièmes (`amplification_tenths`) : aucun calcul
  flottant dans les comparaisons.
- **Seuils** (`nemo config defaults`, `workload.*`, `0` désactive un seuil) :
  avertissement à `workload.warn_calls` appels ou `workload.warn_amplification` ×,
  accord demandé à `workload.confirm_calls` appels ou
  `workload.confirm_amplification` ×. Les deux dimensions sont indépendantes ;
  le rapport ne compte qu'à partir de 8 appels (un plan de trois appels n'est pas
  « gros ») et un plan One-Shot n'est jamais gros. Un seuil d'accord non nul ne
  peut pas être inférieur à son seuil d'avertissement.

Valeurs livrées : **40 appels / 8 ×** pour l'avertissement, **500 appels / 20 ×**
pour l'accord. Elles viennent de la mesure ci-dessous (test
`digest_workload_calibration`, ignoré par défaut, avec les ratios de budget par
défaut, des sorties de 4 096 jetons à 16 384 selon la fenêtre, et un fournisseur
qui ne fait aucun appel) :

| Cours (jetons) | Fenêtre | Mode | Map | Reduce | Questions | Appels | Rapport | Niveau |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | --- |
| 17 000 | 16 384 | refus (fenêtre trop petite, voir la lecture ci-dessous) | | | | | | |
| 32 549 | 24 576 | Map-Reduce | 254 | 37 | 172 | 463 | 51,7 × | accord |
| 32 549 | 32 768 | Map-Reduce | 126 | 19 | 109 | 254 | 29,5 × | accord |
| 32 549 | 65 536 | Map-Reduce | 32 | 5 | 42 | 79 | 10,9 × | avertissement |
| 32 549 | 131 072 | Map-Reduce | 16 | 3 | 18 | 37 | 6,5 × | rien |
| 32 549 | 200 000 | Map-Reduce | 16 | 3 | 18 | 37 | 6,5 × | rien |
| 94 755 | 24 576 | Map-Reduce | 762 | 111 | 595 | 1 468 | 56,6 × | accord |
| 94 755 | 32 768 | Map-Reduce | 378 | 55 | 390 | 823 | 32,8 × | accord |
| 94 755 | 65 536 | Map-Reduce | 96 | 15 | 129 | 240 | 12,0 × | avertissement |
| 94 755 | 131 072 | Map-Reduce | 48 | 7 | 54 | 109 | 6,9 × | avertissement |
| 94 755 | 200 000 | Map-Reduce | 48 | 7 | 54 | 109 | 6,9 × | avertissement |
| 275 649 | 24 576 | Map-Reduce | 2 284 | 328 | 1 873 | 4 485 | 59,5 × | accord |
| 275 649 | 32 768 | Map-Reduce | 1 132 | 164 | 1 273 | 2 569 | 35,5 × | accord |
| 275 649 | 65 536 | Map-Reduce | 384 | 55 | 444 | 883 | 14,6 × | accord |
| 275 649 | 131 072 | Map-Reduce | 180 | 27 | 192 | 399 | 8,5 × | avertissement |
| 275 649 | 200 000 | Map-Reduce | 180 | 27 | 192 | 399 | 8,5 × | avertissement |

Lecture :

- Les fenêtres de 64 k jetons et plus sur un cours jusqu'à environ 100 000 jetons
  (les configurations qui fonctionnaient en 0.5.2) restent à l'avertissement au
  plus ; seule la fenêtre de 64 k sur 276 000 jetons demande l'accord.
- À 32 k jetons et moins, un cours de 30 000 jetons demande déjà l'accord (254
  appels, 29,5 ×) ; un cours de 276 000 jetons y envoie 2 569 appels.
- Une fenêtre de 16 k jetons ou moins est refusée ou planifiée selon la
  disposition et la taille des unités des sources : le refus (voir « fenêtre
  trop petite » dans `docs/nemo-ai-engine.md`) tombe quand la place utile par
  unité manque, ce qui n'est pas une fonction de la taille du cours seule (la
  ligne 16 384 jetons ci-dessus est un cas de refus, pas une règle générale).
  Quand le plan existe, par exemple sur un cours de 30 000 jetons (plus de
  10 000 appels), c'est le niveau d'accord qui protège l'utilisateur. Le test
  `small_windows_are_refused_or_need_consent_with_the_real_digest_envelope`
  vérifie 8 k, 12 k et 16 k sur un petit cours avec l'enveloppe réelle du digest,
  et que 24 k est planifiable mais demande l'accord.
- Le seuil de place utile par unité (`max(128, budget Map / 4)`) reste inchangé :
  il écarte les fenêtres inutilisables, la charge mesurée ci-dessus encadre le
  reste. À 24 k, le plan existe mais envoie 50 à 60 fois les sources : c'est
  l'accord, pas un refus, qui protège l'utilisateur.

Ce que fait la commande selon le niveau :

- **Avertissement** : un avis sur la sortie d'erreur (masqué par `--quiet`), le
  digest se lance, avec ou sans terminal.
- **Accord requis** : dans un terminal, l'avis puis une question dont la réponse
  par défaut est « non » (un « non » annule sans rien envoyer, code 0). Sans
  terminal, avec `--json` ou `--no-interactive`, `digest run` s'arrête avec le
  code 2 tant que `--yes` manque ; rien n'est créé ni envoyé.
- **Reprise** : une reprise dont l'accord est consigné dans le run (`workload` du
  manifeste, affiché par `nemo digest runs show`) et dont le plan n'a pas grandi ne
  redemande rien ; elle mesure seulement ce qui reste (étapes non validées).
  Elle redemande l'accord si le run n'en a pas consigné (run de 0.5.2, ou lancé
  sous le seuil) ou si le plan a grandi, par exemple quand les limites du profil
  ont changé et que tout est rejoué.
- Un run terminé réutilisé n'envoie rien : aucune garde.
- `nemo topics suggest` et `nemo questions generate` suivent la même règle avec
  leur propre plan (un seul plan, sans questions des sources) ; un résultat déjà
  calculé aux mêmes entrées n'est pas gardé.

L'avis nomme les moyens de réduire la charge : moins de documents
(`nemo digest prepare --exclude`), des sources condensées
(`nemo compact run --mode condensation` puis `--compaction auto`), un profil à plus
grande fenêtre (`--provider`), la vraie fenêtre déclarée
(`set-model-limits`, et `set-context-limit` pour Ollama). Il rappelle que les
petits modèles locaux conviennent mieux à la compaction et à la transcription
qu'au digest, qui relit toutes les sources. Quand les consignes fixes occupent
plus de la moitié de la plus grande requête Map, `digest plan` le dit.

Ne sont pas gardés : `nemo compact run` (environ un appel par 300 jetons de
source avec une grande fenêtre, davantage avec une petite), la transcription,
`questions accumulate` et le quiz. `digest.timeout_seconds` (1 à 600) reste le
délai d'**une** requête ; il n'a aucun rapport avec le nombre d'appels d'un
digest ni avec le délai des transcriptions.

### Usage et calibration

Le moteur `nemo-ai` enregistre l'usage de chaque tentative (estimation
d'entrée, usage rapporté, raison d'arrêt, profil et modèle) dans le catalogue
d'usage de l'utilisateur (`nemo ai usage`). À la création d'une opération, il
calibre l'estimation de sortie sur le 95e centile observé pour le même type
d'opération, fournisseur et modèle, et la fige : une reprise conserve donc les
mêmes budgets et les mêmes requêtes. Le pourcentage appliqué figure dans le
manifeste de l'opération (`calibrated_output_percent`). Les statistiques ne
contiennent pas le texte brut des prompts.

## Diagnostic

```bash
nemo digest estimate [<session>] [--provider <profile-id>] [--model <modèle>] [--packet <packet-ref>] \
  [--detail-level <niveau>] [--instructions <texte> | --instructions-file <fichier>]
nemo digest plan [<session>] --explain [--provider <profile-id>] [--model <modèle>] [--packet <packet-ref>] \
  [--detail-level <niveau>] [--instructions <texte> | --instructions-file <fichier>]
nemo digest runs list [--limit <1..100>]
nemo digest runs show <run-ref> [--budget]
nemo ai show <operation-id>
```

Les rapports indiquent les composants comptés, précision/incertitude, marges,
budget effectif, mode retenu, unités Map et regroupements Reduce. `--model`
doit correspondre au modèle du profil ; pour planifier un autre modèle, crée un
profil dédié. Les sorties `--json` sont destinées aux scripts.

## Progression de `run` et `resume`

En terminal, `nemo digest run` et `nemo digest resume` affichent un spinner
continu via le renderer et l'étape actuelle, sans horodatage ni durée technique.
Le libellé suit les étapes réellement signalées par le moteur : résolution du
profil et du paquet, comptage/planification, appels One-Shot ou Map, checkpoints
réutilisés, appels Reduce, attentes de quota, validation et persistance. À la
fin, les dernières étapes sont affichées en petit historique. Les notifications
(informations, avertissements, erreurs et résultats intermédiaires) sont
présentées séparément avec leur tonalité sémantique.

En sortie redirigée, les changements d'étape sont rendus en lignes sur `stderr`.
Avec `--json`, les événements de progression sont émis au format NDJSON sur
`stderr` ; l'objet résultat reste sur `stdout`. `--quiet` masque les
progressions et notifications routinières, mais conserve les débuts/fins de
tâche, résultats, avertissements, erreurs et demandes d'interaction. Aucun
pourcentage global fictif n'est calculé.

## Vérification

Les vérifications locales du workspace sont décrites dans le
[guide développeur](./developer-guide.md). Pour exécuter les contrôles Rust et
les tests :

```bash
./scripts/verify.sh rust licenses
```
