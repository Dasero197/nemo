# Audit du pipeline Digest Map-Reduce — 20 novembre 2026

> Cet audit décrit l'état historique du pipeline après les patches Digest 001–012.
> Pour l'état actuel du moteur adaptatif (tokenizers locaux, comptabilité de
> requêtes complètes, budgets sûrs et observabilité), voir
> [Fournisseurs IA](./LLM_PROVIDERS.md) et le chapitre Digest du [README](../README.md).

## Périmètre et conclusion

Cet audit porte sur les sources présentes après les incréments Digest 001 à 012 : segmentation et planification, contrats de fragments, exécution Map, checkpoints Map, Reduce hiérarchique, checkpoints Reduce, intégration au cas d'usage `run_digest`, retry/fallback, quotas runtime, reprise CLI et scénarios E2E.

**Conclusion :** le dépôt possède maintenant un pipeline Map-Reduce intégré au cas d'usage digest. Le mode `single_shot` est conservé pour les paquets dont l'estimation tient dans le budget d'entrée ; le mode `map_reduce` est sélectionné au-delà de ce budget. Les résultats intermédiaires sont validés, checkpointés et reliés au paquet préparé immuable. Le digest final reste soumis à la revue humaine (`needs_review`). Il n'est pas nécessaire de réécrire l'architecture ni de remplacer le port `LlmProvider`.

Les tests des incréments 001 à 012 ont été exécutés sur Fedora et déclarés verts dans le cycle de développement. Cet audit est une revue statique des sources et des contrats ; il ne remplace pas une nouvelle exécution de `scripts/verify.sh` sur la machine cible.

## Chaîne fonctionnelle constatée

1. **Préparation** — `DigestPreparedPacket` conserve l'identité du paquet, ses chunks, les identifiants de ressources, les métadonnées de page et les intervalles temporels. Le paquet est persisté séparément et contrôlé par SHA-256.
2. **Planification Map** — `digest/planner.rs` produit des unités déterministes et des plages UTF-8 en octets. Les chevauchements pointent vers les chunks originaux ; le plan ne recopie pas leur contenu.
3. **Exécution Map** — `digest/map.rs` ne transmet que les plages sélectionnées à l'unité. Le contrat `DigestFragment` vérifie l'identité du fragment, l'unité et la liste ordonnée exacte des chunks.
4. **Persistance Map** — `digest/persistence.rs` conserve plan, manifeste, requête, réponse, résultat et éventuel échec par tentative. Les artefacts réussis sont contrôlés par empreintes et ne sont pas régénérés lors d'une reprise valide.
5. **Reduce hiérarchique** — `digest/reduce.rs` planifie des groupes bornés, garde les fragments isolés en passthrough et valide les références héritées. La finalisation résout les preuves depuis le paquet original et impose `needs_review`.
6. **Persistance Reduce** — `digest/reduce_persistence.rs` isole les plans, manifestes et tentatives par niveau et par unité.
7. **Orchestration** — `digest/orchestration.rs`, appelée depuis `run_digest_internal`, exécute Map puis les niveaux Reduce. Les index de requêtes/réponses sont reconstruits à partir des artefacts persistés. Le chemin `single_shot` historique reste disponible.
8. **Résilience fournisseur** — `nemo-llm` fournit retry borné, fallback ordonné, contrôle RPM/TPM, concurrence et cooldown. Les profils réellement utilisés sont tracés dans les réponses et les manifestes.
9. **Reprise** — `nemo digest runs list` et `nemo digest resume <run-ref>` créent une nouvelle tentative du même job. Les checkpoints Map/Reduce sont copiés dans le nouveau run ; les anciennes tentatives ne sont pas modifiées.

## Invariants à préserver

- L'entrée du pipeline reste un paquet préparé immuable, identifié par son ID et son SHA-256.
- Les offsets Map sont des bornes UTF-8 en octets ; aucune frontière ne doit couper un caractère.
- Un fragment Map déclare exactement les chunks de son unité et ne peut référencer un chunk étranger.
- Une preuve finale est résolue depuis le paquet source. Pour les fichiers texte non paginés, un extrait exact doit être fourni et retrouvé dans le chunk original.
- Les pages PDF et intervalles audio viennent des métadonnées des chunks, jamais d'une valeur libre du modèle.
- Les fragments et digests générés ne deviennent jamais des notes approuvées sans revue humaine.
- Une tentative réussie n'est pas écrasée ; un résultat rechargé est revérifié par SHA-256.
- Les erreurs de requête, les réponses structurées invalides et les preuves métier invalides ne doivent pas déclencher un fallback qui masquerait une erreur de contrat.
- Les secrets, valeurs de clés et corps d'erreur fournisseur ne doivent pas être copiés dans les artefacts ou résumés de fallback.

