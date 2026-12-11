# Nemo — Backlog vivant de la phase 1 de `nemo-ai`

Dernière mise à jour : 10 décembre 2026 — P1 à P4 validés côté `nemo-ai` ; patch 012 appliqué, ses tests ciblés, les 158 tests de `nemo-ai`, le test de compatibilité `nemo-app` et le contrôle d’architecture passent. Clippy strict et `verify.sh` sont momentanément bloqués par un `unused_mut` dans un test ajouté par 012 ; patch 012a préparé, validation locale en attente.  
Dépôt audité : `Dasero197/nemo`, archive `nemo-code-docs_20261209_143701.tar.gz`  
Référence fonctionnelle : « Nemo — Plan d’implémentation et d’audit de `nemo-ai` » (document fourni dans la conversation).

## Règle de périmètre

Ce backlog couvre exclusivement la **phase 1 : construction, autonomie et validation de `nemo-ai`** (fondations, moteur d’exécution générique, runtime, usage, persistance et checkpoints). Aucun consommateur ne doit être rebranché avant clôture de tous les points bloquants et validation complète.

Sont donc hors de ce backlog : migration de Digest, Questions, Topics, Quiz et CLI ; retrait de `nemo-llm` ou de `ai_operations.rs` ; correction métier des questions ouvertes ; changement de `nemo-asr` ou du pipeline de transcription locale ; implémentations spécialisées d’adaptateurs distants transcription/embeddings prévues dans l’étape ultérieure du programme.

### Statuts

- `[ ]` À faire / non démontré.
- `[~]` Partiel ou couvert par un patch en attente de validation locale.
- `[x]` Validé par code, tests et vérification locale.

**Important :** aucun point n’est considéré `[x]` tant que le patch concerné n’a pas été appliqué et vérifié dans le dépôt réel. L’audit de cette archive est statique ; l’environnement d’audit ne dispose pas de `rustc` ni de `cargo`.

---

## P1 — Configuration, migration et intégrité

- `[x] P1.1` Migrer automatiquement l’ancien `providers.toml` vers `ai/providers.toml`, en préservant profils, defaults, capacités implicites, alias de champs historiques et chaînes de fallback. **Patchs 001/001a :** migration du registre v1, conservation de `max_output_tokens` historique en mémoire et réouverture. Validation locale confirmée verte par l’utilisateur.
- `[x] P1.2` Migration idempotente et non destructive : ne jamais écraser une configuration cible existante ; garder le fichier historique intact ; une cible présente mais invalide doit produire une erreur, pas une restauration silencieuse. **Patch 001 :** règles et tests de non-écrasement. Validation locale confirmée verte par l’utilisateur.
- `[x] P1.3` Valider tout le bloc `ai` dans `DefaultsFile::validate()`, y compris enums, valeurs numériques, budgets, retry, tokenizer et URLs. **Patch 001 :** validation ajoutée. Validation locale confirmée verte par l’utilisateur.
- `[x] P1.4` Migrer explicitement les valeurs personnalisées historiques du bloc `llm` vers le bloc `ai` lorsque le bloc `ai` est absent, sans écraser les valeurs `ai` explicites et sans perte de personnalisation. **Patch 002 :** copie des paramètres historiques, renommage `digest_budget` → `token_budget`, test de priorité du bloc `ai` explicite. Validation locale confirmée verte par l’utilisateur.
- `[x] P1.5` Durcir la lecture et l’écriture de `providers.toml` : fichier régulier, taille bornée, validation de chaque composant de chemin, lecture réellement bornée, écriture atomique, permissions privées, synchronisation et nettoyage sûr des temporaires. **Patch 003 :** durcissement des répertoires parents (y compris les parents intermédiaires), lecture plafonnée après ouverture, publication atomique et tests de permissions/réécriture. Validation locale confirmée verte par l’utilisateur.
- `[x] P1.6` Résoudre les chemins relatifs de tokenizers Hugging Face et SentencePiece depuis le répertoire de configuration Nemo, et non depuis le répertoire courant. **Patch 001 :** résolution ajoutée et test unitaire. Validation locale confirmée verte par l’utilisateur.
- `[x] P1.7` Ajouter les tests de migration, de réouverture, de configurations absentes/invalides, de compatibilité historique et de rejet des chemins non réguliers. **Patchs 001/001a/003 :** migration historique, réouverture, absence, TOML invalide, taille excessive, fichiers/répertoires non réguliers, symlinks sur fichier et parent, publication/réécriture. Validation locale confirmée verte par l’utilisateur.

## P2 — Autonomie architecturale

- `[x] P2.1` Supprimer la dépendance directe de `nemo-ai` à `nemo-core` et les dépendances métier transitives qu’elle entraînait (`nemo-quiz`, `nemo-domain`). **Patch 004 :** dépendance retirée de `Cargo.toml` et de l’entrée `nemo-ai` dans `Cargo.lock`. Validation locale complète confirmée verte par l’utilisateur.
- `[x] P2.2` Introduire des erreurs propres à `nemo-ai` pour ses stockages, opérations, checkpoints et conflits ; ne pas exposer `CoreError`. **Patch 004 :** `AiStorageError` public et traduction vers le `CoreError` historique uniquement à la frontière de `nemo-app`. Validation locale complète confirmée verte par l’utilisateur.
- `[x] P2.3` Remplacer la dépendance à `nemo_core::redact_secrets` par une implémentation appartenant à `nemo-ai`, sans réduire la protection des secrets. **Patch 004 :** redaction locale et tests de masquage des clés sensibles, en-têtes, Bearer, JSON et Unicode. Validation locale complète confirmée verte par l’utilisateur.
- `[x] P2.4` Prouver l’autonomie par compilation ciblée et contrôle du graphe de dépendances : aucun lien vers `nemo-llm`, `nemo-app`, `nemo-cli`, `nemo-quiz` ou les crates métier. **Patch 005 :** contrôle `cargo tree` toutes features/types/cibles et `cargo check -p nemo-ai --all-targets --all-features`. L’utilisateur a confirmé le script, `cargo tree`, le contrôle ciblé et `verify.sh` verts.
- `[x] P2.5` Ajouter des contrôles d’architecture automatiques au script de vérification du dépôt. **Patch 005 :** seules `nemo-config` et `nemo-vault` sont autorisées parmi les crates internes Nemo ; toute autre crate `nemo-*` est rejetée, même si elle est ajoutée plus tard. Le contrôle des imports Rust est intégré à `verify.sh contracts` (donc `quality`/`ci`). Validation locale complète confirmée verte par l’utilisateur.

## P3 — Providers, capacités, profils et routage

- `[x] P3.1` Auditer individuellement les six protocoles/adaptateurs : Anthropic, Gemini, OpenAI, OpenAI-compatible, Ollama et llama.cpp. **Patch 006 :** chemins, endpoints et payloads relus ; correction du payload Gemini `generateContent` vers `generationConfig.responseMimeType` + `responseJsonSchema` ; tests de contrat par protocole. Validation locale complète confirmée verte par l’utilisateur après 006a/006b.
- `[x] P3.2` Tester avec serveurs HTTP simulés les payloads, authentifications, JSON structuré, en-têtes, timeouts, erreurs HTTP, corps invalides et réponses partielles. **Patch 006/006a/006b :** tests HTTP pour les six adaptateurs, credentials/en-têtes, HTTP 401/302, timeout, réponse 200 non JSON, détection `MAX_TOKENS`, `Retry-After`, absence de fuite des corps d’erreur ; 21 tests adaptateurs passent et les 123 tests de la crate passent. Clippy strict et `verify.sh` confirmés verts par l’utilisateur.
- `[x] P3.3` Vérifier les capacités effectives annoncées par chaque adaptateur et distinguer capacités fonctionnelles et capacités techniques réelles par modèle/endpoint. **Patch 006 :** capacité agrégée déclarée par l’adaptateur et tests `structured_json`, `json_schema`, `streaming`. **Patch 007 :** ajoute `structured_output_mode` au profil (`protocol_default`, `json_schema`, `json_object`), avec compatibilité des profils historiques, choix explicite par modèle/endpoint, rejet des combinaisons non encodables, payloads adaptés et tests. Il n’y a pas de négociation distante commune ; le mode est une déclaration de configuration vérifiable par l’opérateur, pas une détection automatique. Validation locale du patch 007 confirmée verte par l’utilisateur.
- `[x] P3.4` Garantir que la résolution explicite, le défaut et toute la chaîne fallback respectent la capacité demandée à chaque étape. **Patch 006 :** vérification des defaults même si le registre est construit en mémoire sans validation, résolution explicite/unique/par défaut et filtrage de la chaîne fallback par capacité. Validation locale confirmée verte par l’utilisateur.
- `[x] P3.5` Vérifier les préconditions de capacité et de budget avant tout appel réseau ; un profil incomplet doit échouer clairement avant facturation. **Patch 006 :** validation du `AiConfig` dans le constructeur de `AiEngine`, vérifications des capacités via le registre et contrôles de budget/capacité du `FallbackProvider`. Tests et `verify.sh` confirmés verts par l’utilisateur.
- `[x] P3.6` Auditer les credentials, keyring, variables d’environnement, erreurs, logs, spans et métadonnées pour exclure toute fuite de secrets. **Patch 006 :** tests de priorité keyring/env, identifiants absents, secrets absents des inspections sérialisées, en-têtes d’authentification et corps d’erreur masqués. Tests, Clippy et `verify.sh` confirmés verts par l’utilisateur.
- `[x] P3.7` Vérifier la stabilité et l’exhaustivité des signatures de routage et des empreintes d’opération, y compris pour un provider unique. **Patch 006 :** signature fallback avec profils ordonnés, protocole et URL effective. **Patch 007 :** ajoute le mode de sortie effectif et l’URL effective au fingerprint de chaque requête, même sans fallback ; teste l’équivalence `protocol_default`/mode explicite identique, et l’invalidation quand le mode ou l’endpoint change. Validation locale du patch 007 confirmée verte par l’utilisateur.

## P4 — Moteur d’exécution universel

