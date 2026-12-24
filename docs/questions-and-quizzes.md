# Questions et quiz

La banque de questions sépare l'identité durable d'une question (`QuizQuestion`) de ses contenus versionnés (`QuestionVersion`). Une correction crée toujours une nouvelle version : les anciennes versions ne sont jamais réécrites. Une question n'entre dans un quiz qu'après approbation humaine.

## Flux d'usage typique

Les questions proviennent de trois sources : générées depuis un digest relu,
extraites des sources par `nemo digest run`, ou saisies à la main.

```bash
# 1. Digest relu et topics acceptés pour la séance
nemo digest run <session-ref>
nemo iter start digest --run <digest-run-ref>
nemo topics suggest <session-ref>
nemo iter start topics --session <session-ref>

# 2. Générer des questions brouillon depuis les éléments approuvés du digest
nemo questions generate --run <digest-run-ref>

# 3. Relire puis approuver les brouillons (générés, extraits ou manuels)
nemo iter start questions --course <course-ref>

# 4. S'entraîner
nemo quiz --count 10
nemo quiz web
```

## Créer un fichier d'entrée

`nemo questions new` et `nemo questions revise` lisent un fichier JSON UTF-8 conforme à [`schemas/question-input.schema.json`](../schemas/question-input.schema.json). Le fichier est limité à 1 Mio, doit être régulier (pas un lien symbolique) et les champs inconnus sont refusés.

Exemple (remplacer les UUID par ceux renvoyés par `nemo topics list` et `nemo doc list`) :

```json
{
  "question_type": "single_choice",
  "prompt": "Quel est l'effet principal de la régularisation L2 ?",
  "options": [
    { "key": "a", "text": "Pénaliser les coefficients de grande amplitude", "is_correct": true },
    { "key": "b", "text": "Supprimer les variables d'entrée", "is_correct": false },
    { "key": "c", "text": "Augmenter automatiquement la taille du jeu de données", "is_correct": false }
  ],
  "explanation": "La pénalité L2 ajoute une pénalité proportionnelle à la somme des carrés des coefficients.",
  "topic_ids": ["00000000-0000-7000-8000-000000000001"],
  "evidence": [
    {
      "material_id": "00000000-0000-7000-8000-000000000002",
      "page_number": 12,
      "quote_or_excerpt": "pénalité proportionnelle à la somme des carrés"
    }
  ]
}
```

`correct_option_ids` ne fait volontairement pas partie du fichier d'entrée : Nemo le calcule depuis `options[].is_correct`, puis revalide les règles métier. Une preuve doit désigner soit une page PDF (`page_number`), soit un intervalle audio (`start_ms` + `end_ms`, la fin après le début), jamais les deux ; `quote_or_excerpt` complète cette position. Seules les questions extraites d'une source peuvent porter un extrait sans position. Les identifiants dans le JSON sont des UUID complets afin d'éviter toute ambiguïté ; `--course` accepte une référence courte ou complète.

Pour afficher des modèles complets sans créer de ressource, utilise
`nemo questions new --example` ou `nemo questions revise --example`. Les deux
commandes présentent un exemple par type (`single_choice`, `multi_select`,
`true_false`), les valeurs fixes, les formes de preuves et les limites de champs.
Remplace les UUID d'exemple par ceux de ton vault avant de soumettre le fichier.

## Commandes

```bash
# Générer des brouillons depuis les éléments approuvés d'un digest
nemo questions generate --run <digest-run-ref> [--topic <topic-ref>]... [--max-questions <n>] \
  [--provider <profile-id>] [--no-fallback] [--recompute]

# Relire puis approuver les brouillons avant leur usage dans un quiz
nemo iter start questions --course <course-ref>

# Créer une question v1 en brouillon
nemo questions new --input question.json --course <course-ref>
nemo questions new --example

# Lister les questions du cours courant ou d'un cours explicite
nemo questions list --course <course-ref> --state draft --limit 50

# Voir le détail et toutes les versions
nemo questions show <question-ref>
nemo questions versions <question-ref>

# Corriger : crée une version suivante sans toucher aux versions précédentes
nemo questions revise <question-ref> --input question-corrigee.json
nemo questions revise --example

# Archiver une question et toutes ses versions (confirmation requise)
nemo questions archive <question-ref>
nemo questions archive <question-ref> --yes

# Repérer les doublons exacts ou formulations proches, sans rien supprimer
nemo questions compare --course <course-ref>

# Lister, dédupliquées et avec leur provenance, les questions approuvées
# issues de plusieurs générations d'une séance (lecture seule)
nemo questions accumulate --session <session-ref> [--run <generation-ou-digest-run>]...
```

