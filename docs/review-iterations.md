# Revue humaine interactive (`nemo iter`)

Le moteur d'itération est le mécanisme transversal de revue des propositions nécessitant une décision humaine. Il est indépendant du type d'élément ; un adaptateur métier construit les éléments/options et applique les décisions au moment de la confirmation.

Tout ce que produit l'IA reste une proposition jusqu'à cette revue : éléments d'un digest (`nemo digest run`), suggestions de topics (`nemo topics suggest`) et brouillons de questions (`nemo questions generate`, questions extraites des sources). Un parcours type sur une séance :

```bash
nemo digest run <session-ref>
nemo iter start digest --run <run-ref>          # approuver/corriger les éléments
nemo topics suggest <session-ref>
nemo iter start topics --session <session-ref>  # accepter les notions
nemo questions generate --run <run-ref>
nemo iter start questions --course <course-ref> # approuver les questions
```

Relancer une commande IA sur des entrées identiques ne recrée pas les propositions déjà relues : elle renvoie le résultat existant sans appel IA (voir [Moteur IA `nemo-ai`](./nemo-ai-engine.md#règle-de-relance--réutiliser-reprendre-ou-recalculer)).

## Principes

- **Un seul parcours ouvert par vault.** Une itération `in_progress`, `suspended` ou `awaiting_confirmation` bloque le démarrage d'une autre. Cette règle est garantie par un index SQLite unique, pas seulement par le CLI.
- **Choix provisoires.** `choose`, `respond` et `correct` modifient uniquement l'itération. Aucun artefact métier n'est changé avant la confirmation du récapitulatif.
- **Reprise exacte.** La position, les choix et les réponses structurées sont persistés après chaque action. `pause` suspend ; `resume` reprend au même élément. `nemo iter` ouvre directement le parcours courant.
- **Révision sans perte.** Depuis le récapitulatif, `revise` rouvre les éléments en conservant le dernier choix et son payload. Entrée conserve exactement ce choix et cette réponse ; ressaisir une option permet de les remplacer.
- **Confirmation groupée.** Le récapitulatif montre toutes les décisions, réponses, motifs et corrections. La confirmation applique les actions via l'adaptateur. `all <option>` n'est disponible que pour une option sans réponse libre et proposée par tous les éléments.
- **Réponse libre.** Le payload est un objet JSON borné, stocké dans l'historique de l'itération. Il ne devient pas une instruction SQL ni une écriture générique dans le domaine.
- **Idempotence de confirmation.** Si le processus s'interrompt après l'application métier mais avant la clôture de l'itération, la confirmation peut être relancée. Les adaptateurs doivent détecter les états déjà appliqués et ne pas répéter une mutation destructive.

## Commandes

```bash
# Suggestions de topics d'une séance
nemo iter start topics --session <session-ref>

# Revue d'un digest précis
nemo iter start digest --run <run-ref>

# Revue des dernières versions de questions en brouillon
nemo iter start questions --course <course-ref>

# Voir/reprendre le parcours courant
nemo iter show
nemo iter history --limit 10
nemo iter resume
nemo iter

# Choix ou réponse libre (options selon le type de revue, voir ci-dessous)
nemo iter choose <item-ref> accept|reject|defer      # topics
nemo iter choose <item-ref> approve|reject|defer     # digest ou questions
nemo iter respond <item-ref> "Avis ou justification à conserver"
nemo iter correct <item-ref> --content "Texte corrigé" --latex "..." --explanation "..."

# Décisions groupées, modification et confirmation
nemo iter all accept       # topics
nemo iter all approve      # digest ou questions
nemo iter revise [item-ref]
nemo iter confirm --yes

# Suspendre ou annuler
nemo iter pause
nemo iter cancel
```

Sur un terminal interactif, `nemo iter start ...` lance directement le parcours. Pour chaque élément, Nemo présente le résumé, les preuves/détails disponibles, le dernier choix et les options avec leur description. `respond` demande un avis libre ; `correct` demande le contenu, le LaTeX et/ou l'explication à remplacer ; un rejet de digest demande son motif.

En mode `--json` ou `--no-interactive`, les commandes n'attendent pas une saisie. Les choix sont préparés avec `choose`, `respond`, `correct` ou `all`, puis l'application effective nécessite `confirm --yes`. Une itération suspendue ou en attente reste l'unique itération ouverte du vault. Les itérations terminées et annulées demeurent consultables avec `nemo iter history` ; les réponses libres, motifs et corrections y sont conservés pour pouvoir relire les décisions humaines après leur application.

## Types de revue pris en charge

### `topic_suggestions`

Options : `accept`, `reject`, `defer`, `respond`. `accept` et `reject` sont appliqués ensemble dans une transaction SQLite ; `respond` garde l'avis dans l'historique de l'itération sans modifier la taxonomie.

### `digest_items`

Options : `approve`, `reject`, `correct`, `defer`, `respond`. Une correction confirmée crée une nouvelle révision de revue et approuve le texte corrigé. Les décisions d'un même parcours sont écrites dans une nouvelle révision de snapshot ; les décisions déjà appliquées sont détectées lors d'une reprise après interruption. L'artefact JSON généré par le modèle reste immuable.

### `question_versions`

Options : `approve`, `reject`, `defer`, `respond`. L'adaptateur ne présente que la dernière version brouillon de chaque question du cours ciblé. L'approbation active le pointeur vers cette version ; le rejet conserve l'historique sans effacer une version déjà active. Les approbations/rejets sont appliqués en un seul lot SQLite ; si une version est devenue obsolète depuis le démarrage de la revue, le lot entier est annulé. `defer` et `respond` ne modifient pas la banque ; les avis sont conservés dans l'itération.

## Ajouter un adaptateur métier

Un nouvel adaptateur doit :

1. construire un ensemble déterministe d'éléments autorisés, identifiés par leur ID métier stable ;
2. ajouter des options explicites et contextualisées à chaque élément ;
3. utiliser `selection_payload` pour les réponses structurées et vérifier son schéma/sa taille ;
4. ne modifier aucun artefact avant la confirmation ;
5. revalider les IDs, l'état et le périmètre au moment de l'application ;
6. appliquer les mutations de manière transactionnelle ou idempotente ;
7. laisser les réponses libres dans l'historique lorsque l'option `respond` est proposée ;
8. couvrir le choix, la correction, le rejet, le report, la suspension/reprise, la révision des choix, la confirmation, l'interruption et l'absence de mutation avant confirmation par des tests.

Les adaptateurs métier existants sont les suggestions de topics, les éléments
de digest et les versions de questions. Toute nouvelle revue doit réutiliser
ce moteur au lieu de créer des commandes d'acceptation/rejet isolées.