- `[x] P4.1` Vérifier que `AiOperationStrategy` permet à un consommateur d’exprimer la sémantique métier sans exposer providers, runtime, budgets ou détails de stockage. **Patch 008 :** retrait du paramètre `safe_input_tokens` de `split_oversized_item` ; la stratégie ne reçoit aucun budget ni détail technique. La scission reste sémantique et le moteur re-mesure les prompts. Validation locale complète du patch 008/008a confirmée verte par l’utilisateur.
- `[x] P4.2` Tester la décision automatique One-Shot / Map-Reduce à partir du contexte, du budget d’entrée, de la sortie attendue et des capacités du provider. **Patch 011/011b :** le choix One-Shot vérifie simultanément le prompt complet comptabilisé et la sortie prévue ; Map et Reduce appliquent également la prévision de sortie avant de former leurs lots/groupes. `AiPromptTemplate.output_estimation_input` permet de cibler le contenu sémantique qui prédit la longueur de sortie sans modifier le prompt réseau. Les ratios de capacité du profil sont réellement appliqués : réserve de contexte, budgets d’entrée par étape, budgets de sortie par étape, fenêtre partagée et accounting. Le mode structuré exact et la limite de contexte provider sont vérifiés avant le réseau ; le fallback expose le mode primaire et valide ses routes individuellement. **Patch 011b** corrige l’attente du test : les deux unités sémantiques tiennent dans un lot Map unique (`map_units == 1`, `reduce_levels == 0`), donc aucune réduction artificielle n’est demandée. Validation locale : `cargo test -p nemo-ai` 156/156, Clippy strict et contrôle d’architecture verts.
- `[x] P4.3` Tester le découpage des unités, le batching basé sur les budgets réels, l’overlap et la scission des unités trop volumineuses. **Patch 008 :** IDs Map non vides/uniques, collisions détectées y compris avec les unités sources, subdivision d’au moins deux éléments et diminution stricte du contenu sérialisé. **Patch 011 :** chaque candidat Map et groupe Reduce est réévalué sur le prompt complet réellement construit, incluant le contexte/overlap sémantique ajouté par la stratégie ; l’acceptation vérifie les budgets d’entrée et de sortie prévus. **Décision d’architecture :** aucun overlap générique n’est fabriqué en dupliquant arbitrairement des tokens ou des unités ; la stratégie exprime le contexte voisin dans le payload/la provenance des `AiWorkItem` et dans `build_map`, sans recevoir de budget technique. Les champs historiques `map_overlap_percent`, `map_overlap_divisor` et `token_budget_ratios.output_escalation_multiplier` restent lisibles pour compatibilité, mais ne pilotent pas les mécanismes génériques actifs. Les formules et budgets par défaut sont documentés et testés. Validation locale : tests `execution_planning_tests` (5), `map_packing_tests` (4), `stage_budget_tests` (1), `output_escalation_tests` (14), `fallback::tests` (11) et suite `nemo-ai` 156/156 verts ; Clippy strict et contrôle d’architecture verts.
- `[x] P4.4` Tester l’escalade de sortie et la replanification adaptative de Reduce, y compris les réponses tronquées. **Patch 008 :** escalade monotone et replanification Reduce ; troncature structurée avec conservation des artefacts bruts et de l’accounting avant retry. Tous les tests `nemo-ai` concernés et la vérification globale ont été confirmés verts par l’utilisateur.
- `[x] P4.5` Auditer les empreintes : type/version sémantique, entrées, prompts/schémas, profil, modèle, provider, capacité et route effective ; exclure les paramètres qui ne doivent pas invalider un résultat (ex. quotas/retry). **Patchs 006/007/008 :** signatures de routage, URL effective, mode de sortie structurée et capacité métier dans les empreintes ; les quotas RPM/TPM et politiques de retry n’invalident pas inutilement un résultat. Tests locaux confirmés verts.
- `[x] P4.6` Préserver les réponses brutes et leur usage quand un provider signale une troncature ; le parseur ne doit pas jeter ces données avant leur persistance. **Patch 008 :** les six parseurs d’adaptateurs retournent une réponse partielle (même vide), le corps brut, le `finish_reason` et l’usage ; le moteur persiste la tentative et les tokens fournisseur avant l’escalade. **Patch 008a :** corrige le sélecteur du test d’intégration (`run_id` + `operation_type`). Tests ciblés, tests complets et vérification globale confirmés verts par l’utilisateur.
- `[x] P4.7` Tester les erreurs de réseau, parsing JSON, validation métier, Map, Reduce et finalisation, sans perdre les étapes déjà validées. **Patch 009 :** un échec de n’importe quelle étape après `operation_started` produit exactement un événement terminal `operation_failed` avec un code stable non sensible ; les émissions locales redondantes sont supprimées. Les scénarios de reprise Map après échec réseau et de reprise locale après échec de `finalize` sont verts. **Patch 010 :** tests moteur JSON invalide (réponse brute conservée, état `ValidationFailed`, aucun résultat parsé/checkpointé), validation sémantique (résultat parsé conservé, rejet non checkpointé, secret redigé et régénération au retry), et panne du deuxième groupe Reduce après checkpoint du premier (Map et premier Reduce réutilisés à la reprise). L’utilisateur a confirmé les patchs 009 et 010 validés. **Hors de P4 :** la récupération locale après réponse brute mais avant checkpoint relève de P5.3/P5.4.

## P5 — Opérations, checkpoints et reprise après interruption

- `[x] P5.1` Définir une identité stable par opération, étape et unité ; réutiliser la même identité lors d’une reprise au lieu de créer de nouveaux appels logiques sans retrouver les anciens. **Patch 012 :** `AiOperationIdentity` combine run, type métier, stage, unit, empreinte d’entrée, version sémantique et fingerprint de requête. Un UUID déterministe (SHA-256 tronqué, bits UUID v5) identifie le manifeste enfant ; `create_execution_call` publie atomiquement un manifeste complet par staging/rename et retrouve le même enregistrement après réouverture ou concurrence de création. `call_and_checkpoint` utilise cette identité et enregistre les retries/évaluations dans le même manifeste ; les états actifs ou `RetryPending` issus d’une interruption sont refusés plutôt que de lancer aveuglément un nouvel appel. Tests de stabilité/réouverture, d’invalidation quand la requête change et de migration du manifeste v3 vers v4 ajoutés. Patch généré, application et diff check vérifiés sur copie ; compilation Rust à confirmer. **Patch 014 :** les états non terminaux ne sont plus refusés : ils passent par `prepare_resume` (P5.3). Validation locale (patch 014) : `nemo-ai` 172/172, Clippy workspace strict, contrôle d’architecture et `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` verts.
- `[x] P5.2` Persister les empreintes de requête, versions, stage/unit et informations de routage associées à chaque appel. **Patch 012 :** stockage durable de `input_fingerprint`, `semantic_version`, `request_fingerprint`, `stage`, `unit_id`, `operation_type` et `run_id` dans `AiOperationRecord.execution_identity`. Les empreintes et la route sont calculées par le moteur et intégrées à l'identité stable. Validation locale en attente. Validation locale (patch 014) : `nemo-ai` 172/172, Clippy workspace strict, contrôle d’architecture et `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` verts.
- `[x] P5.3` Brancher réellement la récupération des réponses brutes déjà persistées sur le chemin d’exécution normal. **Patch 013 :** `AiOperationStore::prepare_resume` calcule un `AiResumePoint` (`Validated`, `RawResponse`, `NoResponse`) ; `call_and_checkpoint` l’utilise pour tout état non terminal au lieu de refuser l’appel (l’ancien refus `Conflict` rendait `prepare_local_retry` inutilisable). Les réponses brutes non indexées (fichier écrit, manifeste non mis à jour) sont récupérées. Validation locale : 160/160, Clippy strict vert. **Patch 014 :** Validation locale (patch 014) : `nemo-ai` 172/172, Clippy workspace strict, contrôle d’architecture et `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` verts.
- `[x] P5.4` Après un crash entre la persistance de la réponse brute et celle du checkpoint, reprendre parsing/validation/checkpoint localement sans rappeler le fournisseur. **Patch 013 :** évaluation locale de la réponse brute, reconstruction du checkpoint depuis un résultat déjà validé, réponse tronquée rejouée avec budget escaladé, nouvel appel uniquement si aucune réponse n’a été persistée. Reste : déduplication de l’usage (P7.3) si le crash survient entre réponse brute et ligne d’usage. **Patch 014 :** l’usage logique n’est écrit que si aucune tentative HTTP n’a été observée, mais une reprise après crash entre réponse brute et ligne d’usage peut encore omettre cette tentative (non dupliquée, non comptée). **Patch 015 :** limite acceptée par l’utilisateur : une tentative n’est pas comptée si le processus meurt entre réponse brute et ligne d’usage (jamais comptée deux fois).
- `[x] P5.5` Garantir la même réutilisation et reprise pour One-Shot et Map-Reduce. **Patch 014 :** même chemin `call_and_checkpoint`/`prepare_resume` pour One-Shot, Map et Reduce ; reprise Map après panne et réutilisation des lots inchangés testées. Reste : scénarios de crash injecté spécifiques Map/Reduce. **Patch 015 :** crashs injectés sur un lot Map, un groupe Reduce intermédiaire et la racine Reduce (5 points chacun) ; seule l’unité interrompue est rappelée.
- `[x] P5.6` Invalider uniquement les résultats dépendants d’une donnée modifiée ; préserver les résultats indépendants dont la provenance reste valide. **Patch 014 :** identifiants d’unités dérivés du contenu (`map-<16hex>`, `reduce-NNNN-<16hex>`) au lieu d’index positionnels ; test `inserting_a_unit_keeps_checkpoints_of_unchanged_batches` (insertion d’une unité : 3 lots réutilisés, seuls les lots touchés rappelés). Validation locale (patch 014) : `nemo-ai` 172/172, Clippy workspace strict, contrôle d’architecture et `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` verts.
- `[x] P5.7` Ajouter des tests de panne injectée entre réponse, accounting, parsing, validation, checkpoint, réduction et finalisation. **Patch 013 :** cinq scénarios One-Shot (après complétion sans checkpoint, après réponse brute, fichier brut non indexé, pendant la validation, pendant l’appel fournisseur). Reste : accounting et scénarios Map/Reduce. **Patch 014 :** scénarios inchangés ; accounting et Map/Reduce restent à couvrir. **Patch 015 :** Map/Reduce couverts (`map_and_reduce_resume_after_crash_without_redundant_provider_calls`).
- `[x] P5.8` Tester réouverture, inspection, reprise et cohérence après redémarrage du processus. **Patch 014 :** les tests de crash rouvrent le store depuis le disque ; cooldowns et réservations survivent à la réouverture du runtime SQLite. Reste : test multi-processus réel. **Patch 015 :** verrou d’opération testé entre vrais processus, y compris la mort du détenteur ; quotas testés entre 8 processus.

## P6 — Runtime, quotas, concurrence et cooldown

- `[x] P6.1` Persister les réservations RPM/TPM avant chaque requête sortante. **Patch 014 :** `ProviderRuntimeManager` SQLite (WAL, `BEGIN IMMEDIATE`), table `ai_runtime_reservations`, base globale `user_data_directory()/ai/runtime.sqlite3`.
- `[x] P6.2` Finaliser, libérer ou réconcilier les réservations après succès, erreur, timeout, annulation et crash. **Patch 014 :** `RuntimePermit::finish` et `Drop` désactivent la réservation ; bail de 30 min pour les réservations orphelines d’un processus tué ; purge au-delà d’un jour. Test `expired_leases_release_concurrency`.
- `[x] P6.3` Ajouter les limites journalières requêtes/tokens uniquement lorsqu’elles sont configurées ; une limite inconnue reste inconnue. **Patch 014 :** `max_requests_per_day`/`max_tokens_per_day` optionnels (null par défaut) dans profils, `ai.runtime`, schéma et validation.
- `[x] P6.4` Ajouter les groupes de quotas partagés entre profils qui utilisent le même compte fournisseur. **Patch 014 :** `quota_group` validé ; `quota_key` partagé par réservations et cooldowns ; test inter-managers.
- `[x] P6.5` Garantir la cohérence multi-processus et multi-Vaults du compteur et des réservations via transactions/coordination persistante. **Patch 014 :** base utilisateur unique (multi-Vaults) et transactions IMMEDIATE ; testé avec plusieurs connexions sur le même fichier, pas encore avec plusieurs processus. **Patch 015 :** tests multi-processus réels (RPM partagée entre 8 processus, concurrence 1 entre 4 processus sans chevauchement, cooldown vu d’un autre processus). Défaut corrigé : une attente de concurrence (durée inconnue) était refusée d’avance et sondée toutes les secondes ; elle attend désormais réellement, sondage 50 ms.
- `[x] P6.6` Persister les cooldowns et restaurer correctement leur état après redémarrage. **Patch 014 :** table `ai_runtime_cooldowns` ; test de réouverture.
- `[x] P6.7` Faire attendre le moteur lorsqu’une limite locale est atteinte, avec attente observable et sans contournement. **Patch 014 :** attente avec événement `quota_wait` (quota, `retry_after_ms`), borne `max_quota_wait_seconds` (900 s par défaut) → `ProviderQuotaWaitExceeded` éligible au fallback ; une requête seule au-delà du TPM/TPD échoue immédiatement.
- `[x] P6.8` Respecter `Retry-After`, cooldown, retries et fallbacks compatibles, sans retry prématuré ni double réservation. **Patch 014 :** routes non finales en `CooldownMode::Fail` (bascule immédiate), dernière route en `Wait` ; chaque tentative réserve puis libère son permis. Reste : test de bout en bout Retry-After + fallback. **Patch 015 :** bout en bout fallback → retry → quotas : Retry-After court respecté sur le même profil (aucun retry prématuré, une réservation par tentative, toutes libérées) ; Retry-After long → bascule immédiate, cooldown persistant ≥ Retry-After, profil sauté ensuite sans tentative HTTP. 401/403 ne déclenchent plus de cooldown.
- `[x] P6.9` Définir l’annulation/interruption des attentes et appels et éviter les réservations orphelines. **Patch 014 :** `AiCancellation` vérifiée avant chaque tentative, pendant l’attente de quota et avant chaque retry ; `operation_interrupted` émis, opération reprenable. Un appel HTTP déjà en vol n’est pas interrompu.

