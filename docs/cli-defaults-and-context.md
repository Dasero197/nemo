# Defaults CLI et contexte courant

Nemo distingue volontairement deux mécanismes indépendants.

## 1. Defaults : quel outil ou quelle configuration utiliser ?

Les defaults modifiables avec cette commande sont des choix de configuration utilisateur. Ils vivent hors du vault, dans `defaults.toml` sous le répertoire de configuration de Nemo. Les profils de fournisseurs sont décrits par `nemo-ai` dans `ai/providers.toml`. Aucun secret n'est écrit dans ces fichiers. Ils se superposent aux valeurs livrées dans `config/defaults.json`, documentées dans [Defaults applicatifs](./defaults-configuration.md) : ce dernier est chargé et validé une seule fois par `nemo-config`, tandis que `defaults.toml` contient les préférences locales.

Commandes :

```bash
nemo config defaults show
nemo config defaults set digest.detail_level detailed
nemo config defaults set digest.temperature 0.2
nemo config defaults set digest.timeout_seconds 120
nemo config defaults set question_generation.max_questions 50
nemo config defaults set quiz.count 5
nemo config defaults set quiz.repeat_after_days 0
nemo config defaults set extract.ocr true
nemo config defaults set extract.ocr_languages fra+eng
nemo config defaults set update.check false
nemo config defaults reset extract.ocr
nemo config defaults reset                 # efface tous les defaults (copie gardée)
```

Le reset complet garde une copie de l'ancien fichier, `defaults.toml.<date>.bak`,
dont il affiche le chemin. Si `defaults.toml` est illisible (faute de syntaxe,
valeur refusée, format d'une version plus récente), une commande qui en a besoin
s'arrête sur un message d'une ligne qui nomme le fichier et la réparation ; elle
ne retombe jamais sur les valeurs livrées, qui pourraient désigner un autre
vault. `nemo doctor`, `nemo guide`, `nemo discover`, `nemo upgrade` et
`nemo config defaults list|reset` restent utilisables pour diagnostiquer et
réparer : `nemo doctor` signale le fichier dans un contrôle `user_defaults` et
mène les autres contrôles avec les valeurs livrées.

Clés actuellement appliquées :

| Clé | Effet |
|---|---|
| `vault.path` | Vault utilisé sans `--vault` ni `NEMO_VAULT` (chemin absolu ; enregistré par `nemo init` et `nemo setup`) |
| `digest.detail_level` | Détail pédagogique des nouveaux digests (`concise`, `standard`, `detailed`; défaut livré : `detailed`) |
| `digest.enrichment` | Active par défaut la passe d'enrichissement pédagogique hors sources (`true`/`false` ; défaut livré : `false`). Exemple : `nemo config defaults set digest.enrichment true`. `digest run --enrich`/`--no-enrich` l'emporte. L'enrichissement fait partie de l'empreinte des entrées : l'activer ou le désactiver produit un nouveau run au lieu de réutiliser le précédent |
| `digest.compaction` | Compaction des extraits à la préparation (`auto`, `normalisation`, `nettoyage`, `condensation` ; défaut : `auto`). `digest prepare --compaction` l'emporte. Voir [Compaction des sources](./source-compaction.md) |
| `transcript.hesitations` | Mots retirés d'une transcription quand ils sont isolés, à la préparation du Digest, à la compaction et à la suggestion de topics : liste de mots séparés par des virgules (lettres seulement ; trait d'union et apostrophe admis à l'intérieur ; 32 caractères et 64 mots au plus, enregistrés en minuscules et sans doublon ; liste vide : rien n'est retiré ; défaut livré : `euh,heu,hum,hmm,mmh,uh,erm`). `nemo config defaults add transcript.hesitations <mot>…` et `remove` ajoutent et retirent des mots, `reset` rétablit la liste livrée. Voir [Compaction des sources](./source-compaction.md) |
| `digest.temperature` | Température LLM pour les digests (0 à 2, sinon profil fournisseur) |
| `digest.timeout_seconds` | Timeout HTTP du digest (1 à 600 secondes, sinon profil fournisseur) |
| `question_generation.max_questions` | Plafond de questions candidates par `nemo questions generate` (1 à 500 ; défaut livré : `50`) |
| `quiz.count` | Nombre de questions d'un nouveau quiz, sauf `--count` (1 à 100 ; défaut livré : `5`) |
| `quiz.repeat_after_days` | Délai anti-répétition d'un nouveau quiz, sauf `--repeat-after-days` (0 à 365 ; défaut livré : `0`) |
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
| `onboarding.postpone_hours` | Heures avant que l'accueil soit reproposé après « Plus tard » (1 à 720 ; défaut livré : `24`) |
| `workload.warn_calls` | Appels IA à partir desquels un digest, une suggestion de topics ou une génération de questions est signalé volumineux (0 à 1000000 ; `0` désactive ; défaut livré : `40`) |
| `workload.confirm_calls` | Appels IA à partir desquels l'accord est demandé, ou `--yes` exigé hors terminal (0 à 1000000 ; `0` désactive ; défaut livré : `500`) |
| `workload.warn_amplification` | Jetons envoyés, en multiple de la taille des sources, à partir duquel le traitement est signalé volumineux (0 à 1000 ; `0` désactive ; défaut livré : `8`) |
| `workload.confirm_amplification` | Multiple à partir duquel l'accord est demandé (0 à 1000 ; `0` désactive ; défaut livré : `20`). Un seuil d'accord non nul ne peut pas être inférieur à son seuil d'avertissement : `config defaults set` refuse (sans rien enregistrer) un réglage qui rompt cette règle, il faut alors changer d'abord l'autre seuil de la paire |

