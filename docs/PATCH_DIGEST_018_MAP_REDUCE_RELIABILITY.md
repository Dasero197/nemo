# Patch Digest 018 — Fiabilité de la pipeline Map-Reduce

## Symptômes couverts

Ce patch répond aux erreurs constatées sur les runs du 21 novembre 2026 :

| Message observé | Cause dans la pipeline | Correction |
|---|---|---|
| `les métadonnées de l'artefact ne correspondent pas à la tentative Map` | Certains checkpoints historiques ont un `processing_metadata.attempt` différent du compteur courant du manifeste. Le numéro dans l'artefact est informatif ; le dossier de tentative et les hashes du manifeste identifient le checkpoint effectivement chargé. | Les nouvelles écritures restent strictement liées au numéro de tentative. Au rechargement, Nemo tolère le décalage historique après validation du SHA-256, du contrat de fragment et de l'unité. L'index Map indique explicitement le numéro d'essai de l'artefact et le décalage éventuel. |
| `la réponse Map diffère du fragment persisté` | Le rechargement rejouait la normalisation actuelle de la réponse brute et la comparait à l'artefact écrit par une version précédente. Une évolution des règles d'extraits PDF/audio peut donc rendre illisible un résultat ancien pourtant validé à l'écriture. | Le lien réponse brute → fragment normalisé reste vérifié à l'écriture. À la reprise, Nemo ne rejoue plus une normalisation susceptible d'évoluer ; il vérifie les deux SHA-256, le contrat du fragment, son rattachement au plan et les preuves exactes dans le paquet source. |
| `EOF while parsing a string` dans une unité Map | Réponse JSON probablement tronquée par le plafond de sortie du fournisseur. | Le diagnostic Map indique le plafond demandé et les causes probables. Le budget `max_output_tokens` reste celui du profil effectif et peut être augmenté à la reprise ; le plan Map immuable est restauré au lieu d'être recalculé. |
| `le niveau Reduce 3 ne peut regrouper aucun fragment` | Le budget Reduce restait plafonné à 6000 tokens, même lorsque le modèle annonçait un contexte nettement supérieur. En parallèle, une sortie Reduce pouvait être aussi volumineuse que le plafond Map et ne plus être regroupable au niveau suivant. | Les nouveaux niveaux utilisent le budget d'entrée calculé depuis les capacités du fournisseur. Chaque ancien niveau restaure sa configuration propre depuis son plan immuable. La sortie Reduce est bornée à `min(max_output_tokens du profil, max(256, min(budget du plan, budget courant) / 4))` afin de conserver une marge de regroupement. Le diagnostic d'échec donne aussi l'estimation de la plus petite paire adjacente. |
| `nombre maximal de tentatives atteint (10/10)` puis plafond absolu 10 | Plafond absolu de reprise des jobs digest codé à 10. | Le plafond absolu des jobs digest passe à 15 ; `--force` ajoute toujours une seule tentative à chaque reprise explicite. |

## Invariants préservés

- Le paquet préparé, son identifiant et son SHA-256 restent immuables.
- Le plan Map, ses IDs et ses plages UTF-8 sont restaurés depuis le run source lors d'une reprise. Une variation de budget ne rematérialise pas les unités Map.
- Un checkpoint Map validé n'est pas régénéré ; les nouvelles écritures gardent la validation stricte des métadonnées d'essai. Une baisse du contexte courant ne bloque pas les résultats Map déjà validés ; elle ne s'applique qu'aux unités encore en attente.
- Chaque niveau Reduce déjà persisté conserve sa configuration exacte. Seuls les niveaux non encore créés prennent le budget courant du fournisseur ; cela permet de corriger un ancien blocage au niveau 3 sans réécrire les niveaux 1 et 2.
- Une unité Reduce en attente n'est appelée que si son estimation d'entrée tient dans le budget disponible au moment de la reprise.
- La finalisation continue de préserver les preuves source et l'état `needs_review` : aucun digest n'est approuvé automatiquement.

## Plafonds à ne pas confondre

`MAX_FORCED_DIGEST_JOB_ATTEMPTS = 15` concerne les tentatives du job digest, notamment `nemo digest resume --force`. La constante est exportée par `nemo-app` et partagée avec le CLI : le plafond n'est pas recopié en dur dans deux endroits.

`crates/nemo-llm/src/retry.rs` conserve `MAX_ATTEMPTS = 10` pour les retries transitoires à l'intérieur d'un appel fournisseur. Ces mécanismes sont indépendants : les retries transitoires restent bornés, tandis qu'une reprise de job crée une nouvelle tentative immuable et reprend les checkpoints.

## Paramètres qui restent des heuristiques

Le patch retire le plafond Reduce fixe de 6000 du chemin normal de l'application, mais ne prétend pas rendre chaque constante modifiable à chaud. Les valeurs de planification encore à centraliser dans une configuration Digest versionnée sont notamment :

- cible Map 3000 tokens et overlap 200 tokens ;
- maximum de 8 fragments enfants par groupe Reduce ;
- budget d'entrée de repli 12000 tokens lorsque le fournisseur n'annonce pas son contexte ;
- marge système/schéma de 2048 tokens et seuil minimal Map-Reduce de 1024 tokens ;
- estimateur UTF-8/3, qui n'est pas un tokenizer BPE propre au modèle ;
- ratio de sortie Reduce de 1/4 du plus petit budget du plan et du contexte courant, avec plancher à 256 tokens ;
- limite de profondeur Reduce à 32 niveaux.

Les limites de taille de fichiers, artefacts, éléments, niveaux et tentatives par unité restent des garde-fous de sécurité. Leur externalisation nécessiterait des plafonds absolus indépendants des defaults utilisateur.

## Vérifications à exécuter sur la machine de développement

```bash
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::orchestration::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::map::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::persistence::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::reduce::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::reduce_persistence::tests
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Pour l'acceptation réelle, relancer d'abord les runs existants avec le nouveau binaire, puis vérifier un digest long avec le profil fournisseur réellement utilisé. Contrôler le request index : budget d'entrée courant, budget de chaque niveau Reduce, plafond de sortie effectif et éventuels décalages `artifact_attempt`.