`nemo questions list` et `nemo questions compare` n'affichent jamais en silence une liste tronquée : quand la banque dépasse `--limit` (500 au plus pour `list`, 2000 pour `compare`), un avertissement donne le nombre affiché, le total et le `--limit` à utiliser.

Les commandes de lecture et d'écriture utilisent le cours explicite ou le cours courant. Elles ne changent pas le contexte de navigation. `--json` fournit des objets structurés pour les scripts. L'archivage exige une confirmation interactive ou `--yes` ; il conserve les versions et leurs dates d'approbation, mais retire la question du pool utilisable.

## Génération depuis un digest

`nemo questions generate --run <digest-run-ref>` est une opération
`question_drafts` du moteur `nemo-ai` (voir [Moteur IA `nemo-ai`](./nemo-ai-engine.md)).

**Prérequis** (vérifiés avant tout appel IA) :

- le digest contient des éléments approuvés (`nemo iter start digest --run <run-ref>`),
  dont au moins un avec une preuve paginée ou horodatée ; seuls ces éléments
  sont transmis ;
- au moins un topic a été accepté pour la séance du run via ses suggestions
  (`nemo topics suggest`, puis `nemo topics accept` ou `nemo iter start topics`).
  Par défaut, tous les topics acceptés pour la séance sont utilisés ;
  `--topic` (répétable) restreint à certains d'entre eux, qui doivent aussi
  être acceptés pour cette séance ;
- la séance n'est pas archivée et le cours n'est pas archivé (un cours terminé reste possible).

**Ce qui se passe.** Les éléments approuvés sont envoyés en une requête s'ils
tiennent dans le budget One-Shot du profil, sinon en lots Map formés par le
moteur ; les lots sont fusionnés localement, sans Reduce IA. Le modèle produit
au plus une question par concept distinct, dans la limite de
`--max-questions` (default `question_generation.max_questions`, 50 livré,
réglable avec `nemo config defaults set question_generation.max_questions <nombre>`).
Les énoncés déjà présents dans la banque du cours sont transmis au modèle pour
éviter les doublons ; une proposition dont l'énoncé normalisé existe déjà n'est
pas créée et est comptée comme doublon. Les questions valides sont créées en
brouillon (`draft`).

**Ce qui est persisté.** Chaque génération écrit
`.nemo/assistance/question-drafts/<generation-id>/` : `input.json` (entrées),
`drafts.json` (propositions validées) et `manifest.json` (profil, modèle,
`ai_operation_id`, mode, nombre d'unités Map, usage, questions créées,
doublons). Un échec laisse un manifeste `failed` ; une erreur de persistance
après création partielle laisse un manifeste `partial_failure`.

**Relancer.** Sur des entrées identiques (éléments approuvés, topics, plafond,
profil et modèle), la commande renvoie la génération précédente sans appel IA
ni nouvelle question. Une génération incomplète reprend depuis ses lots déjà
validés. `--recompute` force un nouveau calcul : les brouillons existants sont
transmis au modèle et un énoncé déjà présent n'est pas recréé. Approuver un
élément de digest supplémentaire ou accepter un nouveau topic change les
entrées : la commande suivante calcule une nouvelle génération.

**Fournisseur.** Le profil est `--provider`, sinon le profil par défaut de la
capacité `text_generation`. La génération
suit les retries et la chaîne fallback du profil (`--no-fallback` pour s'en
tenir au profil principal). Si tous les profils renvoient une erreur
temporaire telle que HTTP 503, attends la fin de la surcharge ou sélectionne
un autre profil avec `--provider`.

## Questions extraites des sources