## Limites connues — non bloquantes pour le fonctionnement actuel

| Domaine | Limite constatée | Conséquence / suite possible |
|---|---|---|
| Comptage des tokens | La planification utilise des estimateurs déterministes fondés sur la taille UTF-8/sérialisée ; elle n'emploie pas de tokenizer BPE propre à chaque modèle. | Les budgets restent conservateurs/configurables, mais ne représentent pas un comptage exact facturé par le fournisseur. |
| Quotas runtime | RPM/TPM et cooldown sont maintenus par `ProviderRuntimeManager` en mémoire dans le processus. | Ils ne sont pas partagés entre plusieurs processus Nemo et ne survivent pas à un redémarrage. |
| Concurrence du digest | Les boucles Map et Reduce du pipeline applicatif sont séquentielles. Le gestionnaire runtime limite les appels concurrents venant d'autres tâches du même processus, mais le digest ne dispose pas encore d'un pool parallèle d'unités. | Comportement simple et déterministe ; la parallélisation est une optimisation distincte qui devra respecter les quotas et la reprise. |
| Tests de charge | Le scénario de charge utilise un texte synthétique répétitif d'environ 0,7 Mio et un fournisseur simulé. | Il vérifie la mécanique et les limites d'artefacts, pas la qualité sémantique, le débit ni le coût d'un vrai modèle. |
| Frontière E2E mixte | Le scénario mixte commence à la frontière du paquet préparé avec des chunks PDF/texte/transcription. | Les extracteurs PDF/OCR et Whisper ont leurs tests de service séparés ; un parcours matériel complet PDF→extraction→digest et audio→ASR→digest reste un essai d'acceptation réel. |
| Fournisseurs distants | Les tests utilisent des fournisseurs simulés/localement contrôlés. | La disponibilité réseau, les quotas contractuels, le comportement de modèles particuliers et la qualité réelle doivent être validés avec les profils de l'utilisateur. |
| Reprise CLI | La recherche est bornée aux 100 derniers jobs et la liste expose principalement les compteurs Map. | Une navigation historique plus large et un résumé détaillé de l'avancement Reduce peuvent être ajoutés sans modifier les artefacts. |
| Prévalidation des checkpoints Reduce | `list_resumable_digest_runs` appelle déjà `validate_existing_digest_reduce_checkpoints` avant de déclarer un run reprenable ; la reprise répète la validation avant copie. | L'intégrité est prévalidée. Le résumé CLI reste toutefois centré sur Map ; un affichage détaillé des niveaux Reduce peut être ajouté séparément. |
| Version des prompts Map | La validation de checkpoint compare désormais aussi le prompt enregistré à la version Map actuellement embarquée. | Un ancien checkpoint Map ne peut plus être réutilisé silencieusement avec des unités générées sous une version de prompt différente. Le changement est ajouté à la revue du 21 novembre 2026. |

## Contrôles de clôture recommandés

- Conserver les tests unitaires Map, Reduce, persistence, fallback et runtime comme tests rapides ciblés.
- Conserver les scénarios E2E mixtes, de charge et de reprise ; ne pas les présenter comme des mesures de qualité d'un modèle distant.
- Après les corrections de budget de sortie et de compatibilité de prompt décrites dans `docs/CODE_AUDIT_2026-11-21.md`, lancer `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` avant la campagne de formatage.
- Pour l'acceptation réelle, exécuter au moins un dossier PDF natif, un PDF mixte OCR, une transcription approuvée et un document texte, puis inspecter les preuves et le digest avant approbation.
- Documenter le modèle/profil, les limites de contexte déclarées et les quotas exacts configurés pour chaque fournisseur distant utilisé.

## Références de code

- `crates/nemo-app/src/digest/segmentation.rs`
- `crates/nemo-app/src/digest/planner.rs`
- `crates/nemo-app/src/digest/map.rs`
- `crates/nemo-app/src/digest/persistence.rs`
- `crates/nemo-app/src/digest/reduce.rs`
- `crates/nemo-app/src/digest/reduce_persistence.rs`
- `crates/nemo-app/src/digest/orchestration.rs`
- `crates/nemo-app/src/service.rs` (`run_digest_internal`, `list_resumable_digest_runs`, `resume_digest_run`)
- `crates/nemo-llm/src/retry.rs`, `fallback.rs`, `runtime.rs`, `providers.rs`
- `crates/nemo-cli/src/main.rs` (`digest runs list`, `digest resume`)