`nemo config defaults list` affiche ces clés et leurs valeurs acceptées. Elles
sont déclarées une seule fois dans `nemo-config` (`KEY_SPECS`) : la validation
de `config defaults set`, celle du fichier au chargement et cette liste en
viennent.

Les préférences ASR (`asr.*`) sont stockées dans le même fichier mais ne se
règlent pas ici : `nemo config defaults set asr.…` est refusé et indique la
commande de `nemo config asr` à utiliser. Voir
[l'organisation de `nemo config asr`](./asr.md#organisation-de-nemo-config-asr).

Les profils fournisseurs ne sont pas non plus des defaults : chaque
fonctionnalité utilise le profil par défaut de la capacité qu'elle déclare
(`nemo config providers defaults`). Les anciennes clés `digest.provider`,
`compaction.provider`, `compaction.nettoyage.provider`,
`compaction.condensation.provider` et `asr.remote.provider` sont migrées puis
retirées à l'ouverture ; voir [Capacités et profil par défaut](./llm-providers.md#capacités-et-profil-par-défaut).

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
profil technique actif lorsque l'ancien nombre de threads diffère de `standard`.
Un ancien ID de modèle reconnu est converti en ID logique. Un ancien chemin de
modèle arbitraire est conservé dans `asr.legacy_model_reference`, uniquement comme
référence inactive : Nemo ne le charge ni ne le télécharge. Choisis ensuite un
modèle du catalogue avec `nemo config asr local set-model`. Un ancien
`transcription.program` explicite est conservé comme `asr.whisper_cpp_program` et
sélectionne whisper.cpp, sauf si une préférence `asr.*` plus récente existe déjà.
Les modèles ASR se téléchargent avec `nemo deps asr-models` ; le choix du modèle
par défaut appartient à `nemo config asr local set-model`.

Résolution du fournisseur d'une fonctionnalité IA (digest, questions, topics,
compaction, transcription distante) :

1. valeur explicitement donnée à la commande (`--provider`), qui doit déclarer la capacité demandée ;
2. profil par défaut de la capacité déclarée par la fonctionnalité (`nemo config providers defaults set <capacité> <profil>`) ;
3. s'il ne reste qu'un profil compatible, il est automatiquement retenu ;
4. s'il existe plusieurs profils sans choix par défaut, Nemo refuse de deviner et affiche les références possibles.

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

`nemo year new` et `nemo year use` activent l'année choisie et effacent les niveaux cours/séance précédents. `nemo course new` et `nemo session new` sélectionnent l'objet créé. `nemo context clear` efface l'année, le cours et la séance actifs mais conserve l'historique des sélections récentes.

**Le contexte suit la dernière commande terminée.** Toute commande qui se termine avec succès sur un objet académique désigné explicitement sélectionne cet objet à la fin de son exécution. Avec deux terminaux, c'est la commande qui finit en dernier qui fixe le contexte. L'objet désigné détermine la sélection :

| Désignation explicite | Sélection |
|---|---|
| Séance (`--session`, argument `[SESSION]`, `session show/rename`) | cette séance |
| Cours (`--course`, `course show/rename`, `session list --course`…) sans séance | ce cours ; la séance courante est gardée si elle appartient à ce cours |
| Ressource (`doc show/open`, `audio inspect/play/normalize`, `transcribe`, `transcript …`, `extract`) | la séance courante si la ressource y est liée, sinon son unique séance liée, sinon son cours |
| Run Digest (`digest resume`, `digest runs show`, `runs diff`, `questions generate --run`…) | la séance propriétaire du run |
| Job (`jobs show/retry`, `transcript recover`) | la séance ou la ressource ciblée par le job |

Quand une commande désigne une séance et un cours, la séance l'emporte. Une ressource liée à plusieurs séances ne fait pas choisir une séance au hasard : le cours est sélectionné, sauf si la séance courante est l'une d'elles. Certaines commandes sélectionnent leur cible d'après le résultat de l'opération : `ingest add`, `doc add`, la capture et sa récupération, `review <run-ref>` (séance du run) ; `doc link` ne change le contexte que lorsqu'une seule séance est ciblée. Une commande qui reçoit plusieurs références suit la règle des lots (section 4).