## P7 — Usage, accounting et événements

- `[x] P7.1` Enregistrer chaque tentative HTTP réellement envoyée séparément, pas seulement un appel logique avec un compteur agrégé de retries. **Patch 014 :** `AiCallObserver::attempt_finished` → une ligne `http_attempt` par tentative ; `logical_call` seulement si aucune tentative observée. Test 503 puis succès : 2 lignes.
- `[x] P7.2` Conserver par tentative : provider, profil, modèle, capacité, opération, tokens estimés et rapportés, durée, statut et erreur structurée. **Patch 014 :** + stage, unit, numéro de tentative, `failure_code`, `quota_wait_ms`, `finish_reason`.
- `[x] P7.3` Comptabiliser attente, retry, fallback, succès et échec sans doublons, y compris après reprise. **Patch 014 :** pas de doublon logique/HTTP ; reprise locale sans nouvelle ligne. Reste : tentative perdue si crash entre réponse brute et ligne d’usage (voir P5.4). **Patch 015 :** usage cumulé par opération (`AiUsageQuery.operation_id`), estimation d’entrée séparée de la réserve de sortie ; limite de crash acceptée (P5.4).
- `[x] P7.4` Calculer les coûts uniquement avec des tarifs explicitement configurés et versionnés ; ne jamais inventer un coût fournisseur. **Patch 014 :** `ProviderPricing` optionnel par profil (version, devise ISO, prix par million) ; sans tarif, coût nul et compté dans `uncosted_count`.
- `[x] P7.5` Fournir des API de consultation, filtrage et agrégation par période, profil/provider, modèle, capacité et opération. **Patch 014 :** `AiUsageQuery`, `summary`, `aggregate` (profil, modèle, capacité, opération, jour), `list`.
- `[x] P7.6` Ajouter des événements distincts pour attente de quota et retry programmé ; ne pas présenter `request_queued` comme une vraie attente si aucune attente n’a eu lieu. **Patch 014 :** `quota_wait`, `retry_scheduled`, `fallback_switched` ; `request_queued` supprimé.
- `[x] P7.7` Émettre les événements d’interruption et d’échec à chaque frontière pertinente, avec assez d’informations pour reprendre. **Patch 009 :** événement terminal d’échec centralisé pour toutes les erreurs remontées par `AiExecutionEngine::execute`, avec code sans secret et sans doublons. `operation_interrupted` reste à traiter avec une véritable API d’annulation/interruption (P6.9) ; ne pas l’émettre artificiellement pour un timeout ou une erreur réseau. **Patch 014 :** `operation_interrupted` émis sur annulation explicite.
- `[x] P7.8` Stabiliser les événements sérialisés pour les futurs clients : versionnement/compatibilité, identifiants et tests de sérialisation. **Patch 014 :** `schema_version`, `sequence` continue par opération, `occurred_at`, variante `unknown` tolérée ; tests de sérialisation.

## P8 — Qualité, vérification, tests et documentation

**Anomalie externe (résolue au patch 014, `verify.sh` vert) :** `cargo test -p nemo-ai` (156/156), Clippy strict et `check-nemo-ai-architecture.sh` passent après 011b. Le `verify.sh` workspace échoue néanmoins sur `nemo-asr::faster_whisper::tests::process_runner_requires_jsonl_stdout_to_be_opted_in` (assertion `stdout non vide`), test inchangé par les patchs `nemo-ai` et déjà rencontré avant P4. Conformément au périmètre, aucun correctif ASR n’est inclus dans ce backlog ; le feu vert global du workspace reste à rétablir ou à classer comme anomalie externe avant la clôture définitive de phase 1.

- `[x] P8.1` Supprimer les `#[allow]` qui masquent Clippy dans `nemo-ai` et traiter les causes. **Patch 014 :** aucun `allow(clippy…)` restant dans `nemo-ai`.
- `[x] P8.2` Remplacer les APIs à trop nombreux arguments par des structures de contexte typées. **Patch 014 :** `Run`, `CallSpec`, `UsageSample`, `AiOperationRequest`.
- `[x] P8.3` Éliminer `expect()`/`unwrap()` dans le code et les tests concernés ; propager les erreurs explicitement conformément aux règles du dépôt. **Patch 014 :** tests convertis en `Result`.
- `[x] P8.4` Compléter les tests unitaires, HTTP simulés, intégration, migration, persistance, reprise, concurrence et multi-processus. **Patch 014 :** +14 tests (reprise, runtime SQLite, usage, événements, extensions moteur). Reste : multi-processus réel, crash Map/Reduce. **Patch 015 :** 198 tests nemo-ai (multi-processus, façade `AiEngine` sur HTTP simulé, registre d’opérations, verrou, provenance après fallback).
- `[x] P8.5` Intégrer les contrôles d’architecture au workflow de vérification. Tâche `ai-architecture` / `contracts` de `verify.sh`.
- `[x] P8.6` Mettre à jour README et documentation technique pour décrire uniquement les garanties réellement testées. **Patch 014 :** README `nemo-ai` et `docs/nemo-ai-engine.md`.
- `[x] P8.7` Obtenir sur la machine du dépôt : `cargo check -p nemo-ai`, tests `nemo-ai`/`nemo-config`, Clippy strict (`--all-targets -- -D warnings`), `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh`, et les validations globales requises par le dépôt. **Patch 014 :** tous verts (verify.sh exit 0, y compris le test ASR auparavant signalé, vraisemblablement une course ETXTBSY intermittente).

---

## Patch 015 — Audit indépendant de nemo-ai et corrections

Un audit indépendant du plan d’implémentation a relevé 17 écarts ; tous sont traités :

1. **(bloquant)** La signature de routage sérialisait le profil entier : modifier un quota, un retry, un tarif, un timeout ou le nom d’une variable de clé invalidait tous les checkpoints. Elle ne retient plus que les paramètres sémantiques (identité, modèle, endpoint, protocole, mode de sortie, température, contrat et budgets). Test sur un vrai `FallbackProvider`.
2. Après un fallback, checkpoint, manifeste et rapport enregistrent la route qui a réellement répondu (`provider_profile_id`, modèle) ; `AiExecutionReport.served_profile_ids` ; `fallback_switched` porte le modèle cible.
3. Registre des opérations complètes (`AiRunStore`, `vault/ai/runs/<id>/run.json`) : type, version, empreinte d’entrées et de route, clé métier, état, nombre d’exécutions, rapport (durée, usage cumulé) et résultat final. Une opération terminée aux mêmes entrées est servie sans recalcul ; une incomplète est reprise ; `AiRunPolicy::Recompute` exige un recalcul explicite (nouvelle opération).
4. Verrou exclusif par opération (transaction SQLite `EXCLUSIVE`, libérée si le processus meurt) : deux exécutions simultanées ne facturent jamais deux fois (`AiError::OperationInProgress`).
5. `AiEngine::from_parts` (injection de la configuration, des identifiants, du runtime et de l’usage) et tests de bout en bout sur serveur HTTP simulé.
6. `AiProfileSelection::Adjusted` remplacé par `AiProfileAdjustment` : seuls modèle, température et calibration sont ajustables ; endpoint, HTTP non sécurisé, identifiants, quotas, retries et fallbacks restent ceux de la configuration ; un autre modèle perd le tarif configuré.
7. Événements : `operation_type` et numéro d’`execution` (le couple exécution/séquence ordonne toutes les reprises), noms sérialisés figés par test.
8. Usage : filtres `operation_id` et `provider_kind`, regroupement par type de fournisseur, `repeated_attempt_count`, réserve de sortie séparée de l’entrée estimée.
9. Groupes de quotas : limites identiques exigées, nom de groupe distinct de tout profil. La fenêtre journalière est glissante sur 24 h, plus stricte qu’une remise à zéro calendaire (jamais de dépassement).
10. Runtime global : échec explicite si le registre persistant est indisponible (plus de repli silencieux en mémoire) ; timeout fournisseur borné à 1 800 s, bail des réservations 35 min.
11. Clés d’idempotence : aucun des six protocoles ne documente officiellement d’en-tête d’idempotence ; aucun en-tête non documenté n’est envoyé. L’idempotence est garantie localement (verrou, réponse brute persistée avant traitement, reprise sans rappel).
12. Plus aucun `panic!` (tests convertis en `Result`, repli journalisé et testé pour les valeurs par défaut).
13. nemo-ai ne cite plus de commande CLI : erreurs typées `LlmError::MissingCredential` / `ProviderConfigError::MissingProviderCredential`, le conseil sera formulé par la CLI.
14. Checkpoints : `call_id`, `prompt_version`, empreinte du schéma, usage ; API `list` et `purge` par opération.
15. 401/403 ne mettent plus un profil en cooldown (attendre ne les résout pas).
16. Capacités `transcription`/`embeddings` : hors phase 1, prévues avec l’ASR distante (étape 6 du plan).
17. Contrôle d’architecture des consommateurs (aucun appel direct à un provider) : à ajouter lors de la phase 3, avec la suppression de nemo-llm.

Validation : `cargo test -p nemo-ai` 198/198 (stable sur trois exécutions), Clippy workspace strict, `check-nemo-ai-architecture.sh` et `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` verts.

---

## Patch 016 — Phase 2, étape A : l’application et la CLI passent sur nemo-ai

Aucune caisse ne dépend plus de `nemo-llm` (supprimée en phase 3).

1. **Types Digest** déplacés dans `nemo-domain::digest` (items, provenance, versions de schéma, `DigestValidationError`, `DigestSourceMap`). Cela concerne `nemo-export`, `nemo-cli` et `nemo-app`. Le déballage de l’enveloppe de sortie du modèle reste côté application.
2. **`DefaultsRegistry`** déplacé dans `nemo-config` (`user_defaults.rs`).
3. **Contrats métier** (prompts, schémas, validateurs Digest, fragments, enrichissement, questions, questions sources, sujets) : ils vivent dans `nemo-app/src/ai_contracts`, sur les types de `nemo-ai`. Le domaine Digest garde ses contrats ; nemo-ai reste générique.
4. **Budgets.** `nemo-app` applique la sémantique validée au patch 011 (pourcentages et diviseurs plafonnent tous deux, le plus prudent l’emporte). Le chevauchement Map est calculé par Digest (`digest_map_overlap_tokens`, depuis `map_overlap_percent`). **Changement de comportement :** avec les diviseurs par défaut, Digest découpe davantage (entrée One-Shot ≈ 1/8 du contexte utile, regroupement Reduce ≤ 8). Les tests de contexte Digest utilisent des diviseurs neutres pour rester pilotés par le contrat du modèle.
5. **Configuration.** La CLI lit `ai/providers.toml` via `AiConfigStore`, avec migration unique et non destructive de l’ancien `providers.toml`. Les chemins de tokenizer relatifs sont résolus par rapport au fichier qui les déclare.
6. **Routage.** La CLI ne construit plus aucun adaptateur. `AiEngine::structured_route` (`AiRouteRequest`, `AiRouteOverrides`) applique l’ordre `--provider` > préférence de la fonctionnalité > défaut de la capacité, avec runtime, quotas et fallbacks. Seul Digest suit `digest.provider` / `digest.temperature` / `digest.timeout_seconds`. Questions et sujets ne les héritent plus ; les sujets passent désormais par quotas et fallbacks.
7. **Identifiants manquants.** `ProviderFallbackExhausted` liste les profils sans identifiant, et la CLI affiche la commande `set-credential` correspondante (nemo-ai ne cite aucune commande).
8. **nemo-asr.** Le lancement du worker réessaie sur `ETXTBSY` (course réelle entre écriture et exécution), et la fixture de test publie le script par renommage atomique.

