# Defaults CLI et contexte courant

Nemo distingue volontairement deux mécanismes indépendants.

## 1. Defaults : quel outil ou quelle configuration utiliser ?

Les defaults modifiables avec cette commande sont des choix de configuration utilisateur. Ils vivent hors du vault, dans `defaults.toml` sous le répertoire de configuration de Nemo. Les profils de fournisseurs sont décrits par `nemo-ai` dans `ai/providers.toml`. Aucun secret n'est écrit dans ces fichiers. Ils se superposent aux valeurs livrées dans `config/defaults.json`, documentées dans [Defaults applicatifs](./defaults-configuration.md) : ce dernier est chargé et validé une seule fois par `nemo-config`, tandis que `defaults.toml` contient les préférences locales.

Commandes :

```bash
nemo config defaults show
nemo config defaults set digest.provider claude-main
nemo config defaults set digest.detail_level detailed
nemo config defaults set digest.temperature 0.2
nemo config defaults set digest.timeout_seconds 120
nemo config defaults set question_generation.max_questions 50
nemo config defaults set quiz.count 5
nemo config defaults set quiz.repeat_after_days 0
nemo config asr show
nemo config asr engine set faster-whisper
nemo config asr model set-default small
nemo config asr transcribe-set set-default standard
nemo config defaults set extract.ocr true
nemo config defaults set extract.ocr_languages fra+eng
nemo config defaults set update.check false
nemo config defaults reset extract.ocr
nemo config defaults reset                 # efface tous les defaults
```

Clés actuellement appliquées :

| Clé | Effet |
|---|---|
| `vault.path` | Vault utilisé sans `--vault` ni `NEMO_VAULT` (chemin absolu ; enregistré par `nemo init` et `nemo setup`) |
| `digest.provider` | Référence d'un profil de `nemo config providers` |
| `digest.detail_level` | Détail pédagogique des nouveaux digests (`concise`, `standard`, `detailed`; défaut livré : `detailed`) |
| `digest.enrichment` | Active par défaut la passe d'enrichissement pédagogique hors sources (`true`/`false` ; défaut livré : `false`). Exemple : `nemo config defaults set digest.enrichment true`. `digest run --enrich`/`--no-enrich` l'emporte. L'enrichissement fait partie de l'empreinte des entrées : l'activer ou le désactiver produit un nouveau run au lieu de réutiliser le précédent |
| `digest.compaction` | Compaction des extraits à la préparation (`auto`, `normalisation`, `nettoyage`, `condensation` ; défaut : `auto`). `digest prepare --compaction` l'emporte. Voir [Compaction des sources](./source-compaction.md) |
| `compaction.provider` | Profil fournisseur de `nemo compact run`, sauf `--provider` |
| `compaction.nettoyage.provider` | Profil fournisseur du mode `nettoyage` ; l'emporte sur `compaction.provider` |
| `compaction.condensation.provider` | Profil fournisseur du mode `condensation` ; l'emporte sur `compaction.provider` |
| `digest.temperature` | Température LLM pour les digests (0 à 2, sinon profil fournisseur) |
| `digest.timeout_seconds` | Timeout HTTP du digest (1 à 600 secondes, sinon profil fournisseur) |
| `question_generation.max_questions` | Plafond de questions candidates par `nemo questions generate` (1 à 500 ; défaut livré : `50`) |
| `quiz.count` | Nombre de questions d'un nouveau quiz, sauf `--count` (1 à 100 ; défaut livré : `5`) |
| `quiz.repeat_after_days` | Délai anti-répétition d'un nouveau quiz, sauf `--repeat-after-days` (défaut livré : `0`) |
| `asr.default_engine` | Moteur ASR global (`faster-whisper`, `whisper.cpp` ou `remote`) ; se règle avec `nemo config asr engine set`, qui vérifie le Transcribe Set et le profil distant |
| `asr.default_model` | ID logique du catalogue de modèles ASR |
| `asr.default_transcribe_set` | Profil technique actif (décodage, threads et options moteur) ; se règle avec `nemo config asr transcribe-set set-default` |
| `asr.language` | Langue globale ASR (`auto` par défaut) |
| `asr.timeout_seconds` | Limite d'exécution du moteur (1 à 86400 secondes) |
| `asr.whisper_cpp_program` | Exécutable `whisper-cli` utilisé lorsque whisper.cpp est sélectionné |
| `asr.remote.provider` | Profil fournisseur de capacité `transcription` utilisé par le moteur `remote` ; sinon le défaut de la capacité |
| `asr.remote.segment_seconds` | Durée des morceaux envoyés par le moteur `remote` (60 à 1800 secondes, 420 par défaut) |
| `asr.legacy_model_reference` | Référence historique conservée par la migration ASR ; non modifiable et jamais chargée |
| `extract.ocr` | Active/désactive l'OCR par défaut de `extract` et `digest prepare` (défaut intégré : `false`) |
| `extract.ocr_languages` | Langues Tesseract (défaut intégré : `fra+eng`) |
| `update.check` | Active/désactive la vérification des nouvelles releases au démarrage (défaut : `true`) |
| `notifications.enabled` | Active/désactive les notifications (défaut : `true`) |
| `notifications.events` | Événements notifiés : `task_completed`, `task_failed`, `input_required`, séparés par des virgules (défaut : les trois) |
| `notifications.min_task_seconds` | Travail actif minimal avant de notifier la fin d'une commande (0 à 86400 ; défaut : `30`) |
| `notifications.input_wait_seconds` | Attente d'une réponse avant le rappel (0 à 3600 ; défaut : `20`) |
| `notifications.when_focus_unknown` | `notify` ou `skip` quand le terminal ne rapporte pas son focus (défaut : `notify`) |
| `notifications.backend` | `auto`, `terminal` ou `system` (défaut : `auto`) |
| `notifications.focus_detection` | Active le *focus reporting* du terminal pendant les opérations longues (défaut : `true`) |

