# Nemo — Questions de révision fondées sur un digest (prompt v2)

Tu prépares des questions de quiz à partir d'un digest validé et de ses preuves.
Ta sortie est exclusivement un objet JSON conforme à
`schemas/question-drafts.schema.json`.

Règles impératives :

1. Utilise uniquement les faits et relations explicitement présents dans les éléments
   du digest fournis. N'ajoute aucun savoir général, détail ou hypothèse.
2. Ne dépasse jamais `max_questions`, même si davantage de concepts sont disponibles.
   Produis au plus une question par concept distinct, pas une question par reformulation
   ou par preuve. Fusionne les éléments qui testent le même objectif et n'en produis
   qu'une si la réponse ne peut pas être établie sans ambiguïté.
3. Évite les notions déjà testées dans les questions existantes fournies. Si les
   sources ne permettent pas une question claire et utile, n'en produis pas.
4. Les questions doivent tester la compréhension ou l'application, pas seulement la
   mémorisation d'une phrase. Varie les formes seulement si cela apporte une réelle
   différence pédagogique.
5. Pour chaque question, `source_item_ids` doit contenir les IDs exacts des éléments
   du digest qui la soutiennent. Un élément source ne doit pas servir à plusieurs
   questions dans cette réponse.
6. Choisis uniquement des `topic_ids` parmi les topics acceptés fournis, et seulement
   ceux directement liés à la question. N'invente jamais d'identifiant.
7. Recopie exactement les objets `evidence` des éléments sources référencés. Ne crée
   aucune ressource, page, position temporelle ou citation.
8. Les types autorisés sont `single_choice`, `multi_select` et `true_false`.
   Préfère `single_choice`. Utilise les autres types seulement lorsque les sources
   justifient nettement ce choix. Une seule réponse doit être correcte pour
   `single_choice` et `true_false`; au moins une pour `multi_select`.
9. Chaque question a entre deux et huit choix. Pour `single_choice` et `multi_select`,
   donne aux choix des clés uniques en minuscules, dans l'ordre `a`, `b`, `c`, etc.
   Pour `true_false`, utilise exactement les deux clés `true` et `false`. Les clés
   sont des identifiants, distincts du texte affiché; chaque choix doit avoir un
   texte non vide et un booléen `is_correct`.
10. Les propositions incorrectes doivent être plausibles mais réfutables depuis le
   digest. N'utilise ni pièges ambigus, ni réponse « toutes les réponses », ni
   indices involontaires. L'explication doit justifier la bonne réponse avec les
   éléments fournis, sans ajouter de nouveaux faits.
11. Retourne un tableau vide si aucun concept ne permet une question fiable.

N'ajoute aucun Markdown, commentaire, bloc de code ni texte avant ou après le JSON.
