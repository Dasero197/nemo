# Taxonomie des topics

La taxonomie est **manuelle et déterministe** : un topic représente une
notion canonique dans un cours, pas un label global au vault ni une suggestion
IA adoptée automatiquement. Les topics servent à organiser les séances et
ressources, à cibler la génération de questions et à filtrer les quiz.

## Flux d'usage typique

```bash
# Proposer des topics pour une séance à partir de ses sources (appel IA)
nemo topics suggest <session-ref>

# Relire les propositions et confirmer les décisions en une fois
nemo iter start topics --session <session-ref>

# Les topics acceptés pour la séance servent ensuite à générer des questions
nemo questions generate --run <digest-run-ref>
```

On peut aussi construire la taxonomie à la main (`nemo topics new`, `attach`,
`relate`), sans aucun appel IA. Attention : `nemo questions generate` n'utilise
que les topics **acceptés via une suggestion** pour la séance du run ; un topic
seulement rattaché à la main n'y suffit pas.

## Portée et invariants

- Chaque topic appartient à un seul cours.
- Un cours possède une hiérarchie parent/enfant facultative. Le parent doit appartenir au même cours et aucun cycle n'est autorisé.
- Un topic possède un nom, un slug stable pour les commandes, jusqu'à 32 alias (`nemo topics alias add` en ajoute un, `nemo topics alias remove` en retire un) et une description facultative.
- Le nom, le slug et les alias doivent rester uniques sans ambiguïté dans le même cours. La résolution est insensible à la casse, aux accents et aux ligatures (« Équation », « equation » et « ÉQUATION » désignent la même notion) ; si plusieurs notions correspondent, le nom exactement saisi l'emporte. Un nom sans lettre latine, ou dont le slug serait déjà pris, reçoit un slug suivi de la référence courte de la notion (`notion-01a2…`).
- Le renommage conserve le nom et le slug précédents comme alias ; une fusion conserve également le nom, le slug et les alias de la source. Si le plafond de 32 alias est atteint, un renommage ou une fusion laisse tomber les alias les plus anciens au lieu d'échouer, et la commande nomme les alias retirés (sur stderr, aussi avec `--json`) ; une création ou un ajout direct qui dépasse 32 alias est refusé. Les alias déjà enregistrés sont nettoyés (caractères invisibles et sauts de ligne retirés) au lieu d'être refusés.
- Les relations sont distinctes de la hiérarchie. Elles sont orientées et portent l'un des types `related_to`, `prerequisite_of`, `part_of` ou `contrasts_with`.
- Les topics peuvent être associés à des séances et à des ressources du même cours. Les associations aux questions sont préservées lors d'une fusion.
- La fusion est transactionnelle : le nom, le slug, les alias, les descriptions (concaténées si elles diffèrent), les associations, les relations et les références de suggestions sont reportés sur le topic cible avant suppression de la source.
- Un cours archivé n'accepte pas la création/édition des topics, les relations ou de nouvelles associations. Le retrait d'une association existante (`nemo topics detach`) et d'une relation (`nemo topics unrelate`) reste possible pour permettre le nettoyage. `nemo topics relations` affiche pour chaque relation la notion d'origine, le type (« est un prérequis de », « fait partie de »…), la notion cible et l'origine (manuelle ou assistant).
- Une association manuelle conserve sa provenance lorsqu'elle est fusionnée avec une suggestion automatisée existante.

## Commandes

```bash
# Créer une notion ; le cours courant est utilisé par défaut.
nemo topics new "Régularisation" --alias penalty --description "Contrôle de la complexité"

# Créer une sous-notion.
nemo topics new "Régularisation L2" --parent regularisation

# Consulter, renommer et fusionner.
nemo topics list
nemo topics rename regularisation "Régularisation des modèles"
nemo topics merge regularisation-l2 regularisation

# Relations orientées entre notions.
nemo topics relate regularisation validation --kind prerequisite_of
nemo topics relations regularisation
nemo topics unrelate regularisation validation --kind prerequisite_of

# Ajouter ou retirer un alias.
nemo topics alias add regularisation shrinkage
nemo topics alias remove regularisation penalty

# Associer ou retirer un topic d'une séance ou d'une ressource.
nemo topics attach regularisation --session <session-ref>
nemo topics detach regularisation --session <session-ref>
nemo topics attach regularisation --material <material-ref>
nemo topics detach regularisation --material <material-ref>

# Sélectionner explicitement un autre cours.
nemo topics list --course <course-ref>
nemo topics new "Validation croisée" --course <course-ref>

# Repérer les doublons exacts ou formulations proches, sans rien supprimer.
nemo topics compare --course <course-ref>

# Lister, dédupliqués et avec leur provenance, les topics acceptés issus de
# plusieurs runs de suggestions d'une séance (lecture seule).
nemo topics accumulate --session <session-ref> [--run <suggestion-run>]...
```