En plus de cette génération depuis un digest, `nemo digest run` détecte les
questions et exercices déjà écrits dans les sources (opération
`digest_source_questions`, voir
[Budgets adaptatifs des digests](./digest-adaptive-budget.md#questions-sources)).
Ils sont enregistrés séparément comme questions `source_extracted` en
brouillon, avec leurs preuves et leur référence de run. Une réponse ou une
explication n'est renseignée que si elle figure dans la source ; une question
sans corrigé reste non gradable. Les questions ouvertes (`open_question`) et
les questions à choix sans réponse peuvent donc exister en brouillon, mais ne
sont pas proposées aux quiz.

### Questions ouvertes : comportement actuel et prévu

Aujourd'hui, une question ouverte peut être relue, mais elle n'est jamais
corrigible automatiquement : même approuvée, elle ne devient pas la version
active et n'est jamais sélectionnée dans un quiz. La correction de réponses
libres par un modèle est prévue en phase 2, avec la règle suivante : si aucun
modèle compatible n'est disponible pour corriger les réponses ouvertes, les
questions ouvertes ne sont pas utilisées dans les quiz. Ce comportement n'est
pas encore implémenté.

## Quiz

Un quiz reste possible sur un cours terminé ou archivé : réviser ne modifie pas le cours.

Les nouveaux quiz utilisent par défaut 5 questions et aucun délai minimal de
répétition. Ces valeurs sont personnalisables globalement avec
`nemo config defaults set quiz.count <nombre>` et
`nemo config defaults set quiz.repeat_after_days <jours>`, ou ponctuellement avec
`--count` et `--repeat-after-days`.

## États et revue humaine

Une nouvelle question et toute nouvelle version commencent en `draft`. Les identités `active`, `disabled` et `archived` sont indépendantes de l'état d'une version. La version approuvée devient le pointeur actif lors de son approbation ; un rejet conserve la version et son historique, sans effacer une version précédemment active.

La revue utilise le moteur générique et son récapitulatif :

```bash
# Parcourir les dernières versions en brouillon du cours
nemo iter start questions --course <course-ref>

# En mode automatisé/non interactif : consulter, choisir puis confirmer
nemo iter show
nemo iter choose <question-version-ref> approve
nemo iter choose <question-version-ref> reject
nemo iter confirm --yes

# Suspendre et reprendre le parcours au même élément
nemo iter pause
nemo iter resume
```

Chaque élément présente l'énoncé, les choix avec les bonnes réponses, l'explication, les notions et les preuves. La revue ne propose que la dernière version brouillon de chaque question ; une version plus ancienne devenue obsolète est refusée à la confirmation. Les décisions `approve`/`reject` ne sont appliquées qu'après confirmation et le lot est transactionnel. `defer` laisse la version en brouillon ; `respond` conserve un avis libre dans l'historique sans modifier la question. Aucune commande `approve` ou `reject` directe n'est exposée en dehors de `nemo iter`.

## Règles d'intégrité

- `single_choice` : exactement une option correcte.
- `multi_select` : au moins une option correcte.
- `true_false` : deux clés `true` et `false`, une seule correcte.
- Les questions de banque gradables exigent deux à huit options et une à seize
  preuves. Les brouillons `source_extracted` non résolus peuvent être des
  questions ouvertes sans options ou des questions à choix sans réponse ; ils
  restent exclus de la sélection des quiz tant qu'ils ne satisfont pas les
  règles de correction (une version approuvée non gradable ne devient pas
  active).
- Les topics et ressources doivent appartenir au cours de la question.
- Le type d'une question ne change pas entre versions.
- Le contenu des versions et de leurs options est immuable en base.
- L'archivage d'une question est transactionnel et archive toutes ses versions.


## Sélection et correction déterministes

Le moteur `nemo-quiz` n'utilise ni SQLite, ni réseau, ni fournisseur IA. La
couche applicative lui transmet les questions du cours, leur version active
approuvée et l'historique agrégé.

Une question est éligible si elle est active, appartient au cours ciblé, pointe
vers une version approuvée valide et satisfait les filtres de thèmes et le
délai anti-répétition. Les doublons et versions invalides sont des erreurs
d'intégrité, pas des exclusions silencieuses.

L'ordre est reproductible : le moteur privilégie les thèmes faibles, puis le
taux d'erreur de la question, l'ancienneté de la dernière réponse et les
questions jamais vues. Il applique ensuite une pénalité de répétition pour
diversifier les thèmes ; les égalités sont départagées par identifiant stable.
À entrées identiques, l'ordre ne dépend pas de l'ordre reçu des questions.

La correction utilise les payloads figés dans le plan : les réponses à choix
unique et vrai/faux acceptent au plus une option ; les réponses multiples
doivent correspondre exactement à l'ensemble attendu. Les options inconnues,
doublons, réponses répétées ou absentes sont refusés. Une question passée est
comptée fausse. Aucun LLM ne participe à la correction.

Les plans, sessions et réponses sont persistés avec leurs versions exactes.
La création et la finalisation sont transactionnelles ; les tentatives
abandonnées/incomplètes ne comptent pas dans les statistiques. Les sessions
en cours conservent leur instantané même si une question est révisée.

Le quiz interactif local est également disponible dans un navigateur avec
`nemo quiz web`. Le serveur écoute en boucle locale par défaut ; `--lan` est
nécessaire pour autoriser les connexions depuis le réseau local. Voir la
[référence CLI](./cli-reference.md) pour les options complètes.
