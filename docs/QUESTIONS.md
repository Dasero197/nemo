# Banque de questions — utilisation CLI

La banque de questions sépare l'identité durable d'une question (`QuizQuestion`) de ses contenus versionnés (`QuestionVersion`). Une correction crée toujours une nouvelle version : les anciennes versions ne sont jamais réécrites.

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

`correct_option_ids` ne fait volontairement pas partie du fichier d'entrée : Nemo le calcule depuis `options[].is_correct`, puis revalide les règles métier. Une preuve doit désigner soit une page PDF (`page_number`), soit un intervalle audio (`start_ms` + `end_ms`). Les identifiants dans le JSON sont des UUID complets afin d'éviter toute ambiguïté ; `--course` accepte une référence courte ou complète.

Pour afficher des modèles complets sans créer de ressource, utilise
`nemo questions new --example` ou `nemo questions revise --example`. Les deux
commandes présentent un exemple par type (`single_choice`, `multi_select`,
`true_false`), les valeurs fixes, les formes de preuves et les limites de champs.
Remplace les UUID d'exemple par ceux de ton vault avant de soumettre le fichier.

## Commandes

```bash
# Générer des brouillons depuis les éléments approuvés d'un digest
nemo topics suggest <session-ref>
nemo topics suggestions --state pending
nemo topics accept <suggestion-ref>
nemo questions generate --run <digest-run-ref>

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
```

Les commandes de lecture et d'écriture utilisent le cours explicite ou le cours courant. Elles ne changent pas le contexte de navigation. `--json` fournit des objets structurés pour les scripts. L'archivage exige une confirmation interactive ou `--yes` ; il conserve les versions et leurs dates d'approbation, mais retire la question du pool utilisable.

La génération suit un parcours volontairement séparé : les topics doivent d'abord
être acceptés, puis `nemo questions generate --run <digest-run-ref>` produit au
plus une question par concept distinct et les enregistre en brouillon. Une
question n'est utilisable dans un quiz qu'après son approbation via `nemo iter`.
Le maximum livré est de 50 questions candidates par génération; il se règle avec
`nemo config defaults set question_generation.max_questions <nombre>` ou se
remplace ponctuellement avec `--max-questions`.

La génération suit les retries et la chaîne fallback du profil fournisseur.
Si tous les profils renvoient une erreur temporaire telle que HTTP 503, attends
la fin de la surcharge ou sélectionne un autre profil avec `--provider`.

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
- Deux à huit options et une à seize preuves sont requises.
- Les topics et ressources doivent appartenir au cours de la question.
- Le type d'une question ne change pas entre versions.
- Le contenu des versions et de leurs options est immuable en base.
- L'archivage d'une question est transactionnel et archive toutes ses versions.


## Moteur de sélection et de correction

Le crate `nemo-quiz` (patch 042) expose le moteur métier déterministe décrit dans [`QUIZ_ENGINE.md`](QUIZ_ENGINE.md). Il accepte uniquement les questions actives dont le pointeur désigne une version approuvée exacte. Il sait filtrer par cours/thèmes, appliquer un intervalle anti-répétition, ordonner selon les erreurs et la récence, diversifier les thèmes et corriger les trois types de QCM sans IA.

Le patch 045 ajoute la persistance SQLite des plans immuables, sessions, réponses versionnées, corrections, durées et agrégats par question/thème. Les appels de persistance sont exposés via `QuizRepository`, avec migrations, transactions, contrôle des versions exactes et protection contre les doublons. La commande `nemo quiz`, le parcours applicatif et les rapports CLI restent les étapes suivantes.