9. **Audit de contournement (fin d'étape A).**
   - Aucun appel HTTP vers un fournisseur IA hors de `nemo-ai`. Les seuls clients HTTP restants servent au téléchargement des modèles ASR et à la mise à jour de la CLI.
   - `nemo-app` réenveloppait lui-même un fournisseur non géré avec `ManagedProvider`. Ce chemin était mort en production, puisque toute route `structured_route` est un `FallbackProvider`. Dans les tests, il réservait des quotas dans le vrai `~/.local/share/nemo/ai/runtime.sqlite3`. Il est supprimé : Digest, Questions et Topics refusent maintenant tout fournisseur qui n'est pas une route `nemo-ai` (`ensure_nemo_ai_route`, testé).
   - La crate `nemo-llm` est supprimée du workspace (anticipation de la phase 3). Ses tests de défauts ASR sont déplacés dans `nemo-config/tests/asr_defaults.rs`.
   - `check-nemo-ai-architecture.sh` vérifie désormais aussi les consommateurs : pas de crate `nemo-llm`, pas de dépendance à `nemo-llm`, et aucun `ProviderAdapter`, `FallbackProvider`, `RetryingProvider`, `QuotaManagedProvider`, `ManagedProvider`, `ProviderRuntimeManager` ou `ProviderRoute` hors de `nemo-ai`. Le contrôle a été validé par injection d'une violation.

10. **5.3.2 — `digest prepare` idempotent.**
    - Empreinte sémantique (`input_fingerprint`, version de recette 1) sur :
      - la séance ;
      - les ressources (identifiant, SHA-256, taille) ;
      - les exclusions ;
      - les paramètres d'extraction (les langues OCR ne comptent que si l'OCR est actif) ;
      - les extraits réellement préparés, donc les révisions de transcription approuvées ;
      - le lexique.
    - Index `prepared/<séance>/index/<empreinte>.json` et pointeur `index/active.json`.
    - Aux mêmes entrées, le paquet existant est renvoyé sans être réécrit (son SHA reste celui référencé par les plans) et redevient le paquet actif, même s'il est plus ancien qu'un autre.
    - Un index périmé (paquet absent, modifié, autre empreinte) déclenche une reconstruction.
    - La CLI affiche « Sources inchangées — paquet de contexte existant réutilisé » ; la sortie JSON expose `reused_existing` et `input_fingerprint`. `schemas/digest-context.schema.json` accepte `input_fingerprint`.
    - Tests : réutilisation, langues OCR sans OCR, exclusion, retour à un ancien paquet, index périmé, ajout de ressource.

