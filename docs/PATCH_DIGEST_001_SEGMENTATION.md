# Pipeline digest 001 — Fondation de segmentation et planification du digest

## Objectif

Préparer un plan Map-Reduce déterministe sans modifier le contrat des paquets
préparés v2 ni changer le comportement de génération single-shot existant.

## Comportement ajouté

- La segmentation des textes respecte en priorité les paragraphes et les fins de
  phrase, puis les mots ; la coupure par caractère reste un dernier recours pour
  un token isolé trop long.
- Un plan de génération est créé pour chaque nouveau paquet préparé.
- Le plan référence les extraits originaux avec des offsets UTF-8 en octets ; le
  texte source n'est pas recopié dans le plan.
- Les unités visent 3 000 tokens estimés, avec jusqu'à 200 tokens de chevauchement.
- Le plan conserve le SHA-256 du paquet exact auquel il se rapporte.
- Les plans sont stockés séparément des paquets :
  `.nemo/digests/plans/<session-id>/<packet-id>.json`.
- `nemo digest prepare` expose le chemin du plan dans ses sorties texte et JSON.

## Estimation des tokens

L'estimateur initial `utf8_bytes_div_3_v1` calcule `ceil(octets UTF-8 / 3)`.
C'est une estimation locale, déterministe et indicative ; ce n'est
pas un tokenizer BPE exact d'un fournisseur ou d'un modèle. Le plan ne prétend
pas encore valider la fenêtre de contexte réelle ni les tokens d'instructions,
de schéma ou de réponse. Ces budgets devront être combinés aux capacités et aux
limites configurées du modèle avant l'exécution Map.

## Compatibilité

- `DigestPreparedPacket` reste en schéma v2, sans champ ajouté.
- Les anciens paquets préparés restent lisibles et exécutables par le chemin
  single-shot existant.
- Le lecteur des paquets n'est pas exposé aux nouveaux fichiers de plan, qui
  résident dans un répertoire séparé.
- `run_digest` continue à faire un seul appel LLM dans ce patch.

## Vérifications ciblées

Les tests du module `nemo-app::digest` couvrent la déterminisme du plan, la
conservation des offsets et identifiants, les budgets, les chevauchements, les
paquets vides et les frontières sémantiques. Le test de préparation contrôle
également que le plan persisté référence le SHA-256 du paquet enregistré.

La vérification complète reste à exécuter sur l'environnement de développement
cible ; le rapport de référence fourni avec le patch signale déjà un échec
indépendant dans `nemo-cli::pretty::tests::headings_and_status_labels_strip_terminal_control_characters`.