Les références de topic peuvent être un UUID complet, un préfixe court, le nom, le slug ou un alias. Une référence ambiguë produit une erreur et ne choisit jamais arbitrairement une notion. Les commandes de consultation et de gestion par défaut utilisent le cours courant ou, s'il est unique, le cours actif de l'année sélectionnée ; elles ne changent pas le contexte courant.

## Suggestions assistées

Nemo peut proposer des topics pour une séance à partir de ses sources, avec le
fournisseur IA configuré. Une suggestion reste en attente : elle ne modifie pas
la taxonomie et ne rattache rien tant qu'une personne ne l'a pas acceptée.

```bash
nemo topics suggest [<session-ref>] [--provider <profile-id>] [--recompute]
nemo topics suggestions --state pending
nemo iter start topics --session <session-ref>
nemo topics accept <suggestion-ref>
nemo topics reject <suggestion-ref>
```

`nemo iter start topics` est le chemin recommandé : il présente chaque
proposition avec ses preuves, permet de choisir puis de confirmer plusieurs
décisions en une transaction (voir [Revue humaine interactive](./review-iterations.md)).
`accept` et `reject` décident d'une suggestion isolée. L'acceptation valide les
références, crée le topic si la suggestion propose un nouveau libellé, puis le
rattache à la séance, de façon transactionnelle. Le rejet ne modifie pas la
taxonomie. Les topics et leurs suggestions restent limités au cours ciblé.

### Ce que fait `topics suggest`

- **Entrées.** Le paquet de sources de la séance, construit comme pour le
  digest (documents et transcriptions approuvées ; un paquet aux sources
  inchangées est réutilisé), et la liste des topics existants du cours. La
  séance et le cours ne doivent pas être archivés ; sans extrait exploitable,
  aucun appel IA n'est fait.
- **Exécution.** C'est une opération `topic_suggestions` du moteur `nemo-ai` :
  une requête si tout tient dans le budget One-Shot du profil, sinon des lots
  Map fusionnés localement, sans Reduce IA (voir
  [Moteur IA `nemo-ai`](./nemo-ai-engine.md)). Chaque proposition vise soit un
  topic existant du cours, soit un nouveau libellé, et cite des preuves issues
  des ressources liées à la séance.
- **Aucune proposition.** Si le modèle ne trouve aucun rattachement assez
  fiable (ou si aucune de ses preuves ne figure dans les sources), le run est
  enregistré sans suggestion et Nemo le dit ; ajoute des sources ou crée une
  notion avec `nemo topics new`.
- **Fournisseur.** `--provider`, sinon le profil par défaut de la capacité
  `text_generation`. `--model` doit
  correspondre au modèle du profil.
- **Persistance.** Chaque calcul écrit
  `.nemo/assistance/topic-suggestions/<run-id>/` (`input.json`,
  `suggestions.json`, `manifest.json` avec profil, modèle, `ai_operation_id`,
  mode, usage) et enregistre les suggestions `pending` dans la base du vault.

### Relancer `topics suggest`

- **Entrées identiques** (sources, topics du cours, profil et modèle) : les
  suggestions précédentes sont renvoyées sans appel IA, sans nouveau run ni
  nouvelle suggestion.
- **Calcul incomplet** : il reprend depuis ses lots déjà validés.
- **`--recompute`** ou entrées modifiées : un nouveau run est calculé puis
  fusionné avec les suggestions existantes de la séance. Une proposition qui
  vise la même cible (même topic existant, ou même libellé normalisé — espaces
  de bord retirés, casse ignorée) qu'une suggestion **encore en attente** la
  remplace en place : même identifiant de suggestion, contenu du nouveau run.
  Les nouvelles cibles sont ajoutées. Une suggestion déjà acceptée ou rejetée
  n'est jamais modifiée.

Exemple : après avoir importé une nouvelle ressource dans la séance, relancer
`nemo topics suggest <session-ref>` (les sources ont changé, donc nouveau
calcul) met à jour les propositions encore en attente et ajoute celles qui
manquaient, sans toucher aux décisions déjà prises.

Les relations entre topics demeurent distinctes de la hiérarchie.