Quand une commande sans référence explicite trouve sa cible au-delà du contexte (la seule séance du cours courant, de l'année ou du vault ; le seul cours non archivé de l'année ou, s'il n'y en a aucun, son seul cours archivé, pour réviser avec `nemo quiz`), cette cible est sélectionnée après le succès. Elle est par construction à l'intérieur du contexte courant : la sélection ne fait que le préciser.

Archiver la séance courante fait remonter le contexte à son cours ; archiver le cours courant le fait remonter à son année. Archiver un autre objet ne change rien.

Ne changent jamais le contexte : un échec, l'emploi du contexte tel quel, les suppressions, abandons et annulations, les exports, imports, sauvegardes et la configuration.

**Ligne de contexte.** Toute commande qui s'appuie sur le contexte courant l'annonce au début de son exécution, sur la sortie d'erreur et avec des noms lisibles :

```text
Contexte  2026-2027 › Anglais › Séance du 2026-12-03
Contexte  2026-2027 › Anglais › Séance du 2026-12-03 (déduit : seule séance du cours courant)
```

L'annonce part des résolveurs de Nemo : chaque commande qui lit le contexte l'émet sans code particulier, une seule fois par commande. Une commande dont toutes les cibles sont explicites ne l'affiche pas. Quand le contexte change en fin de commande (cible explicite, cible déduite, archivage), Nemo affiche « Contexte mis à jour » avec le nouveau chemin. Ces lignes sont omises en `--json` et `--quiet`.

Une commande qui attend une séance résout sa cible selon cet ordre :

1. référence explicite de la commande ;
2. séance actuellement sélectionnée ;
3. si seul un cours est courant, séance unique non archivée de ce cours ;
4. à défaut, séance unique dans l'année active ou dans le vault ;
5. en cas d'absence ou d'ambiguïté, Nemo s'arrête et demande une référence explicite ou une sélection avec `nemo context use`.

Aux étapes 3 et 4, la séance trouvée est sélectionnée après le succès et la ligne de contexte indique qu'elle a été déduite : rien ne change à l'insu de l'utilisateur.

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

## 4. Plusieurs références en une commande

Les commandes qui agissent sur un objet désigné par référence acceptent aussi une liste et répètent l'opération sur chaque élément :

```bash
nemo doc link support.pdf exercices.pdf corrige.pdf --session <session-ref>
nemo doc unlink a.pdf b.pdf --session <session-ref>
nemo --yes doc remove a.pdf b.pdf
nemo transcribe cours-1.m4a cours-2.m4a
nemo transcript validate cours-1.m4a cours-2.m4a
```

Commandes concernées : `doc link`, `doc unlink`, `doc refresh`, `doc remove`, `ingest discard`, `year archive`, `course end`, `course reopen`, `course archive`, `session archive`, `session unarchive`, `audio inspect`, `audio normalize`, `transcribe`, `transcript validate`, `extract`, `topics accept`, `topics reject`, `questions archive`, `quiz abandon`, `jobs retry` et `jobs cancel`.

- Avec une seule référence, la commande se comporte et répond exactement comme avant.
- Les éléments sont traités dans l'ordre donné ; une référence répétée n'est traitée qu'une fois.
- Un élément en échec n'arrête pas les suivants. Un bilan termine la commande (« 2 sur 3 réussi(s) »), qui se termine en erreur si au moins un élément a échoué, en nommant ceux-ci.
- En `--json`, un seul document réunit le lot : `action`, `total`, `succeeded`, `failed` et `items`, un élément par référence avec son `status` (`succeeded` ou `failed`) et ses `results` ou son `error`.
- Une opération destructive ou qui rend des résultats inutilisables (`doc remove`, `doc refresh`, `ingest discard`, `questions archive`) demande une seule confirmation pour toute la liste ; `--yes` la passe.
- Les réglages de la commande valent pour chaque élément (`--session` de `doc link`, `--model` de `transcribe`…). Les options qui désignent un seul fichier (`extract --output`, `transcript validate --document`) n'acceptent qu'une référence.
- `transcribe` garde sa protection par élément : une ressource déjà transcrite n'est pas retranscrite sans `--recompute`.
- Le contexte suit la cible commune du lot : la même séance pour tous les éléments la sélectionne ; des séances différentes d'un même cours sélectionnent ce cours ; sinon le contexte ne change pas. Un lot en échec ne change pas le contexte.

`doc link` prend désormais les séances avec `--session` (répétable) : `nemo doc link <ressource>... [--session <séance>]...`. Sans `--session`, la séance active est utilisée.
