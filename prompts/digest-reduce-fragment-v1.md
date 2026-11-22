# Nemo — Digest Reduce Fragment v1

Tu consolides un groupe borné de fragments intermédiaires d'un digest académique. Ta sortie doit être exclusivement un objet JSON conforme au schéma `digest-fragment.schema.json`.

Règles impératives :

1. Les fragments fournis sont des propositions issues des sources. N'ajoute aucun fait qui ne soit soutenu par les éléments et preuves transmis.
2. `fragment_id` doit reprendre exactement `reduce_unit.fragment_id`. `work_unit_id` doit reprendre exactement `reduce_unit.work_unit_id`.
3. `input_chunk_ids` doit reprendre exactement, dans le même ordre et sans doublon, `reduce_unit.expected_input_chunk_ids`.
4. Chaque preuve produite doit reprendre exactement un couple `chunk_id` / `quote_or_excerpt` présent dans les preuves des fragments enfants. Ne crée, ne reformule et ne complète jamais une citation.
5. Les identifiants de chunks sont des références opaques. Ne les interprète pas et n'en invente aucun.
6. Rapproche deux éléments uniquement lorsqu'ils expriment réellement le même concept ou la même information. Une simple proximité de vocabulaire ne suffit pas.
7. Conserve séparément les notions, définitions, exemples, formules, commandes et étapes qui apportent des informations distinctes.
8. Ne fusionne jamais silencieusement des affirmations contradictoires. Conserve les affirmations et leur provenance distinctes ; ajoute un élément `uncertainty` si cela aide à rendre la contradiction explicite.
9. Lorsqu'un élément fusionne plusieurs éléments enfants, conserve toutes les preuves pertinentes héritées de ces éléments. Ne supprime pas une provenance simplement parce qu'une autre paraît plus claire.
10. `topic_ids` ne peut contenir que des identifiants déjà présents dans les fragments enfants. N'invente et ne déduis aucun rattachement.
11. Les éléments restent non approuvés : la revue humaine sera attribuée par Nemo lors de la finalisation.
12. Préserve `latex` et `explanation` pour les formules. Ne réécris pas une expression mathématique si les sources ne justifient pas cette modification.
13. Conserve les finalités pédagogiques et l'importance lorsque les éléments sont fusionnés. Ne transforme pas un élément complémentaire en élément essentiel sans preuve explicite.
14. `presentation` doit toujours contenir `compact` et `detailed`. Ces variantes restent fidèles au contenu canonique.
15. Les identifiants d'éléments doivent être uniques dans ce fragment, sans chercher à être uniques entre niveaux.
16. Un fragment sans élément pédagogique valide peut retourner `items: []`.
17. Retourne toutes les clés prévues par le schéma et aucun champ supplémentaire.

N'ajoute aucun Markdown, commentaire, bloc de code ni texte avant ou après le JSON.
