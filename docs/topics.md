# Taxonomie des topics

La taxonomie est **manuelle et déterministe** : un topic représente une
notion canonique dans un cours, pas un label global au vault ni une suggestion
IA adoptée automatiquement.

## Portée et invariants

- Chaque topic appartient à un seul cours.
- Un cours possède une hiérarchie parent/enfant facultative. Le parent doit appartenir au même cours et aucun cycle n'est autorisé.
- Un topic possède un nom, un slug stable pour les commandes, jusqu'à 32 alias et une description facultative.
- Le nom, le slug et les alias doivent rester uniques sans ambiguïté dans le même cours. La résolution est insensible à la casse.
- Le renommage conserve le nom et le slug précédents comme alias ; une fusion conserve également le nom, le slug et les alias de la source.
- Les relations sont distinctes de la hiérarchie. Elles sont orientées et portent l'un des types `related_to`, `prerequisite_of`, `part_of` ou `contrasts_with`.
- Les topics peuvent être associés à des séances et à des ressources du même cours. Les associations aux questions sont préservées lors d'une fusion.
- La fusion est transactionnelle : le nom, le slug, les alias, les descriptions (concaténées si elles diffèrent), les associations, les relations et les références de suggestions sont reportés sur le topic cible avant suppression de la source.
- Un cours archivé n'accepte pas la création/édition des topics, les relations ou de nouvelles associations. Le retrait d'une association existante reste possible pour permettre le nettoyage.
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

# Associer ou retirer un topic d'une séance ou d'une ressource.
nemo topics attach regularisation --session <session-ref>
nemo topics detach regularisation --session <session-ref>
nemo topics attach regularisation --material <material-ref>
nemo topics detach regularisation --material <material-ref>

# Sélectionner explicitement un autre cours.
nemo topics list --course <course-ref>
nemo topics new "Validation croisée" --course <course-ref>
```

Les références de topic peuvent être un UUID complet, un préfixe court, le nom, le slug ou un alias. Une référence ambiguë produit une erreur et ne choisit jamais arbitrairement une notion. Les commandes de consultation et de gestion par défaut utilisent le cours courant ou, s'il est unique, le cours actif de l'année sélectionnée ; elles ne changent pas le contexte courant.

## Suggestions assistées

Nemo peut proposer des topics pour une séance à partir de son contenu approuvé,
avec le fournisseur IA configuré. Une suggestion reste en attente : elle ne
modifie pas la taxonomie et ne rattache rien tant qu'une personne ne l'a pas
acceptée.

```bash
nemo topics suggest <session-ref>
nemo topics suggestions --state pending
nemo iter start topics --session <session-ref>
nemo topics accept <suggestion-ref>
nemo topics reject <suggestion-ref>
```

La revue interactive permet de choisir puis confirmer plusieurs décisions.
L'acceptation valide les références et applique le rattachement de façon
transactionnelle. Les topics et leurs suggestions restent limités au cours
ciblé ; les relations entre topics demeurent distinctes de la hiérarchie.
