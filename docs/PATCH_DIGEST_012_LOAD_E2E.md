# Patch Digest 012 — tests de charge et bout en bout

Ce patch ajoute trois scénarios automatisés déterministes au module de tests du digest applicatif.

## Scénarios couverts

1. **Sources mixtes** : un paquet préparé contenant des extraits PDF paginés, des extraits texte citables et des extraits de transcription approuvée horodatés traverse le pipeline Map-Reduce complet. Le digest final doit conserver les numéros de page, les citations texte et les intervalles temporels, et chaque élément reste `needs_review`.
2. **Charge de génération** : un document texte volumineux (environ 0,7 Mio de texte répétitif) produit au moins 50 unités Map, plusieurs niveaux Reduce et un checkpoint SHA-256 valide pour chaque unité Map réussie.
3. **Panne Map et reprise** : un fournisseur simulé échoue une seule fois sur la deuxième unité Map. La reprise doit réutiliser la première unité déjà validée, retenter la deuxième et terminer le digest sans réémettre la première unité.

Les fournisseurs de test sont locaux et déterministes. Aucun appel réseau, aucune clé API et aucun outil externe PDF/audio ne sont requis pour ces trois scénarios. Les pipelines d'extraction PDF et de transcription approuvée restent couverts par leurs tests de service dédiés ; le scénario de sources mixtes commence volontairement à la frontière du paquet préparé pour isoler le pipeline de génération.

## Commandes ciblées

```bash
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest_context_tests::digest_map_reduce_mixed_sources_preserve_pdf_text_and_transcript_evidence_end_to_end
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest_context_tests::digest_map_reduce_load_completes_many_units_with_all_checkpoints_verified
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest_context_tests::digest_map_reduce_resume_after_map_failure_reuses_completed_map_units
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest_context_tests::
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Le formatage Rust reste différé jusqu'à la campagne finale, conformément au flux de travail du dépôt.
