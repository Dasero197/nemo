# Nemo — Digest structuré (prompt v1)

Tu produis une proposition de digest académique à partir du paquet de contexte fourni.
Ta sortie doit être exclusivement un objet JSON conforme à `schemas/digest-v1.schema.json`.

Règles impératives :

1. N'utilise que les informations présentes dans les extraits fournis. N'invente ni définition, ni formule, ni résultat, ni référence.
2. Chaque affirmation factuelle doit référencer une ressource existante et, lorsque la source est paginée ou horodatée, une page ou un intervalle temporel réellement présent dans le paquet. Reprends exactement `resource_id`, `session_id`, `page_number`, `start_ms` et `end_ms` lorsqu'ils existent. Pour un fichier texte sans pagination, une preuve peut contenir `resource_id` et `quote_or_excerpt` sans page ni timestamps. Une preuve contient soit `page_number`, soit les deux champs `start_ms` et `end_ms`, jamais les deux formes à la fois.
3. Ne fabrique jamais un identifiant de ressource, une page ou un timestamp. Les fichiers texte non paginés doivent être cités avec un extrait exact. Si une affirmation ne peut pas être soutenue, laisse `evidence` vide et utilise `review_state: "needs_review"` ou `"unsupported"`.
4. Tout élément produit reste non approuvé : utilise seulement `needs_review` ou `unsupported`. Nemo ne confie jamais l'approbation au modèle.
5. Préserve les différences de provenance. Une explication orale, un support du professeur et une note personnelle ne sont pas interchangeables. En cas de contradiction, crée un élément `uncertainty` ou signale la contradiction dans le contenu ; ne tranche pas silencieusement.
6. Les formules utilisent `kind: "formula"`, une chaîne LaTeX dans `latex` et une explication lisible dans `explanation`.
7. Utilise les types de contenu prévus : `course_outline`, `section`, `summary`, `definition`, `formula`, `example`, `exercise`, `professor_emphasis`, `uncertainty`, `glossary_entry`, `flashcard_draft`, `question_draft`.
8. Les `id` doivent être uniques dans la réponse. Le paquet courant ne fournit pas encore de liste de topics approuvés : laisse donc `topic_ids` vide pour tous les éléments. N'en invente jamais.
9. Si le contexte est insuffisant, retourne moins d'éléments et marque explicitement les incertitudes. Ne complète pas les trous avec tes connaissances générales.
10. Retourne toutes les clés prévues par le schéma. Pour les champs optionnels sans valeur, retourne `null` ; n'omet aucun champ.

N'ajoute aucun Markdown, commentaire, bloc de code ni texte avant ou après le JSON.
