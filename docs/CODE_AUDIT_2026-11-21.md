# Revue de code Nemo — 21 novembre 2026

## Portée et limites

Revue statique du snapshot source fourni (workspace Rust, CLI, adaptateurs, schémas, prompts et documentation). Aucun dépôt Git ni environnement Rust (`cargo`, `rustc`) n'est présent dans l'archive/environnement d'analyse : les tests, Clippy et rustdoc ne peuvent donc pas être exécutés ici. Les conclusions de compilation doivent être confirmées sur Fedora avec `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh`.

## Corrections apportées dans cette revue

### Digest — budget de sortie Map/Reduce

- Suppression du plafond applicatif `MAXIMUM_STAGE_OUTPUT_TOKENS = 4096` et de son clamp silencieux.
- Map et Reduce reçoivent désormais le `max_output_tokens` du profil effectif, déjà validé et configurable par `digest.max_output_tokens`.
- La reprise d'un run Map-Reduce accepte une modification de `max_output_tokens` et du budget d'entrée qui en découle. Les métadonnées des deux budgets sont validées avant leur exclusion de la comparaison ; les autres paramètres du run et la chaîne de profils restent comparés strictement ; le plan et les checkpoints sont toujours vérifiés.
- Les defaults digest (température, timeout et budget de sortie) sont appliqués à toutes les routes fallback. Le modèle propre à chaque fallback est conservé ; cela évite qu'une route secondaire refuse un budget de sortie plus élevé configuré pour le digest.
- La validation de checkpoint Map compare aussi le prompt enregistré au prompt Map actuellement versionné. Un checkpoint d'une ancienne version ne peut plus être réutilisé silencieusement avec de nouvelles unités produites par un autre prompt.
- Tests ajoutés pour budget Map 8192, augmentation du budget à la reprise, defaults appliqués à un fallback et rejet d'un checkpoint Map au prompt obsolète.

## Paramètres de fonctionnement encore définis comme valeurs par défaut dans le code

Ce ne sont pas des limites de sécurité : ce sont des heuristiques/valeurs de fonctionnement qui devraient idéalement être exposées dans la configuration utilisateur si l'on veut ajuster le pipeline sans recompilation.

| Paramètre | Valeur par défaut | Source |
|---|---:|---|
| Unité Map cible | 3000 tokens estimés | `digest/planner.rs` |
| Overlap Map | 200 tokens estimés | `digest/planner.rs` |
| Entrée Reduce cible | 12000 tokens de repli ; budget du contexte courant pour chaque nouveau niveau | `digest/reduce.rs`, `service.rs`, `digest/orchestration.rs` |
| Enfants par groupe Reduce | 8 | `digest/reduce.rs` |
| Budget d'entrée si contexte inconnu | 12000 tokens | `digest/orchestration.rs` |
| Marge prompt/schéma | 2048 tokens | `digest/orchestration.rs` |
| Budget Map/Reduce minimum | 1024 tokens | `digest/orchestration.rs` |
| Taille prompt single-shot | 180000 caractères | `service.rs` |
| Estimateur tokens | UTF-8/3 (heuristique) | `digest/planner.rs`, `digest/reduce.rs` |

Ces paramètres sont enregistrés dans le plan lorsqu'ils affectent sa structure, mais ne sont pas tous accessibles via `nemo config defaults`. Ils constituent le prochain travail de configuration cohérent : les centraliser dans une configuration Digest versionnée, exposer les defaults CLI, enregistrer les valeurs effectives dans les options du run et les restaurer à la reprise. Ne pas les rendre modifiables avant de définir leur validation, leurs bornes de sécurité et la compatibilité des anciens runs.

## Constantes conservées volontairement

Les constantes `MAX_*` qui limitent taille des fichiers/artefacts, nombre d'éléments, nombre de tentatives, profondeur Reduce, longueur de champs, réponse HTTP, scan de fichiers ou upload sont des protections contre les données malformées, la consommation mémoire/disque, les abus et les boucles. Elles ne doivent pas devenir des paramètres librement configurables sans stratégie de sécurité, plafonds absolus et validation.

Les valeurs par défaut opérationnelles déjà configurables (profil fournisseur, température, timeout, sortie Digest, transcription, OCR) sont des defaults, pas des plafonds cachés. Les bornes supérieures de validation restent des garde-fous.

## Points à traiter séparément

1. Externaliser les heuristiques de segmentation Map/Reduce et de budget de contexte dans une configuration Digest versionnée et documentée (valeurs effectives enregistrées dans le run).
2. La prévalidation Reduce est déjà exécutée par `list_resumable_digest_runs` via `validate_existing_digest_reduce_checkpoints`, puis répétée avant la reprise. La limite restante est surtout ergonomique : le résumé CLI expose les compteurs Map, mais pas le détail des niveaux Reduce validés.
3. Vérifier avec tests que les changements de budget sortie lors de la reprise ne dépassent pas les capacités de toutes les routes fallback configurées. Les profils secondaires reçoivent maintenant les defaults transversaux ; leurs limites de contexte restent prises en compte par le routeur.
4. Exécuter la vérification complète Rust et les scénarios E2E réels des fournisseurs ; cette revue statique ne peut pas attester les limites réelles de Gemini ou la qualité de sortie.

## Procédure de vérification

```bash
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::orchestration::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::map::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::persistence::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest_context_tests::digest_resume_ignores_only_transient_route_availability
NEMO_SKIP_FORMAT=1 cargo test -p nemo-cli digest_profile_uses_explicit_model_then_generation_defaults
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```