Réactive-la avec `nemo config defaults set update.check true`. La commande
`nemo upgrade` force toujours une vérification en ligne et ignore ce réglage,
pour permettre une mise à jour manuelle même lorsque la vérification au
démarrage est désactivée.

Les valeurs initiales des clés ci-dessus sont embarquées dans la section
`user_defaults` de `config/defaults.json` et sont utilisées même lorsqu'aucun
`defaults.toml` utilisateur n'existe. Une valeur enregistrée avec
`nemo config defaults set` les remplace ; une option de commande comme
`--detail-level`, `--count` ou `--max-questions` a priorité sur le default utilisateur.
Le JSON central comporte aussi les autres réglages techniques et produit (audio,
transcription, LLM, PDF et CLI) ; ils ne sont pas nécessairement modifiables via
`nemo config defaults`.
`nemo config defaults show` affiche les valeurs effectives et
`nemo config defaults list` les clés acceptées avec leurs contraintes.

Les anciennes clés `digest.model` et `digest.max_output_tokens` sont conservées
pour compatibilité de lecture mais sont obsolètes et ignorées : le modèle et les
capacités de sortie proviennent du profil fournisseur.

Les anciennes préférences `transcription.*` de `defaults.toml` sont migrées une
seule fois vers le schéma ASR v2, à la première commande qui utilise la
transcription ou `nemo config defaults`. Les préférences ASR ne sont lues et
validées qu'à ce moment : une valeur invalide ne bloque pas les autres commandes. La migration conserve une sauvegarde
`defaults.toml.pre-asr-v2.bak`, déplace la langue et le timeout, et clone le
Transcribe Set actif lorsque l'ancien nombre de threads diffère de `standard`.
Un ancien ID de modèle reconnu est converti en ID logique. Un ancien chemin de
modèle arbitraire est conservé dans `asr.legacy_model_reference`, uniquement comme
référence inactive : Nemo ne le charge ni ne le télécharge. Choisis ensuite un
modèle du catalogue avec `nemo config asr model set-default`. Un ancien
`transcription.program` explicite est conservé comme `asr.whisper_cpp_program` et
sélectionne whisper.cpp, sauf si une préférence `asr.*` plus récente existe déjà.
Les modèles ne sont plus des dépendances génériques `nemo deps` : leur gestion
appartient exclusivement à `nemo config asr model`.

Résolution d'un choix de fournisseur de digest :

1. valeur explicitement donnée à la commande (`--provider`) ;
2. référence `digest.provider` dans les defaults ;
3. provider par défaut de la capacité `text_generation` (`nemo config providers use`) ;
4. s'il ne reste qu'un profil compatible, il est automatiquement retenu ;
5. s'il existe plusieurs profils sans choix par défaut, Nemo refuse de deviner et affiche les références possibles.

`digest.provider` ne concerne que le Digest. La génération de questions et les suggestions de topics suivent les étapes 1, 3, 4 et 5 sans consulter les préférences `digest.*`.

Les mêmes règles de priorité s'appliquent aux autres clés : argument explicite, default configuré, puis valeur intégrée sûre ou absence explicite de configuration. Les clés non encore raccordées à une fonctionnalité ne sont pas publiées dans la liste des clés prises en charge.

## 2. Contexte courant : sur quel objet académique travailler ?

Le contexte courant est un état de navigation propre à chaque vault, enregistré dans SQLite. Il contient l'année académique, le cours et la séance courants. Il ne choisit jamais un fournisseur, un modèle ou une option de traitement.

```bash
nemo context use <course-ref>
nemo context use <session-ref>
nemo context set --year <year-ref> --course <course-ref> --session <session-ref>
nemo context show
nemo context clear
```

`nemo year new` et `nemo year use` activent l'année choisie et effacent les niveaux cours/séance précédents. `nemo course new` et `nemo session new` sélectionnent l'objet créé. Les opérations réussies explicitement ciblées (`ingest add`, `doc add`, capture/récupération, `digest prepare/run`, `review <run-ref>`) sélectionnent leur séance ou cours cible ; une revue de run sélectionne la séance propriétaire du run. `doc link` ne change le contexte que lorsqu'une seule séance est ciblée ; un lot ne choisit pas arbitrairement. Une résolution implicite n'altère jamais le contexte. `nemo context clear` efface l'année, le cours et la séance actifs mais conserve l'historique des sélections récentes.

Une commande qui attend une séance résout sa cible selon cet ordre :

1. référence explicite de la commande ;
2. séance actuellement sélectionnée ;
3. si seul un cours est courant, séance unique non archivée de ce cours ;
4. à défaut, séance unique dans l'année active ou dans le vault ;
5. en cas d'absence ou d'ambiguïté, Nemo s'arrête et demande une référence explicite ou une sélection avec `nemo context use`.

Une résolution implicite n'altère pas le contexte. Cela évite qu'une commande de lecture ou de génération change silencieusement ce sur quoi l'utilisateur travaille.

## 3. Exemples de CLI sans références répétées

```bash
nemo year new 2026-2027
nemo course new "Apprentissage automatique"
nemo session new --date 2026-11-11 --title "Régression"
nemo ingest add ~/Cours/support.pdf --source professor_material
nemo digest prepare
nemo digest run
nemo review <run-ref>
```

Les références explicites restent toujours prioritaires et disponibles pour les scripts, les traitements ciblés ou les contextes ambigus. `nemo config defaults show` décrit les choix de configuration effectifs ; `nemo context show` décrit uniquement l'objet académique courant. Changer un default ne change jamais le contexte, et sélectionner un cours/séance ne modifie jamais les defaults.
