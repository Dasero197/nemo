# Documentation Nemo

## Utiliser Nemo

Le [guide de démarrage](./getting-started.md) suit le parcours type d'un
étudiant : installation → vault → année/cours/séance → import ou
enregistrement → transcription → digest → revue → topics/questions → quiz →
export PDF et sauvegarde. Les pages suivantes détaillent chaque étape.

- [Origine, statut et vision du projet](./project-vision.md)
- [Plan d'évolution](./evolution-plan.md)
- [Démarrage rapide et parcours type](./getting-started.md)
- [Référence des commandes CLI](./cli-reference.md)
- [Defaults et contexte CLI](./cli-defaults-and-context.md)
- [Transcription ASR : moteurs, modèles et profils](./asr.md)
- [Benchmarks ASR de référence](./asr-benchmarks.md)
- [Révisions de transcription](./transcription-revisions.md)
- [Qualité et résilience des transcriptions audio](./transcription-quality-pipeline.md)
- [Fournisseurs IA](./llm-providers.md)
- [Compaction des sources avant le Digest](./source-compaction.md)
- [Revue humaine interactive (`nemo iter`)](./review-iterations.md)
- [Taxonomie des topics](./topics.md)
- [Questions et quiz](./questions-and-quizzes.md)
- [Export PDF et personnalisation Typst](./pdf-export.md)
- [Import et export de contenus entre vaults](./import-export.md)

## Développer Nemo

- [Guide du développeur](./developer-guide.md)
- [Architecture](./architecture.md)
- [Moteur IA `nemo-ai` : exécution, checkpoints, reprise et usage](./nemo-ai-engine.md)
- [Valeurs par défaut de l'application](./defaults-configuration.md)
- [Dépendances et licences](./dependencies.md)
- [Budgets adaptatifs des digests](./digest-adaptive-budget.md)
- [Spécification d'implémentation](./specification/nemo-specification-implementation-v1.0.md)

## Tester et publier

- [Laboratoire Docker — build local sur Ubuntu, Fedora et Arch](./dependency-lab-local-build.md)
- [Validation de bout en bout](./e2e-validation.md)
- [Checklist de publication open source](./open-source-release-checklist.md)
- [Notes de publication 0.5.0](./releases/v0.5.0.md)
- [Notes de publication 0.4.0](./releases/v0.4.0.md)
- [Notes de publication 0.3.0](./releases/v0.3.0.md)
- [Notes de publication 0.2.2](./releases/v0.2.2.md)
- [Notes de publication 0.2.1](./releases/v0.2.1.md)
- [Notes de publication 0.2.0](./releases/v0.2.0.md)

Pour les contributions, la sécurité et la licence, voir aussi
[CONTRIBUTING.md](../CONTRIBUTING.md), [SECURITY.md](../SECURITY.md) et
[LICENSE](../LICENSE) à la racine du dépôt.
