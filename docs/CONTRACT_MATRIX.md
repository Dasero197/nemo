# Matrice de conformité — patch initial

| Contrat | Implémentation dans le socle | État |
|---|---|---|
| Workspace multi-crates modulaire, sans microservices (§6.1) | Six crates fondation | Livré dans ce patch |
| Domaine indépendant de l'infrastructure (§6.1) | `nemo-domain` sans dépendance interne/infrastructure | Livré ; à préserver |
| UUIDv7 ou ULID (§4.2) | Newtypes UUIDv7 et références courtes | Livré |
| Vocabulaire année / cours / séance / ressource (§3) | Types distincts, `Material` indépendant | Types livrés ; import ressources reporté |
| Provenance et modalité séparées (§3) | `SourceKind` et `MediaKind` distincts | Livré au domaine |
| Sélection courante et références `last` / `@N` (§5.2) | Contexte et historique SQLite | Livré |
| `nemo init`, `doctor` (§4.1, §13) | CLI + layout + contrôles basiques | Première version livrée |
| SQLite, FK, migrations, FTS5 (§7.3, §8.6) | Migration initiale, WAL, diagnostics, table FTS5 | Socle livré ; indexation plus tard |
| Configuration et vault séparés (§9.1, §9.2) | TOML non secret, `.nemo/`, dossiers | Livré |
| Origines conservées et pas de pipelines destructifs (§1.2) | Aucun pipeline consommateur en Phase 0 ; copie atomique et empreinte disponibles | Garde-fous de fondation |
| Audio / ASR / débruitage (§5.4–5.5, §8.1–8.3) | Ports prévus dans `nemo-core` au fil des besoins | Reporté |
| Extraction PDF et OCR (§5.6, §8.4) | Aucun moteur prématuré | Reporté |
| Digest IA et revue (§5.7–5.8, §8.5) | Pas de digest factice ; provider à ajouter ensuite | Reporté |
| Quiz déterministe (§5.9, §10) | Schéma DB fondation, moteur pas encore exposé | Reporté |
| Web local / QR (§5.9, §8.7) | Pas de serveur en Phase 0 | Reporté |
| Backup / restore (§5.11, §12) | Schéma et emplacement réservés ; commande reportée | Reporté |
| Tests / CI (§14) | Scripts stricts, tests unitaires et workflow Actions | Livré comme infrastructure ; exécution cible attendue |

Cette matrice décrit le périmètre du patch, pas l'achèvement du produit NEMO v1.0. Les éléments reportés restent au backlog et doivent être livrés dans les incréments correspondants.