11. **5.3.3/5.3.4 — Digest sur `AiExecutionEngine` (génération et reprise faites ; préflight et plan à blanc restants).**

    Décisions de l'utilisateur (2026-12-10) :
    - Pas de pont pour les anciens checkpoints.
    - Hors terminal :
      - un run terminé aux mêmes entrées est réutilisé (recalcul seulement avec `--recompute`) ;
      - un run incomplet aux mêmes entrées est repris automatiquement ;
      - un run incomplet sur des sources modifiées produit une erreur qui demande `--resume <run>` ou `--abandon`.
    - En terminal, la CLI pose la question.
    - Plus de limite de tentatives métier (`max_attempts`, `digest resume --force`) : une reprise ne rejoue que les étapes non validées.

    Fait :
    - **B1 — `service/digest_strategy.rs` (`DigestStrategy`).**
      - Entrée sémantique `DigestOperationInput` : séance, titre, lexique, extraits, niveau de détail, consignes. L'identifiant et la date du paquet en sont exclus.
      - Une unité par extrait. Une unité trop grande est subdivisée à la frontière sémantique la plus proche du milieu ; la seconde moitié reprend au plus un quart de la première comme contexte `overlap`. Le chevauchement est désormais sémantique, plus fixé par `map_overlap_percent`.
      - Les identités Map/Reduce sont dérivées des entrées, et l'enveloppe Outcome est déballée dans `accept_stage_result`.
      - Validations reprises : citation exacte des segments transmis, citation obligatoire pour un fichier texte, retrait d'une citation optionnelle invalide quand la page ou l'intervalle suffit, Reduce limité aux preuves et topics de ses enfants.
      - Finalisation en `DigestDraft` dans les deux modes.
      - Tests : Map/Reduce complet sur le moteur puis réutilisation sans appel, One-Shot, citations, Reduce, subdivision.
    - **Calibration de l'estimation de sortie déplacée dans `nemo-ai`.**
      - L'engine applique le 95e centile du rapport sortie/entrée des 200 dernières tentatives du même type d'opération et modèle, majoré de `reduce_group_shrink_percent` si un Reduce a été tronqué.
      - La valeur est figée dans `AiRunRecord.calibrated_output_percent` et exposée dans `AiExecutionReport` : une reprise garde ses budgets et ses checkpoints.
      - Testé. Remplace `digest_calibration.rs`, qui sera supprimé avec l'ancien pipeline.

    - **B2 — Génération Digest sur l'engine (`service/digest_run.rs`).**
      - `run_digest*`, `run_digest_use_case`, `resume_digest_run*` prennent une `nemo_ai::AiRoute` (profil, provider, `AiExecutionEngine`). La CLI passe `AiStructuredRoute::as_route()`.
      - L'engine tourne sur un thread dédié ; ses `AiEvent` sont relayés en `ExecutionProgress` (étapes, quotas, retries, fallbacks, checkpoints) avec `ai_operation_id` et `run_id`.
      - Persistance métier conservée : job et tentative, `digest.json`, manifeste `digest_run_manifest`/`needs_review`, questions sources, enrichissement. Le manifeste ajoute `ai_operation_id`, `digest_input_fingerprint`, mode, unités Map, niveaux Reduce, étapes réutilisées, `reused_result`, `calibrated_output_percent`, usage et profils servis.
      - Mêmes entrées : le résultat terminé est réutilisé sans appel ; `RunDigestInput.recompute` force un recalcul complet (pré-requis de `--recompute`).
      - Reprise : même opération nemo-ai (identifiant lu dans le manifeste d'échec, ou retrouvé par empreinte après un arrêt brutal), même profil et même modèle exigés. Un run de l'ancien pipeline est refusé avec un message qui demande `nemo digest run`.
      - Limite de tentatives supprimée : plus de `--force` ni de `MAX_FORCED_DIGEST_JOB_ATTEMPTS` ; un job au plafond reçoit une tentative de plus à la reprise.
      - `digest runs list` affiche l'état de l'opération nemo-ai, son nombre d'exécutions et les étapes validées. `digest usage`/`runs show` exposent l'opération et l'usage par étape.
      - `AiError` est converti en `AppError` (issue modèle, résultat invalide, annulation, conflits).
      - Correctif de subdivision : le contexte hérité de la première moitié est lui aussi borné au quart du morceau ; sinon la subdivision ne convergeait pas sous le budget Map.
      - `AiExecutionEngine::in_memory()` évite aux tests consommateurs de toucher `ProviderRuntimeManager`. `verify.sh contracts` exécute désormais `check-nemo-ai-architecture.sh`.
    - **B4 (partiel) — Ancien pipeline supprimé.**
      - Supprimés : `digest/{orchestration,persistence,reduce,reduce_persistence}.rs`, `service/digest_calibration.rs`, les exécuteurs Map/Reduce exportés par `nemo-app` (ils appelaient le provider hors engine), la revalidation locale des opérations `digest_single_shot`/`digest_map:`/`digest_reduce:` (refusée avec un message explicite), la copie de checkpoints, les schémas `digest-fragment-artifact`, `digest-pipeline-manifest`, `digest-reduce-level-manifest` et `digest-reduce-plan`.
      - Tests portés sur l'engine : reprise après échec Map et après échec Reduce, preuve invalide jamais checkpointée et seule rejouée (Map et Reduce), charge Map-Reduce, sources mixtes, run validé immuable.

    Reste :
    - **B3 (fait)** : préflight 5.3.3.
      - `NemoApp::preflight_digest_run` calcule l'empreinte métier sans appel IA ; elle couvre la version sémantique, les sources, le niveau et la consigne, et le profil et le modèle sont comparés à part.
      - `run_digest_use_case` applique `DigestRunMode` (`auto`, `reuse`, `recompute`, `abandon`, `resume`). Un run terminé aux mêmes entrées est renvoyé tel quel (`disposition: reused_existing`) ; un run incomplet aux mêmes entrées est repris ; un run incomplet sur d'autres entrées est refusé avec `--resume <run>`/`--abandon`.
      - Le CLI ajoute `--recompute`, `--abandon` et `--resume <RUN>`, et pose les questions dans un terminal.
      - Le domaine autorise l'abandon (`cancelled`) d'un job `failed`/`interrupted`.
      - Les runs de l'ancien pipeline ne bloquent pas la génération.
    - **B4 (suite, fait)** : plan à blanc du moteur.
      - `AiExecutionEngine::plan` / `AiRoute::plan` (`nemo-ai/src/execution/planning.rs`) appliquent les décisions d'`execute` sans appel, verrou ni écriture : calibration, choix One-Shot/Map-Reduce avec sa raison (`AiPlanDecision`), unités Map identifiées comme à l'exécution, estimation Reduce. `safe_request_with_stage_budgets` s'appuie sur la même estimation.
      - Un test vérifie que les unités Map planifiées sont exactement celles qui sont exécutées et checkpointées.
      - `digest plan`/`digest estimate` utilisent ce plan avec la même route que `digest run` (`--model`, `--detail-level`, séance facultative). `DigestPlanningReport` porte l'empreinte métier et le plan moteur.
      - Supprimés : `digest/planner.rs`, `digest/map.rs` et leurs exports publics (`DigestGenerationPlan`, `DigestPlanConfiguration`, `DigestWorkUnit*`, `DIGEST_TOKEN_ESTIMATOR`, `build_digest_map_request`), ainsi que le découpage par jetons de `segmentation.rs`, devenu mort.
      - Corrigé : `digest prepare` affichait un chemin de plan qui n'existait jamais ; il indique désormais la commande `nemo digest plan <séance>`.
    - **5.3.5 (fait)** : questions sources sur l'engine.
      - L'audit a révélé que `extract_and_persist_source_questions` appelait directement `provider.generate_structured`, extrait par extrait (tranches fixes de 4 000 caractères, sortie plafonnée à 1 024 jetons, plafond de 10 000 requêtes). Ce contournement est supprimé.
      - `SourceQuestionsStrategy` (`service/source_questions_strategy.rs`, opération `digest_source_questions`) envoie une requête multi-sources en One-Shot, sinon des lots Map formés par le moteur selon le prompt réel.
      - Un extrait trop grand est subdivisé avec un recouvrement borné au quart. Chaque lot est validé contre ses propres preuves (bornes fusionnées par ressource) avant checkpoint, puis les lots sont consolidés localement (`AiReduction::Local`). La reprise et la réutilisation passent par le moteur.
      - Seule la constante de pagination SQLite (500) reste, comme garde-fou technique.
      - Le relais d'événements du moteur est générique (`execute_on_engine`).
      - Le manifeste des questions sources passe en version 2 : opération nemo-ai, mode, lots, usage.
    - **5.3.8 (fait)** : enrichissement explicite sur l'engine.
      - `requests_explicit_enrichment` (détection par formulations françaises), le plafond de sortie de 2 048 jetons et l'appel direct à `provider.generate_structured` sont supprimés, ainsi que l'`#[allow(clippy::too_many_arguments)]`.
      - Activation explicite : `digest run --enrich`/`--no-enrich`, sinon le default `digest.enrichment` (`false`, clé facultative pour les defaults installés antérieurs). L'activation entre dans l'empreinte métier (inchangée sans enrichissement) et dans les options du run ; une reprise conserve celle du run source.
      - `EnrichmentStrategy` (`service/enrichment_strategy.rs`, opération `digest_enrichment`) : One-Shot sinon lots d'éléments sources, validation par lot (rattachement aux éléments du lot, topics autorisés) avant checkpoint, consolidation locale.
      - `enrichment/validated.json` passe en version 2 (opération, mode, lots, usage) ; le manifeste du run expose `digest_enrichment`, `enrichment_ai_operation_id`, `enrichment_token_usage`.
    - **5.3.6 (fait)** : génération de questions sur l'engine.
      - `QuestionDraftsStrategy` (`service/question_drafts_strategy.rs`, opération `question_drafts`) : One-Shot sinon lots d'éléments approuvés ; chaque lot reçoit une part du plafond proportionnelle à sa taille, est validé contre ses propres éléments avant checkpoint, puis les lots sont concaténés et tronqués au plafond global.
      - L'entrée du moteur exclut identifiant, horodatage de génération et questions existantes : une relance sur les mêmes entrées reprend l'opération incomplète ou, après succès, renvoie le résultat précédent (`reused_existing`) ; `--recompute` régénère en transmettant les questions existantes pour éviter les doublons.
      - Le refus « prompt trop grand » (estimation par octets) est supprimé : le moteur forme des lots selon le prompt réel.
    - **5.3.7 (fait)** : suggestions de topics sur l'engine.
      - `TopicSuggestionsStrategy` (`service/topic_suggestions_strategy.rs`, opération `topic_suggestions`) : One-Shot sinon lots d'extraits (subdivision avec recouvrement partagée avec les questions sources), validation par lot contre ses preuves, fusion locale des propositions de même cible (topic ou label normalisé) : confiance maximale, preuves réunies et bornées.
      - `TopicSuggestionRunOutcome.raw_response_path` est remplacé par `ai_operation_id` : requêtes et réponses vivent dans les checkpoints du moteur.
    - **5.3.10 (fait)** : `nemo ai` sur les stores du moteur ; ancien registre supprimé.
      - Supprimés : `nemo-app/src/ai_operations.rs`, les reprises locales `retry_question_draft_operation`/`retry_topic_suggestion_operation`, `nemo ai retry|repair`, `nemo digest inspect|retry|repair` et leurs entrées (`ListAiOperationsInput`, `ShowAiOperationInput`, `RetryAiOperationInput`, `CorrectAiOperationInput`). Aucun pont pour les anciennes opérations.
      - `nemo ai list [--type] [--limit]` et `nemo ai show <op>` lisent `AiRunStore` et `AiCheckpointStore` ; `nemo ai usage [--days] [--operation] [--type] [--provider] [--model] [--by …]` lit la base d'usage de `nemo-ai`.
      - `check-nemo-ai-architecture.sh` refuse désormais tout appel `generate_structured` et tout `AiOperationStore` hors de `nemo-ai` dans le code de production.
      - Audit : plus aucun appel fournisseur direct dans `nemo-app` ni `nemo-cli` ; toutes les fonctionnalités IA passent par `AiRoute::execute`.

    - **Règle de relance (faite)** : commune à toutes les opérations IA (digest, questions sources, enrichissement, questions, topics).
      - Entrées identiques (sources, options métier, profil/modèle) et opération terminée : résultat existant renvoyé, aucun appel ni repersistance ; opération incomplète : reprise depuis les checkpoints.
      - `--recompute` (`digest run`, `questions generate`, `topics suggest`) force le recalcul puis fusionne : nouveaux éléments ajoutés ; pour les topics, une proposition de même cible qu'une suggestion en attente la remplace en place (`create_topic_suggestion_run` renvoie les suggestions réellement persistées).
    - **Audit CLI et documentation (fait)** : commandes de premier niveau et sous-commandes `digest` dans l'ordre du parcours d'étude, descriptions harmonisées, tous les arguments documentés ; `docs/cli-reference.md` régénérée depuis le binaire (options globales non répétées) ; docs fonctionnelles revues.

Reste en phase 2, dans l'ordre décidé le 2026-12-11 :
1. **Recherche : `nemo search` — V1 livrée.** `nemo find` est fusionné dans `nemo search`.
   - Crate primitive `nemo-search`, sans dépendance Nemo. Elle gère :
     - la normalisation (sans accents ni casse) ;
     - les préfixes, les fautes légères et les années abrégées ;
     - le classement : proximité (contexte actif, sélection récente, autre), puis score, puis récence ;
     - le mélange équitable des types et la pagination.
     `nemo-app` construit les candidats, et le dépôt SQLite renvoie la ressource d'origine de chaque extrait FTS5.
   - Types : `year`, `course`, `session`, `document`, `audio` (métadonnées) et `content` (texte indexé). Sans `--type`, un peu de chaque type par page, affiché en blocs.
   - `--page` / `--limit` (défaut `cli.search_limit` = 20 ; l'ancienne clé `find_limit` reste lue). Rang global stable et commande de la page suivante.
   - `--use N` (ou `--use` interactif) fait d'un résultat le contexte de travail. Le slug d'un cours est désormais accepté comme référence.
   - Suites possibles : digests, quiz et questions comme types cherchables ; recherche sémantique par embeddings locaux si le besoin apparaît.
2. **Arrêt propre de l'application et notifications** (`NEMO_ARRET_SUR_ET_NOTIFICATIONS_A_FAIRE.md`). Livré : arrêt propre (`nemo-shutdown`), processus externes et capture audio compris, et notifications hors focus (`nemo-notify`) dans le terminal. Notifications de la page web locale : hors périmètre (décision du 2026-12-11).
   - Garde d'arrêt : tout traitement en cours (écriture sensible, persistance d'un résultat, checkpoint) peut se déclarer protégé ; un Ctrl+C ou la fermeture de la fenêtre lui laisse le temps de terminer avant l'arrêt.
   - Capture de Ctrl+C avec confirmation : Nemo demande si l'utilisateur veut vraiment quitter, puis s'arrête proprement ; un second Ctrl+C reste un arrêt forcé explicite.
   - Autres mécanismes utiles à prévoir : délai maximal d'attente, état de reprise affiché à la relance, journalisation de l'arrêt.
   - Notifications système quand le terminal ou la page n'a pas le focus et que Nemo attend une action de l'utilisateur (autorisation, confirmation, fin d'un long traitement).
Ordre révisé pour la 0.5 (décision du 2026-12-11) :

3. **Import/export de contenus** (`NEMO_IMPORT_EXPORT_IMPLEMENTATION_SPEC.md`) — livré : crate `nemo-package`, `nemo export`, `nemo import`, migration 0013, guide `docs/import-export.md`.
4. **Gestionnaire de ressources `nemo-deps`** : refonte lourde (`NEMO_GESTIONNAIRE_RESSOURCES_HANDOFF.md`), puis stabilisation de l'ensemble avec l'import/export.
5. **Compaction des sources.** Décisions du 2026-12-11 :
   - s'applique à **tous les documents texte** (extractions, transcriptions, notes), pas seulement aux transcriptions ;
   - les modes portent des **noms**, pas des numéros : un mode **déterministe, sans IA** (normalisation des espaces, suppression des répétitions, hésitations et lignes vides, fusion des fragments) et des modes IA (**nettoyage**, **condensation**) ;
   - **par défaut**, avant un digest, le mode déterministe s'applique à toute source jamais compactée ; les modes IA restent explicites ;
   - traçabilité (révision dérivée qui référence la source et le mode, comme les révisions de transcription) et contrôles automatiques (couverture des termes, ratio de réduction, refus d'une sortie qui invente du contenu) : accord ;
   - **question ouverte : regroupement des blocs.** L'utilisateur souhaite placer le plus de blocs possible dans une même requête. Les « 8 000 tokens par bloc » de la proposition initiale étaient la taille d'un bloc de découpage, pas une limite par requête. Une requête peut regrouper plusieurs blocs identifiés, à deux conditions : l'entrée tient dans la fenêtre sûre du modèle, et la **sortie** aussi. La sortie est la vraie limite : un nettoyage rend presque autant de texte qu'il en reçoit, donc la taille d'une requête dépend surtout du plafond de sortie du modèle. Le planificateur Map de `nemo-ai` sait déjà regrouper des éléments jusqu'au budget de l'étape ; il suffit d'en calculer le budget à partir de la sortie attendue (entrée × ratio du mode) ;
   - **question ouverte : niveau de modèle.** Modèles légers à fort quota gratuit (type Flash Lite) pour le nettoyage, plus capables pour la condensation ? Le choix se fera par capacité IA dédiée (`compaction`), routée comme les autres, et non par fournisseur.
6. **ASR distant** (5.3.11). Décisions du 2026-12-11 :
   - un **moteur de transcription** configuré par le module ASR (`nemo config asr`) : fournisseur, modèle et paramètres propres au moteur ; le local reste le défaut ;
   - implémentation générique, jamais propre à un fournisseur ; **Gemini en premier** (usage prévu de l'utilisateur), OpenAI aussi si son implémentation est vérifiée ;
   - **pas de temps réel** : la transcription s'exécute toujours après l'enregistrement, sur le fichier ou ses segments, avec un recalage des horodatages entre segments ;
   - émet les mêmes événements de progression et produit **la même sortie** que l'ASR local (`transcript.json`, segments, diagnostics), afin que révisions, digest et recherche ne voient aucune différence.
7. **Questions ouvertes** (5.3.9) : mises de côté ; probablement déplacées vers le plan d'évolution. Piste : pour les questions ouvertes importées des sources, l'IA pourrait proposer une réponse ou les transformer en QCM. Décision maintenue : sans modèle capable de corriger une réponse ouverte, ces questions ne sont pas proposées dans les quiz.

Règle de publication : avant la sortie de la 0.5, `docs/implement_project` doit être vide. Ce qui n'est pas fait passe dans un fichier « plan d'évolution » (axes d'amélioration, interface graphique comprise).

Validation (après 5.3.5 à 5.3.10) : Clippy workspace strict, `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` vert. Historique — validation (après B2 et B4 partiel) : Clippy workspace strict, `cargo test` nemo-ai 205, nemo-app 212 (les tests de l'ancien pipeline sont supprimés ou portés sur l'engine), nemo-cli 162, `check-nemo-ai-architecture.sh` (désormais dans `verify.sh contracts`), `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` verts.

---

## Journal des patchs

### Patch 001 — Configuration et intégrité initiales

**Statut :** appliqué et validé localement par l’utilisateur ; tous les tests, Clippy et `verify.sh` demandés sont verts après le correctif 001a.  
**Fichiers :**
- `crates/nemo-ai/src/config.rs`
- `crates/nemo-ai/src/adaptive.rs`
- `crates/nemo-config/src/lib.rs`

**Contenu :**
- migration du registre historique `providers.toml` vers `ai/providers.toml`, sans toucher au fichier historique ;
- pas de fallback silencieux vers l’ancien fichier lorsqu’une nouvelle configuration existe mais est invalide ;
- migration persistée du schéma v1 dans le nouvel emplacement ;
- lecture bornée et refus des liens symboliques pour les fichiers de configuration ; nettoyage du fichier temporaire en cas d’échec d’écriture/publication ;
- validation effective du bloc `ai` dans les defaults, sans réintroduire le plafond historique de dix retries ;
- résolution des chemins relatifs des tokenizers depuis le répertoire de configuration utilisateur ;
- premiers tests de migration historique, de non-régression et de validation des defaults.

**Validation à effectuer après application :**
```bash
cargo test -p nemo-ai
cargo test -p nemo-config
cargo clippy -p nemo-ai --all-targets -- -D warnings
cargo clippy -p nemo-config --all-targets -- -D warnings
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Le test signalé a montré que `legacy_max_output_tokens` n’était pas récupéré dans le chemin de migration du registre historique. Le patch 001a explicite l’extraction du champ ancien avant désérialisation, puis vérifie qu’il n’est pas réécrit dans la configuration courante (il est désormais obsolète et les budgets sont calculés). Aucune compilation Rust n’a pu être exécutée dans l’environnement de préparation, car `rustc` et `cargo` n’y sont pas installés.

### Patch 001a — Correction de lecture du plafond historique

**Statut :** appliqué après le patch 001 et validé localement par l’utilisateur ; tests Rust, Clippy et `verify.sh` confirmés verts pour le lot 001/001a.  
**Fichier :** `crates/nemo-ai/src/config.rs`

**Contenu :**
- extrait explicitement `max_output_tokens` / `legacy_max_output_tokens` des tables TOML de profils avant la désérialisation ;
- réinjecte la valeur dans le profil en mémoire pour conserver la lecture du format historique ;
- applique le même traitement à un registre historique racine et à un registre v1 déjà placé dans `ai/providers.toml` ;
- rejette les champs contradictoires, non entiers ou hors plage `u32` ;
- vérifie que le champ historique n’est pas recopié dans le nouveau fichier, puis que le profil, le modèle et la capacité par défaut sont conservés après réouverture.

[Patch 001a — correction de migration historique](sandbox:/mnt/data/nemo-ai-phase1-001a-legacy-token-migration.patch)

Vérification d’application effectuée dans l’environnement de préparation : `git apply --check`, application sur une copie du code après patch 001 et `git diff --check` réussis. La compilation, les tests Rust et Clippy ont ensuite été exécutés sur la machine du dépôt et confirmés verts par l’utilisateur.

### Patch 002 — Migration des defaults historiques `llm` vers `ai`

**Statut :** appliqué et validé localement par l’utilisateur ; tests et vérification demandés confirmés verts.
**Fichier :** `crates/nemo-config/src/lib.rs`

**Contenu :**
- lorsqu’un ancien `defaults.json` ne contient pas `ai`, construit le bloc `ai` à partir du bloc `llm` existant ;
- conserve les valeurs personnalisées de génération, URLs, runtime, tokenizer, accounting, estimation, contrat de modèle, budget et retries ;
- renomme uniquement `digest_budget` en `token_budget` dans le bloc migré ;
- n’écrase jamais un bloc `ai` explicite, même si `llm` contient des valeurs différentes ;
- étend les tests de compatibilité pour vérifier plusieurs personnalisations historiques et la priorité de `ai`.

Vérification statique complémentaire dans l’environnement de préparation : un fixture JSON modifié confirme la conservation des champs personnalisés et le renommage du budget. L’environnement ne dispose pas de `cargo` ni de `rustc` : la compilation Rust n’a pas été exécutée ici.

[Patch 002 — migration des defaults historiques](sandbox:/mnt/data/nemo-ai-phase1-002-legacy-defaults-migration.patch)


### Patch 003 — Durcissement des fichiers de configuration et tests P1.5/P1.7

**Statut :** appliqué et validé localement par l’utilisateur ; vérification des tests ciblés, Clippy et `verify.sh` confirmée verte.
**Fichier :** `crates/nemo-ai/src/config.rs`

**Contenu :**
- vérifie chaque composant du chemin parent et refuse les répertoires symboliques ou non réels, y compris lorsqu’un symlink est un parent intermédiaire ;
- ne crée les répertoires manquants qu’un par un après validation de leur parent ;
- borne aussi la lecture effective à `MAX_AI_CONFIG_BYTES + 1`, et pas uniquement la taille observée avant ouverture ;
- compare l’identité du fichier inspecté et du fichier ouvert sur Unix afin de détecter un remplacement par course avant ouverture ;
- publie via fichier temporaire `create_new`, permissions Unix demandées en `0600` (sans lecture groupe/autres), `sync_all`, renommage atomique et tentative best-effort de synchronisation du répertoire sur Unix ;
- ne supprime un fichier temporaire en erreur que si l’opération l’a effectivement créé (évite de supprimer un fichier préexistant en cas de collision) ;
- ajoute des tests pour configuration absente, taille dépassée, TOML invalide, registre historique invalide sans écrasement, chemin final non régulier, symlink de fichier et de parent, création/réécriture, absence de résidu temporaire et absence de permissions groupe/autres sur Unix.

**Tests à exécuter :**
```bash
cargo test -p nemo-ai config::tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

L’environnement de préparation ne dispose pas de `cargo` ni de `rustc` ; aucune compilation Rust n’a été exécutée ici. Le patch est prêt à être validé localement.


### Patch 004 — Autonomie de `nemo-ai` vis-à-vis de `nemo-core`

**Statut :** appliqué et validé localement par l’utilisateur ; tests ciblés, Clippy, `cargo tree` et `verify.sh` confirmés verts.

**Fichiers :**
- `crates/nemo-ai/Cargo.toml` et entrée `nemo-ai` de `Cargo.lock` ;
- `crates/nemo-ai/src/errors.rs` (nouveau) ;
- `crates/nemo-ai/src/security.rs` (nouveau) ;
- `crates/nemo-ai/src/{lib,engine,execution,operations,checkpoints,usage}.rs` ;
- `crates/nemo-app/src/error.rs` ;
- `crates/nemo-ai/README.md`.

**Contenu :**
- retire la dépendance directe de `nemo-ai` à `nemo-core` ;
- remplace les retours des magasins d'opérations, de checkpoints et d'usage par `AiStorageError` (`NotFound`, `Conflict`, `Persistence`) ;
- remplace `AiError::Core` par `AiError::Storage` ;
- maintient le contrat applicatif historique en traduisant `AiStorageError` vers `CoreError` uniquement dans `nemo-app` ;
- déplace la redaction utilisée par les messages et événements IA dans `nemo-ai`, avec les tests de protection des valeurs sensibles, des Bearer, des en-têtes, du JSON, de l'Unicode et des champs voisins ;
- actualise la documentation et l'entrée Cargo.lock.

**Contrôles de préparation :** parsing TOML des manifests et de `Cargo.lock`, vérification statique de l'absence de `CoreError`/`nemo_core` dans les sources Rust de `nemo-ai`, absence de dépendance `nemo-core` dans les manifests de `nemo-config` et `nemo-vault`, `git apply --check` et application réelle après le lot 003. Validation de compilation, graphe Cargo, tests et `verify.sh` confirmée verte par l’utilisateur.

**Validation demandée :**
```bash
cargo check -p nemo-ai
cargo test -p nemo-ai
cargo test -p nemo-app ai_operations
cargo test -p nemo-app error::tests
cargo clippy -p nemo-ai --all-targets -- -D warnings
cargo clippy -p nemo-app --all-targets -- -D warnings
cargo tree -p nemo-ai
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 005 — Garde-fou d’autonomie architecturale

**Statut :** appliqué et validé localement par l’utilisateur ; script, graphe Cargo, compilation ciblée et vérification globale confirmés verts.

**Fichiers :**
- `scripts/check-nemo-ai-architecture.sh` (nouveau, exécutable) ;
- `scripts/verify.sh` ;
- `crates/nemo-ai/README.md`.

**Contenu :**
- parcourt les dépendances transitives avec `cargo tree --all-features --edges all --target all` ;
- n’autorise que `nemo-config` et `nemo-vault` parmi les dépendances internes Nemo (toute autre crate `nemo-*` est rejetée, y compris une future crate ajoutée au workspace) ;
- scanne les sources Rust de `nemo-ai` pour interdire les imports/références vers ces crates et `CoreError` ;
- compile uniquement `nemo-ai` avec tous ses targets et features via `cargo check --package nemo-ai --all-targets --all-features` ;
- expose la tâche `ai-architecture` et l’intègre à `verify.sh contracts`, donc aux groupes `quality`, `ci` et `all`.

**Validation à effectuer après application :**
```bash
./scripts/check-nemo-ai-architecture.sh
cargo check -p nemo-ai --all-targets --all-features
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh contracts
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 006 — Contrats providers, capacités et routage

**Statut :** patchs 006, 006a et 006b appliqués et entièrement validés localement par l’utilisateur. `adapters::tests` 21/21, `providers::tests` 12/12, `fallback::tests` 8/8, `cargo test -p nemo-ai` 123/123 ; Clippy strict, contrôle d’architecture, compilation isolée et `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` verts.

**Fichiers :**
- `crates/nemo-ai/src/adapters.rs` et `adapters/payload.rs` ;
- `crates/nemo-ai/src/adapters/tests.rs` (nouveau) ;
- `crates/nemo-ai/src/contracts.rs` ;
- `crates/nemo-ai/src/providers.rs` et `providers/registry.rs` ;
- `crates/nemo-ai/src/providers/tests.rs` (nouveau) ;
- `crates/nemo-ai/src/engine.rs` et `fallback.rs` ;
- `crates/nemo-ai/README.md`.

**Contenu :**
- corrige le payload Gemini `generateContent` : `generationConfig.responseMimeType = "application/json"` et `generationConfig.responseJsonSchema`, à la place de l’ancienne structure `responseFormat.text` ;
- ne normalise plus un JSON Schema pour l’adaptateur OpenAI-compatible, qui ne l’envoie pas au protocole : il transmet le schéma complet dans le prompt et conserve la validation locale comme autorité ;
- vérifie les defaults par capacité dans `resolve_for`, y compris lorsqu’un registre invalide est fourni directement en mémoire ;
- expose `fallback_chain_for` et ne construit que les routes qui déclarent la capacité demandée ;
- vérifie le `AiConfig` dans `AiEngine::with_credential_resolver` avant d’ouvrir le runtime et le catalogue d’usage ;
- inclut l’URL de base effective et le protocole dans la signature de routage pour invalider un checkpoint si un endpoint par défaut change ;
- ajoute des tests HTTP simulés pour les six protocoles, les en-têtes/credentials, les formats JSON, les erreurs HTTP, les redirections, les timeouts, les réponses non JSON, la troncature et la non-divulgation des corps d’erreur ;
- ajoute des tests de profils, de credentials, de defaults indépendants par capacité, de filtrage des fallbacks, de sérialisation et de validation des URLs ;
- documente les contrats de capacité par protocole et les limites de compatibilité modèle/serveur.

**Contrôles de préparation :** `git diff --check`, application du patch et correctifs sur copie, fixtures HTTP relues. Les tests, Clippy strict, compilation isolée, garde-fou d’architecture et `verify.sh` ont été exécutés avec succès sur le dépôt local de l’utilisateur. L’environnement de préparation ne dispose pas de `cargo` ni de `rustc`.

**Défaut découvert lors de la première compilation locale :** les tests du module `adapters/tests.rs` appellent `output_limit_finish_reason`, fonction visible depuis le module parent, mais ne l’importaient pas explicitement. Le correctif 006a ajoute uniquement `use super::response::output_limit_finish_reason;`. Il ne change ni le code de production, ni la visibilité de la fonction.

### Patch 006a — Import manquant dans les tests d’adaptateurs

**Statut :** appliqué et validé localement. `cargo test -p nemo-ai adapters::tests` : 21/21 ; `providers::tests` : 12/12 ; `fallback::tests` : 8/8 ; `cargo test -p nemo-ai` : 123/123. La compilation isolée, le contrôle d’architecture, Clippy strict et `verify.sh` sont désormais tous verts après le correctif 006b.

**Fichier :** `crates/nemo-ai/src/adapters/tests.rs`.

**Modification :** import explicite du helper `output_limit_finish_reason` utilisé par les sept assertions du test `output_limit_finish_reasons_are_detected_for_native_and_compatible_protocols`.

[Patch 006a — correction de l’import des tests](sandbox:/mnt/data/nemo-ai-phase1-006a-adapter-test-import.patch)

**Vérifications confirmées par l’utilisateur :**
```bash
cargo test -p nemo-ai adapters::tests
cargo test -p nemo-ai providers::tests
cargo test -p nemo-ai fallback::tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 006b — Correction Clippy du serveur HTTP de test

**Statut :** appliqué et validé localement par l’utilisateur ; Clippy strict et vérification globale confirmés verts.

**Fichier :** `crates/nemo-ai/src/adapters/tests.rs`.

**Défaut corrigé :** `clippy::manual_unwrap_or_default` sur la conversion du `Content-Length` optionnel. Le `match Some(length)/None => 0` est remplacé par `content_length.unwrap_or_default()`. Le type reste inféré comme `usize` à partir de `parse::<usize>()`. Aucun code de production, test ou comportement HTTP n’est changé.

[Patch 006b — correction Clippy du serveur de test](sandbox:/mnt/data/nemo-ai-phase1-006b-clippy-test-server.patch)

**Vérifications confirmées par l’utilisateur :**
```bash
cargo clippy -p nemo-ai --all-targets -- -D warnings
cargo test -p nemo-ai
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 007 — Capacités de sortie structurée par modèle/endpoint et empreintes cohérentes

**Statut :** généré ; `git apply --check`, application réelle sur une copie de l’état après 006b et `git diff --check` vérifiés. Compilation Rust, tests, Clippy et `verify.sh` à confirmer sur le dépôt local.

[Patch 007 — modes de sortie structurée et empreintes](sandbox:/mnt/data/nemo-ai-phase1-007-model-output-capabilities.patch)

**Fichiers (13) :**
- `crates/nemo-ai/src/providers/profile.rs`, `providers.rs`, `providers/registry.rs`, `providers/tests.rs` et `lib.rs` ;
- `crates/nemo-ai/src/adapters.rs`, `adapters/payload.rs` et `adapters/tests.rs` ;
- `crates/nemo-ai/src/fallback.rs`, `execution.rs`, `contracts.rs` et `config.rs` ;
- `crates/nemo-ai/README.md`.

**Contenu :**
- ajoute le contrat public `ProviderStructuredOutputMode` : `protocol_default`, `json_schema`, `json_object` ;
- ajoute `structured_output_mode` à chaque `ProviderProfile`, avec un défaut sérialisé rétrocompatible pour les anciens profils ; fait évoluer le schéma interne du registre de v2 à v3 et migre durablement v1/v2 à l'ouverture ;
- garde les modes historiques par protocole, tout en autorisant une déclaration explicite par modèle/endpoint ; les combinaisons non encodables par l’adaptateur (par exemple JSON Object pour Anthropic) sont rejetées avant réseau ;
- adapte les payloads Gemini, OpenAI, OpenAI-compatible, Ollama et llama.cpp au mode déclaré ; le mode JSON Object conserve le schéma dans le prompt, sans prétendre que le fournisseur garantit l’adhérence au schéma ;
- fait refléter le mode effectif dans `ProviderCapabilities`, vérifie qu'un adaptateur disponible annonce le même mode que son profil et inclut le mode dans la signature des routes fallback ;
- ajoute le mode de sortie effectif et l’URL effective au fingerprint de chaque requête, y compris lorsqu’un seul provider est utilisé. `protocol_default` et son mode explicite équivalent gardent la même empreinte ; un changement de mode ou d’endpoint invalide les checkpoints dépendants ;
- teste la migration durable d'un registre v2 vers v3, la compatibilité TOML des nouveaux profils, le mode JSON Object natif d'Ollama et les refus de modes non encodables ;
- documente l’absence de négociation commune des capacités propres à tous les modèles/serveurs : le mode est une déclaration explicite de configuration, jamais une détection distante simulée et jamais un downgrade automatique ;
- ajoute des tests sur les payloads par mode, la sérialisation rétrocompatible, les capacités exposées, les routes et les empreintes.

**Références protocolaires consultées :** OpenAI distingue JSON mode (JSON valide sans garantie de conformité au schéma) et Structured Outputs JSON Schema, avec compatibilité dépendant des modèles ; Anthropic documente `output_config.format` et la migration vers le champ stable ; Gemini documente `responseMimeType` pour les réponses JSON ; Ollama documente les sorties contraintes par un schéma ou par le mode `json`.

**Validation locale demandée :**
```bash
cargo test -p nemo-ai providers::tests
cargo test -p nemo-ai adapters::tests
cargo test -p nemo-ai fallback::tests
cargo test -p nemo-ai execution::output_escalation_tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

L’environnement de préparation ne dispose pas de `cargo` ni de `rustc` ; aucune compilation Rust n’a été exécutée ici.

### Patch 008 — Contrat métier sans budgets, subdivision progressive et conservation des troncatures

**Statut :** généré ; application vérifiée avec `git apply --check` et application réelle sur une copie propre construite à partir de l’archive puis des patchs 001 à 007. `git diff --check` passe. Aucune compilation Rust n’a été exécutée dans l’environnement de préparation (pas de `cargo`/`rustc`) ; validation locale à effectuer.

[Patch 008 — durcissement du moteur d’exécution](sandbox:/mnt/data/nemo-ai-phase1-008-execution-engine-hardening.patch)

**Fichiers (8) :**
- `crates/nemo-ai/src/execution.rs`, `lib.rs` ;
- `crates/nemo-ai/src/adapters.rs`, `adapters/response.rs`, `adapters/tests.rs` ;
- `crates/nemo-ai/src/contracts.rs` ;
- `crates/nemo-ai/README.md` et `docs/nemo-ai-engine.md`.

**Contenu :**
- retire `safe_input_tokens` de `AiOperationStrategy::split_oversized_item` : conformément au contrat de référence, la stratégie métier n’accède pas aux budgets techniques ; elle propose une subdivision sémantique et le moteur continue à mesurer les prompts ;
- vérifie les identifiants Map initiaux et issus des subdivisions : non vides, uniques à l’échelle de l’opération et sans collision avec une autre unité source ;
- impose au découpage de produire au moins deux enfants et une diminution stricte du contenu sérialisé (`payload` + `provenance`) pour chaque enfant, afin d’interdire les stratégies qui bouclent sans progrès ;
- refuse un `operation_type` ou un `semantic_version` vide ;
- ajoute la capacité métier demandée au fingerprint d’une requête et des tests montrant qu’un changement de capacité invalide les checkpoints, mais que les quotas RPM/TPM et les paramètres de retry n’invalident pas un résultat ;
- corrige le chemin de troncature : les adaptateurs ne lèvent plus une erreur avant de produire `StructuredResponse` ; ils conservent le texte partiel (ou vide), le corps HTTP brut, le `finish_reason` et les tokens rapportés ;
- autorise explicitement une sortie vide uniquement lorsqu’un finish reason reconnu indique une limite de sortie ; le moteur peut alors persister la tentative comme échec, compter les tokens et augmenter le budget avant de réessayer ;
- ajoute tests parseurs pour les six protocoles et un test moteur contrôlant la persistance du brut et l’accounting d’une réponse tronquée avant l’appel réussi suivant ;
- met à jour la documentation pour refléter la véritable frontière stratégie/moteur.

**Réserve non masquée :** `map_overlap_percent` est conservé pour compatibilité, mais son résultat n’est actuellement pas appliqué. Le transmettre sous forme de nombre de tokens à `AiOperationStrategy` violerait l’invariant architectural validé. Il reste à décider d’un mécanisme générique qui respecte la sémantique des unités ou de retirer proprement ce réglage s’il n’a pas de consommateur légitime.

**Contrôles statiques de préparation :** validation JSON du fixture Gemini tronqué, recherche des anciennes signatures `AiMapContext`/`map_items_with_context`, vérification de toutes les occurrences `parse_response` et `split_oversized_item`, `git diff --check`, puis `git apply --check` et application effective du patch sur l’état exact après 007. Les tests Rust et Clippy ne sont pas exécutables ici.

**Validation locale demandée :**
```bash
cargo test -p nemo-ai adapters::tests
cargo test -p nemo-ai execution::output_escalation_tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

### Patch 008a — Correction de l’identification de l’opération dans le test de troncature

**Statut :** correctif ciblé généré ; application à vérifier sur le dépôt local. Le patch 008 a introduit un test d’intégration qui cherchait à tort un enregistrement dont `operation_id` serait égal à l’identifiant du run fourni à `AiExecutionRequest`. Or `call_and_checkpoint()` crée une opération persistée avec son propre UUID et utilise l’identifiant de run comme `run_id`. Le comportement du moteur et le modèle de stockage sont cohérents ; c’est la sélection de l’enregistrement dans le nouveau test qui était erronée.

[Patch 008a — correction de la recherche par run_id](sandbox:/mnt/data/nemo-ai-phase1-008a-operation-run-lookup.patch)

**Fichier (1) :** `crates/nemo-ai/src/execution.rs`.

**Correction :** le test récupère désormais l’unique opération enfant liée au run via `record.run_id == Some(operation_id)`, puis vérifie son `operation_type` (`output_escalation_test:one_shot`) avant d’inspecter les deux tentatives, la réponse brute tronquée et les tokens rapportés. Aucun code de production n’est modifié ; aucun test n’est supprimé ou assoupli.

**Validation locale demandée :**
```bash
cargo test -p nemo-ai execution::output_escalation_tests::structured_truncation_persists_the_raw_response_and_reported_usage_before_retry
cargo test -p nemo-ai execution::output_escalation_tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```



### Patch 009 — Échecs d’exécution et reprise des checkpoints Map/Reduce

**Statut :** appliqué et validé localement par l’utilisateur ; les tests d’intégration Map/Reduce et `finalize`, les tests de la crate et la vérification générale sont verts.

[Patch 009 — échecs d’exécution et reprise](sandbox:/mnt/data/nemo-ai-phase1-009-execution-failure-resume.patch)

**Fichier (1) :** `crates/nemo-ai/src/execution.rs`.

**Contenu :**
- centralise l’événement terminal `OperationFailed` dans `AiExecutionEngine::execute`, pour couvrir également les erreurs de préparation, construction du provider géré, Map, Reduce, validation et finalisation ;
- supprime les émissions terminales locales redondantes, afin qu’un run en échec ne publie qu’un seul événement `operation_failed` ;
- n’inclut dans l’événement qu’un code d’échec stable (catégorie stockage, provider, configuration, stratégie ou réduction), jamais le message brut susceptible de contenir un secret ;
- ajoute un test d’intégration où le deuxième appel Map échoue sur erreur réseau : le premier checkpoint reste disponible et une nouvelle exécution avec le même `operation_id` le réutilise avant de terminer Map/Reduce ;
- ajoute un test d’intégration où `finalize` échoue après le succès One-Shot : une nouvelle exécution réutilise le checkpoint final et n’effectue aucun nouvel appel fournisseur ;
- vérifie le comportement des événements : un événement terminal d’échec exactement une fois sur erreur, puis `operation_completed` sur la reprise réussie.

**Limites non masquées :** ce patch ne réalise pas encore la récupération locale d’une réponse brute entre son écriture et le checkpoint (P5.3/P5.4). Il ne met pas en place l’annulation, donc `operation_interrupted` reste lié au futur contrat d’interruption (P6.9). Les trois scénarios de tests moteur initialement restants (JSON invalide, validation sémantique, panne Reduce après checkpoint) sont ajoutés dans le patch 010, encore en attente de validation locale. Une reprise par checkpoint suppose de réutiliser le même `operation_id` fourni par l’appelant.

**Validation locale demandée :**
```bash
cargo test -p nemo-ai execution::output_escalation_tests::resume_reuses_successful_map_checkpoints_after_a_later_map_failure
cargo test -p nemo-ai execution::output_escalation_tests::finalization_failure_emits_one_terminal_event_and_retry_reuses_the_provider_checkpoint
cargo test -p nemo-ai execution::output_escalation_tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 010 — Parsing JSON, validation sémantique et reprise après échec Reduce

**Statut :** généré ; `git apply --check` et application effective vérifiés sur une copie reconstruite du commit de travail contenant l’état validé après 009 ; `git diff --check` passe. Aucun compilateur Rust (`cargo`/`rustc`) n’est disponible dans l’environnement de préparation : les tests et Clippy restent à confirmer localement.

[Patch 010 — validation JSON et reprise Reduce](sandbox:/mnt/data/nemo-ai-phase1-010-json-validation-reduce-resume.patch)

**Fichier (1) :** `crates/nemo-ai/src/execution.rs` (tests d’intégration du moteur uniquement ; aucun code de production modifié).

**Contenu :**
- test d’une réponse fournisseur contenant du texte JSON invalide : vérifier que la réponse brute et l’évaluation sont persistées, que l’état final est `ValidationFailed`, que l’erreur structurée est `invalid_json`, qu’aucun résultat parsé/validé ni checkpoint n’est créé et qu’un seul événement terminal d’échec est émis ;
- test d’un rejet de validation sémantique : conserver le résultat parsé et l’erreur `semantic_validation`, ne pas créer de checkpoint, protéger les messages persistés contre la fuite d’une clé factice et vérifier qu’une nouvelle exécution avec le même `operation_id` déclenche un nouvel appel fournisseur au lieu de réutiliser le résultat rejeté ;
- test Map/Reduce avec douze unités Map indépendantes et deux groupes Reduce au premier niveau : le fournisseur échoue sur le deuxième groupe après que le premier a été checkpointé ; à la reprise avec le même `operation_id`, les douze checkpoints Map et le premier checkpoint Reduce doivent être réutilisés, seul le groupe échoué est rejoué, puis le niveau Reduce suivant termine l’opération ;
- vérification des comptes d’appels et des tailles de groupes Reduce (`8, 4, 4, 2`) pour démontrer que le premier groupe checkpointé n’a pas été recalculé.

**Validation locale demandée :**
```bash
cargo test -p nemo-ai execution::output_escalation_tests::invalid_json_is_persisted_as_a_validation_failure_without_a_checkpoint
cargo test -p nemo-ai execution::output_escalation_tests::semantic_validation_failure_is_preserved_and_retry_regenerates_without_reusing_invalid_result
cargo test -p nemo-ai execution::output_escalation_tests::reduce_failure_after_a_checkpoint_reuses_the_successful_group_on_resume
cargo test -p nemo-ai execution::output_escalation_tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

### Patch 011 — Planification One-Shot/Map-Reduce et application effective des budgets

**Statut :** patch 011 et correctif 011a appliqués localement. La compilation workspace, Clippy strict et le contrôle d’architecture passent. Les tests ciblés budgets, Map, étape, Reduce, troncature, reprises et fallback passent. `cargo test -p nemo-ai` rapporte 155/156 tests verts ; le test `one_shot_decision_requires_both_input_and_expected_output_budgets` échoue parce qu’il attend un Reduce alors que les deux unités sont légitimement regroupées en un seul lot Map. **Patch 011b** corrige uniquement cette assertion de test ; aucune logique de production n’est changée. La validation globale reste en attente.

**Fichiers (11) :**
- `crates/nemo-ai/src/execution.rs` ;
- `crates/nemo-ai/src/contracts.rs` ;
- `crates/nemo-ai/src/adapters.rs` ;
- `crates/nemo-ai/src/fallback.rs` ;
- `crates/nemo-ai/src/runtime.rs` ;
- `crates/nemo-ai/src/retry.rs` ;
- `crates/nemo-ai/src/providers/model.rs` ;
- `crates/nemo-ai/src/providers/profile.rs` ;
- `crates/nemo-ai/src/providers/tests.rs` ;
- `crates/nemo-ai/README.md` ;
- `docs/nemo-ai-engine.md`.

**Contenu :**
- ajoute `AiPromptTemplate.output_estimation_input`, facultatif et non transmis au provider, pour prévoir la taille de sortie à partir du contenu sémantique pertinent ; le prompt réel continue d’être mesuré intégralement et une valeur explicite vide retombe sur le prompt complet ;
- rend le choix One-Shot dépendant à la fois de l’entrée comptabilisée et d’une prévision de sortie issue de `single_shot_output_compression_divisor` et de l’incertitude configurée ;
- applique la prévision Map/Reduce à chaque prompt candidat, en plus de la mesure complète du prompt et des budgets de sortie par étape ;
- **corrige l’inertie de configuration des ratios** : `context_overhead_divisor`, les trois diviseurs d’entrée et les trois diviseurs de sortie influencent désormais réellement les budgets dérivés ; les pourcentages du contrat modèle et les diviseurs du profil constituent deux plafonds, le plus prudent étant retenu ; les fenêtres partagées soustraient les coûts de requête et la sortie réservée ;
- ajoute un test numérique déterministe sur les budgets d’entrée/sortie et le fan-in, ainsi que des tests d’intégration du choix One-Shot/Map-Reduce, du batching avec contexte sémantique, des groupes Reduce limités par la sortie attendue et des préconditions provider ;
- déclare le mode de sortie effectif exact dans `LlmProvider` par une méthode par défaut (compatibilité avec les implémentations personnalisées existantes), exposé par l’adaptateur direct et transmis par les wrappers runtime/retry ;
- le fallback expose le mode de sa route primaire pour le préflight initial ; ses routes secondaires sont vérifiées individuellement à la construction. Cela évite de confondre le booléen `json_schema` agrégé (`AND` de toutes les routes) avec le mode exact de la route primaire lorsqu’une chaîne est mixte ;
- retire `map_overlap_tokens` de `ProviderTokenBudgets` : l’overlap appartient aux données sémantiques `AiWorkItem` et au prompt `build_map`, pas à une duplication générique de tokens/unités par le moteur ; les champs historiques `map_overlap_percent`, `map_overlap_divisor` et `token_budget_ratios.output_escalation_multiplier` restent lisibles pour la coexistence, mais ne pilotent plus les mécanismes génériques ;
- documente la formule des budgets, les valeurs par défaut calculées pour un exemple de capacité, la séparation entre sémantique métier et budgets techniques, et la déterminisme attendue des builders/`map_items`.

**Validation locale demandée :**
```bash
cargo test -p nemo-ai providers::tests::token_budgets_apply_context_and_output_capacity_ratios
cargo test -p nemo-ai execution::execution_planning_tests
cargo test -p nemo-ai execution::map_packing_tests
cargo test -p nemo-ai execution::stage_budget_tests
cargo test -p nemo-ai execution::output_escalation_tests
cargo test -p nemo-ai fallback::tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 011a — Partage du collecteur d’événements entre modules de tests

**Statut :** correctif généré ; `git apply --check`, application effective et `git diff --check` vérifiés sur une copie reconstruite contenant le patch 011. Compilation Rust et tests à confirmer localement (l’environnement de préparation ne dispose pas de `cargo` ni de `rustc`).

**Fichier (1) :** `crates/nemo-ai/src/execution.rs` (code de test uniquement).

**Cause :** deux tests ajoutés dans `execution_planning_tests` utilisent `CollectingEventSink`, mais ce type était défini à l’intérieur du module frère `output_escalation_tests`. Les items privés d’un module frère ne sont pas accessibles depuis `execution_planning_tests`.

**Correction :** déplace le collecteur dans le module parent `execution.rs`, sous `#[cfg(test)]`. Les deux sous-modules de tests peuvent alors le voir via `use super::*`. La définition locale de `output_escalation_tests` est supprimée pour éviter le doublon. Aucun type de production ni aucune visibilité de production ne change.

**Validation demandée :**
```bash
cargo test -p nemo-ai execution::execution_planning_tests
cargo test -p nemo-ai providers::tests::token_budgets_apply_context_and_output_capacity_ratios
cargo test -p nemo-ai execution::map_packing_tests
cargo test -p nemo-ai execution::stage_budget_tests
cargo test -p nemo-ai execution::output_escalation_tests
cargo test -p nemo-ai fallback::tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 011b — Correction de l’attente du test de sélection One-Shot/Map-Reduce

**Statut :** correctif généré ; `git apply --check`, application réelle et `git diff --check` vérifiés sur une copie contenant 011 et 011a. Compilation Rust à confirmer localement.

**Fichier (1) :** `crates/nemo-ai/src/execution.rs` (module de tests uniquement).

**Cause :** `ModeSelectionStrategy::map_items` fournit deux petites unités. Le budget Map les regroupe correctement dans un seul lot. Le moteur produit donc un seul résultat Map (`map_units == 1`, `reduce_levels == 0`) et n’effectue pas de requête Reduce, qui serait inutile avec un seul enfant. Le test `one_shot_decision_requires_both_input_and_expected_output_budgets` vérifiait correctement le choix du chemin MapReduce, mais exigeait à tort une requête `reduce`.

**Correction :** remplacer l’attente d’un prompt `reduce` par les assertions explicites `map_units == 1`, `reduce_levels == 0` et absence de requête Reduce, tout en conservant la présence de Map et l’absence de One-Shot. Cela teste précisément la décision de basculer vers MapReduce quand le budget de sortie One-Shot ne suffit pas, sans imposer une réduction inutile. Aucun code de production n’est modifié.

**Validation demandée :**
```bash
cargo test -p nemo-ai execution::execution_planning_tests
cargo test -p nemo-ai
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 012 — Identité stable des appels et empreintes persistées

**Statut :** patch généré ; application effective et `git diff --check` vérifiés sur une copie reconstruite après les patchs 001 à 011b. Aucun `cargo`/`rustc` dans l’environnement de préparation : tests et Clippy à confirmer localement.

**Fichiers (4) :** `crates/nemo-ai/src/operations.rs`, `crates/nemo-ai/src/execution.rs`, `crates/nemo-ai/src/lib.rs`, `crates/nemo-app/src/ai_operations.rs` (mise à jour de l’attente de migration du manifeste v3 vers v4).

**Contenu :**
- ajoute le contrat `AiOperationIdentity` avec `run_id`, type métier, étape, unité, fingerprint d’entrée, version sémantique et fingerprint de requête ;
- calcule un identifiant de manifeste déterministe à partir de l’identité complète ; collision éventuelle vérifiée par comparaison de l’identité stockée ;
- publie le manifeste complet par staging et renommage atomique dans le Vault, au lieu de générer un nouvel UUID à chaque reprise ;
- fait utiliser cette identité par `call_and_checkpoint` ; un retry après un échec explicite poursuit le même manifeste avec une nouvelle tentative/évaluation ; un état actif ou `RetryPending` qui nécessite encore une récupération locale est refusé, pour éviter un appel fournisseur aveugle ;
- versionne le manifeste d’opération en v4 ; les manifestes v1/v2/v3 sont lus puis migrés sans identité d’exécution (`None`) ;
- teste la stabilité d’identité après réouverture, le changement de fingerprint qui produit une nouvelle identité, et la migration d’un manifeste v3.

**Validation locale demandée :**
```bash
cargo test -p nemo-ai operations::tests::execution_call_identity_is_stable_across_store_reopen_and_tracks_request_changes
cargo test -p nemo-ai operations::tests::schema_v3_operation_manifest_migrates_with_empty_execution_identity
cargo test -p nemo-ai execution::output_escalation_tests::semantic_validation_failure_is_preserved_and_retry_regenerates_without_reusing_invalid_result
cargo test -p nemo-ai
cargo test -p nemo-app ai_operations::tests::app_facade_reads_existing_schema_v3_operation_manifests
cargo clippy -p nemo-ai --all-targets -- -D warnings
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```


### Patch 012a — Correction Clippy du test de migration v3

**Statut :** correctif généré ; `git apply --check`, application effective puis application inverse vérifiés sur une copie reconstruite après les patchs 001 à 012. Compilation Rust non exécutée dans l’environnement de préparation ; la correction est directement fondée sur le diagnostic Clippy fourni par l’utilisateur.

**Fichier (1) :** `crates/nemo-ai/src/operations.rs` (test uniquement).

**Cause :** dans `schema_v3_operation_manifest_migrates_with_empty_execution_identity`, `AiOperationStore::open` est lié à `let mut store`, mais les méthodes `create`, `record_path` et `inspect` utilisées par le test ne nécessitent pas de référence mutable. Clippy strict bloque donc avec `unused_mut`.

**Correction :** retirer `mut` de cette seule liaison. Aucun code de production, aucune logique de migration et aucune assertion ne changent.

**Résultats locaux communiqués avant 012a :**
- `execution_call_identity_is_stable_across_store_reopen_and_tracks_request_changes` : passe ;
- `schema_v3_operation_manifest_migrates_with_empty_execution_identity` : passe ;
- `semantic_validation_failure_is_preserved_and_retry_regenerates_without_reusing_invalid_result` : passe ;
- `cargo test -p nemo-ai` : 158/158 ;
- test de compatibilité `nemo-app` pour les manifestes schema v3 : passe ;
- `check-nemo-ai-architecture.sh` : passe ;
- `cargo clippy -p nemo-ai --all-targets -- -D warnings` : échoue uniquement sur ce `unused_mut` ; `verify.sh` s’arrête sur le même diagnostic.

**Validation après application de 012a :**
```bash
cargo clippy -p nemo-ai --all-targets -- -D warnings
cargo test -p nemo-ai
cargo test -p nemo-app ai_operations::tests::app_facade_reads_existing_schema_v3_operation_manifests
./scripts/check-nemo-ai-architecture.sh
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```
