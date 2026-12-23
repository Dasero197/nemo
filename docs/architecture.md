# Architecture du dépôt

## Dépendances entre crates

```text
nemo-cli ───────▶ nemo-app ───────▶ nemo-core ───────▶ nemo-domain
    │  │              │                   ▲                  ▲
    │  └──▶ nemo-deps │                   │                  │
    └──────┐          ├──▶ nemo-store ─────┘                  │
           ▼          ├──▶ nemo-vault ────────────────────────┤
      nemo-config ◀───┼──▶ nemo-media ─────┘                  │
           ▲          ├──▶ nemo-asr ───────┘                  │
           ├──────────┼──▶ nemo-ai / nemo-export / nemo-web   │
           └──────────┴──▶ nemo-docs / nemo-quiz              │
                      └──▶ nemo-search, nemo-shutdown, nemo-notify, nemo-package, nemo-redact, nemo-fs (aucune dépendance Nemo, hors `nemo-package` → `nemo-fs` et `nemo-redact` pour comparer un code de contrôle collé sans ses caractères invisibles ; `nemo-search` → `nemo-redact` pour la table unique des caractères invisibles ; `nemo-domain`, `nemo-store` et `nemo-app` s'appuient sur `nemo-search` pour comparer les noms sans casse, accents ni caractères invisibles, `nemo-ai` sur `nemo-redact` pour cette table)

nemo-cli ───────▶ nemo-onboarding (aucune dépendance Nemo)
```

Les crates se rangent en quatre niveaux. Une crate ne dépend jamais d'une crate d'un niveau
supérieur, et une primitive ne dépend d'aucune autre crate Nemo que des primitives. Au sein
d'un même niveau, une dépendance reste possible quand elle suit le sens des contrats
(`nemo-store` → `nemo-core`, `nemo-asr` → `nemo-ai` pour l'ASR distant, `nemo-web` →
`nemo-app`) ; Cargo interdit les cycles. `scripts/check-crate-levels.sh`, lancé par
`scripts/verify.sh`, vérifie ce graphe :

| Niveau | Crates | Rôle |
| --- | --- | --- |
| Primitives | `nemo-config`, `nemo-redact`, `nemo-search`, `nemo-shutdown`, `nemo-notify`, `nemo-package`, `nemo-vault`, `nemo-deps`, `nemo-fs` | Aucune connaissance du métier ; réutilisables telles quelles. |
| Modèle métier | `nemo-domain`, `nemo-quiz` | Entités, invariants et règles pures (sélection et correction des QCM), sans stockage ni IA. |
| Ports et moteurs | `nemo-core` (ports), `nemo-ai`, `nemo-media`, `nemo-asr`, `nemo-docs`, `nemo-export`, `nemo-store`, `nemo-onboarding` | Contrats et intégrations spécialisées. |
| Adaptateurs d'entrée | `nemo-app` (composition), `nemo-cli`, `nemo-web` | Cas d'usage, terminal, serveur local. |

`nemo-quiz` est au niveau du modèle métier : ses types (`QuizPlan`, `QuizSession`…) portent
leurs invariants et leur correction, et les ports de `nemo-core` les exposent comme ceux de
`nemo-domain`. `nemo-web` est un adaptateur d'entrée, comme `nemo-cli`.

- `nemo-config` : parsing, validation et cache process-wide des defaults embarqués/installés, et lecture en français des erreurs TOML (`describe_toml_error` : ligne, colonne, cause) que tous les lecteurs de fichiers TOML partagent ; aucune dépendance vers le domaine.
- `nemo-deps` : catalogue déclaratif des dépendances externes, vérifications, plateformes, sources d'installation et graphe des prérequis ; crate pur consommé par la CLI.
- `nemo-domain` : entités, identifiants et invariants. Il ne connaît ni SQLite, ni le système de fichiers, ni le terminal.
- `nemo-core` : ports de persistance et contrats qui utilisent les types du domaine.
- `nemo-store` : adaptateur SQLite qui implémente les ports de `nemo-core`.
- `nemo-vault` : création et accès sûr au stockage de fichiers, configuration non secrète et empreintes. Il ne s'appuie que sur les primitives `nemo-fs` et `nemo-config` (pour dire en français l'erreur de lecture d'un fichier TOML).
- `nemo-media` : adaptateur d'inspection et de normalisation audio via FFmpeg/FFprobe ; dépend du port `nemo-core`, jamais du domaine.
- `nemo-asr` : adaptateurs de transcription locale (worker `nemo-faster-whisper-worker` par défaut, `whisper-cli` en alternative) et catalogue des modèles ASR ; ils traduisent la sortie du moteur vers les types de `nemo-core`, sans binding FFI ni type Whisper au-delà du port.
- `nemo-quiz` : moteur métier pur de sélection, diversité et correction QCM ; il reçoit des candidats versionnés et des agrégats d’historique, sans dépendre du stockage ou de l’IA.
- `nemo-export` : sélection pédagogique, thèmes et rendu Typst/PDF.
- `nemo-web` : serveur local de quiz et réception temporaire de fichiers depuis un appareil.
- `nemo-ai` : moteur IA autonome — profils fournisseurs, adaptateurs, routage, quotas, retries, fallbacks, planification One-Shot/Map-Reduce, exécution, checkpoints, registre des opérations et usage. Il ne dépend, côté Nemo, que des primitives `nemo-config`, `nemo-fs`, `nemo-redact` et `nemo-vault` (vérifié par `scripts/check-nemo-ai-architecture.sh`).
- `nemo-search` : recherche locale tolérante (normalisation sans accents, préfixes, fautes légères, années abrégées), classement par proximité du contexte puis score, mélange équitable de plusieurs listes et pagination. Crate primitive, qui ne dépend que de la primitive `nemo-redact` : elle reçoit des candidats génériques et ne connaît aucune entité ; `nemo-app` construit les candidats (années, cours, séances, ressources, extraits FTS5).
- `nemo-shutdown` : arrêt propre. Il intercepte SIGINT, SIGTERM et SIGHUP (Ctrl+C sous Windows). Les gardes RAII `protect` (écriture sensible : l'arrêt attend) et `activity` (travail long annulable : confirmation de Ctrl+C) sont accessibles partout via un contrôleur global. Un jeton de demande d'arrêt, avec abonnements et future, permet de relier les annulations existantes. Deux fils : les signaux, qui forcent l'arrêt au second Ctrl+C, et un superviseur, qui confirme, attend puis quitte avec 130, 143 ou 129. L'affichage passe par le trait `ShutdownUi`, implémenté par `nemo-cli`. Crate primitive sans dépendance Nemo ; `nemo-app`, `nemo-web` et `nemo-cli` l'utilisent, pas `nemo-ai`.
- `nemo-notify` : notifications quand le terminal n'a pas le focus (fin ou échec d'une tâche longue, question en attente). Politique (`NotifyPolicy` : événements, durée minimale, focus inconnu, canal), détection du protocole du terminal (`OSC 9`, `OSC 777`, `OSC 99`), commande système en repli, suivi du focus par *focus reporting* (`CSI ? 1004 h`) et décompte du temps passé à répondre. Crate primitive sans aucune dépendance ; seul `nemo-cli` l'utilise et l'installe.
- `nemo-redact` : masquage des secrets (clés d'API, jetons Bearer, identifiants dans les URL, en-têtes et JSON) avant journalisation ou affichage. Crate primitive sans aucune dépendance, partagée par `nemo-core` (journaux) et `nemo-ai` (événements et erreurs fournisseur) : une seule règle de masquage. Elle porte aussi la table unique des caractères invisibles, que `nemo-search` réexporte.
- `nemo-fs` : primitives de fichiers partagées. `write_atomic` écrit un fichier temporaire unique dans le même dossier (droits `0600` en mode `Private` sous Unix), le synchronise sur disque puis le renomme sur la destination ; il refuse une destination symbolique ou qui n'est pas un fichier ordinaire, retire son fichier temporaire en cas d'échec et réessaie brièvement sous Windows quand un autre processus tient le fichier ouvert. `create_dir_all_private`, `create_dir_private`, `private_create_new` et `ensure_private_file` sont la politique de droits unique de Nemo sous Unix (dossiers `0700`, fichiers `0600`, posés à la création) pour le vault, ses dossiers d'état, de cache et de travail et les sauvegardes (les modèles et outils téléchargés ou dépaquetés gardent les droits de leur archive, dans des dossiers `0700`) ; les sorties dont l'utilisateur choisit le chemin (`.nemo-pack`, ZIP, dossier d'export, PDF, extraction) suivent la même règle : privées, sans suivre l'umask. `private_lock_file` ouvre un fichier de verrou privé, `private_tempdir` crée un dossier temporaire en 0700 (`tempfile` suit sinon l'umask pour les dossiers) et `io_cause` donne la cause d'une erreur d'entrée-sortie en français. `find_exposed` repère, pour `nemo doctor`, ce qu'un ancien vault laisse lisible par d'autres comptes (examen borné, vérification partielle signalée). Sous Windows les droits sont hérités du profil et rien n'est posé. `read_bounded` lit au plus une taille donnée, refuse un lien symbolique et rend `None` pour un fichier absent. `lock` pose un verrou consultatif exclusif ou partagé sur un fichier de verrou (`File::try_lock`, sans `unsafe`). `scratch` range le travail d'une exécution dans un dossier `<racine>/<uuid>/` dont le fichier `lock` reste verrouillé tant que l'exécution vit ; `sweep` retire les dossiers dont le verrou est libre (propriétaire mort) et `sweep_stale_files` les restes sans verrou d'anciennes versions, selon leur âge. `sqlite` traduit toute erreur SQLite en une phrase française qui nomme la cause et la commande qui la résout (`nemo-store` et `nemo-ai` l'emploient : aucun texte brut de SQLite n'atteint l'utilisateur). `rename_dir_no_replace` publie un dossier construit à côté. Crate primitive sans dépendance Nemo. Hors de cette crate, `scripts/check-atomic-writes.sh` refuse tout nouveau `fs::rename` ou `.persist(` qui n'est pas listé avec sa raison. `scripts/check-e2e-keyring-isolation.sh` (tâche `contracts` de `verify.sh`) vérifie que tout test e2e qui touche une clé du trousseau est réservé à Linux, où le bus D-Bus est coupé.
- `nemo-package` : format d'échange `.nemo-pack` (tar + zstd) : manifeste versionné, enregistrements génériques, blobs adressés par SHA-256, écriture atomique avec profils de compression, lecture défensive (chemins prévisibles, empreintes, limites) et extraction. Crate primitive dont les seules dépendances Nemo sont les primitives `nemo-fs` et `nemo-redact` ; `nemo-app` y traduit les lignes SQLite et les fichiers du vault (`service/exchange`), `nemo-store` applique un import en une transaction (`sqlite/exchange.rs`, migration 0013 : `imported_packages`, `import_entity_origins`).
- `nemo-onboarding` : parcours d'accueil, sans rien exécuter : pages du guide (`nemo guide`), étapes de la configuration guidée, état de reprise (contenu de `onboarding.toml` : reprise après Ctrl+C, « Plus tard », « Ne plus demander » ; `nemo-cli` lit et écrit le fichier, dans le dossier de configuration, avec `nemo-fs`, et pose un verrou consultatif sur `onboarding.lock` pendant l'accueil), règle de proposition au premier lancement et téléchargements retenus, en listes d'arguments ; `nemo-cli` écrit la commande finale pour chaque shell (PowerShell 5 n'a pas `&&`), avec son module de citation (`cli/shell.rs`). Aucune dépendance Nemo ; rangée parmi les moteurs car son contenu parle du métier. `nemo-cli` pose les questions et lance les commandes existantes : l'accueil n'enchaîne que des commandes utilisables à la main.
- `nemo-app` : orchestration des cas d'usage ; composition des adaptateurs ; stratégies métier exécutées par `nemo-ai`.
- `nemo-cli` : parsing, affichage et codes de sortie.

Le crate `nemo-app` connaît les adaptateurs à la frontière de composition, mais les opérations métier s'appuient sur les ports de `nemo-core`. Les crates `nemo-media`, `nemo-asr`, `nemo-docs`, `nemo-ai`, `nemo-export` et `nemo-web` portent les intégrations spécialisées livrées : capture/traitement audio, débruitage vocal facultatif (RNNoise par `arnndn`, DeepFilterNet3 par `deep-filter`), transcription locale, extraction/OCR, fournisseurs IA, export Typst/PDF et quiz web. Les intégrations non présentes restent hors du périmètre livré.

## Contrat unique de sortie CLI

Toutes les sorties du binaire `nemo` passent par `nemo-cli::cli::output`. Les commandes
construisent des `PresentationModel` (sections, tables, listes, paires clé/valeur et
badges) ou délèguent leurs messages courts à cette façade. Seuls `PrettyRenderer` et
`JsonRenderer` de `nemo-core` effectuent le rendu terminal/JSON. Les macros `nemo_print!`,
`nemo_println!`, `nemo_eprint!` et `nemo_eprintln!` sont des adaptateurs de sortie vers
cette façade ; les macros natives `print!`, `println!`, `eprint!` et `eprintln!` sont
interdites dans `nemo-cli` et contrôlées par `scripts/check-cli-renderer.sh`.

Le JSON CLI est une enveloppe `PresentationModel` unique (`title`, `badge`, `sections`,
et éventuellement `data`). Dans cette enveloppe, `data` est le contrat machine : ses champs ne changent pas sans mention dans le CHANGELOG. `title`, `badge` et `sections` décrivent l'affichage et peuvent changer d'une version à l'autre : un script ne doit pas s'y appuyer. Aucun renderer ou payload JSON historique n'est maintenu.
Les prompts et les commandes interactives utilisent la même façade de rendu avant la
lecture d'entrée. Les caractères de contrôle du curseur utilisés pour remplacer une ligne
de progression ne transportent aucun contenu métier.

Les événements `tracing` constituent un flux exclusivement technique, écrit dans les
fichiers journaux rotatifs : aucune couche `tracing` ne les imprime sur stdout ou stderr.
Par défaut, WARN/ERROR sont enregistrés ; `--info` active INFO et `--debug` active DEBUG
(les niveaux supérieurs restent inclus). Sans option CLI explicite, `RUST_LOG` permet un filtre technique avancé ; `--info` et `--debug` sont prioritaires.
Ces options n'influencent jamais le renderer ni les messages visibles par l'utilisateur.
`--quiet` est une politique du renderer, jamais une condition dans les commandes : il masque les événements explicitement classés comme progressions ou notifications routinières, mais conserve le contenu, les débuts/fins de tâche, les résultats, les demandes d'interaction, les avertissements et les erreurs. Les événements sont classés par leur nature de présentation, indépendamment de leur producteur ; un badge informatif sur un résultat ne transforme pas ce résultat en notification.
Un message destiné aux deux canaux doit être émis séparément comme événement `tracing`
et comme événement de présentation/progression ; aucun pont automatique ne mélange les flux.

Les interfaces CLI utilisent `nemo-app` pour les opérations académiques, les lectures enrichies et les ressources audio. Le contexte actif est distinct des defaults configurés : `nemo context set` modifie uniquement le contexte courant, tandis que `nemo config defaults` modifie les préférences persistées. `nemo discover` est généré depuis les définitions Clap réelles du binaire et ne maintient pas une liste manuelle de commande.

### Catalogue et diagnostic des dépendances externes

`nemo-deps` ne dépend que de ses contrats de sérialisation et d'erreur. Il déclare chaque dépendance externe avec sa fonctionnalité, son importance (`Required`, `Optional` ou `Conditional`), sa stratégie de vérification, ses arguments et ses candidats d'installation. Chaque candidat porte sa plateforme, sa capacité et ses prérequis ; le résolveur construit un plan ordonné et détecte les cycles.

`nemo-app::doctor` reste responsable des contrôles du vault et de la persistance (SQLite, intégrité, espace et permissions). À la frontière CLI, `nemo doctor` compose ces contrôles avec ceux construits depuis `RESOURCE_CATALOG`. Les contrôles de dépendances système sont exécutés même lorsqu'aucun vault n'est initialisé ; les contrôles `nemo-app` ne sont ajoutés que lorsqu'un vault existe et peut être ouvert. Un vault absent produit un statut informatif, tandis qu'un vault existant mais invalide produit une erreur sans interrompre les contrôles système. Les entrées `Required` et `Optional` forment les racines ; les entrées `Conditional` sont dérivées des prérequis du candidat retenu par la résolution courante. Cette composition maintient `nemo-app` indépendant des gestionnaires de paquets et évite un second catalogue dans le code de Doctor.

`nemo deps list` expose les informations du même catalogue. `nemo deps tools install` utilise les candidats résolus, affiche le plan avant confirmation et n'exécute pas une source `Guided`/`UserOnly` comme s'il s'agissait d'une installation automatique. Les détections spécifiques (compilateur, outils natifs, plusieurs exécutables Poppler et exécutable whisper.cpp) sont interprétées exhaustivement par `nemo-deps` (`detect.rs`) selon les variantes de `Probe`. Le worker faster-whisper est une ressource du catalogue (`nemo deps tools install`) : bundle de la dernière release de `nemo_faster_whisper_worker`, vérifié par le `SHA256SUMS.txt` de cette release, puis par son manifeste de capacités. Les modèles restent gérés par `nemo-asr` (`nemo deps asr-models`, modèle par défaut choisi avec `nemo config asr local set-model`), y compris le modèle Silero VAD partagé par les modèles whisper.cpp, téléchargés depuis des révisions épinglées et vérifiés par empreintes, hors du catalogue `nemo-deps`.

#### Exception pour les modèles

Les exécutables sont des dépendances système du catalogue. Les modèles, poids et fichiers de données appartiennent au crate du moteur qui les consomme (`nemo-asr` pour l'ASR et le VAD, `nemo-media` pour les modèles RNNoise) et sont épinglés par révision, taille et SHA-256. Le catalogue `nemo-deps`, crate de niveau bas, ne connaît donc aucun vocabulaire de modèle propre à un moteur. Leur provenance et leur licence sont décrites dans `docs/dependencies.md`.

## Pipeline audio et transcription résiliente

Le profil ASR durable est porté par le cours. Lorsqu'une ressource audio est
traitée, `nemo-app` résout toujours le cours propriétaire via `material.course_id`,
indépendamment du contexte actif. La langue effective est unique : défaut Nemo,
puis profil du cours, puis option de l'exécution. Le prompt initial et le lexique
sont complétés par défaut et peuvent être remplacés individuellement.

L'ingestion peut enregistrer dans les métadonnées la durée d'un préambule de bruit
présent au début du fichier. Ce préambule reste intégralement dans l'original et
la dérivation normalisée ; FFmpeg apprend son profil de bruit au début du flux puis
traite l'audio complet, sans découpe temporelle. Les profils `minimal`, `speech`
et `lecture-room` produisent chacun une dérivation indépendante depuis l'original.

Le parseur ASR conserve les segments valides et place les anomalies locales
(horodatage absent, durée nulle ou négative, ordre invalide, texte absent ou
malformé, caractères de contrôle, langue détectée invalide) dans les diagnostics.
Les textes de segments mis en quarantaine restent consultables et récupérables
manuellement. La sortie adoptée est bornée à 250 000 segments ; les segments
supplémentaires sont signalés.

Après cette analyse, `nemo-app` applique le nettoyage déterministe et versionné
de `nemo-asr` (`transcript_cleanup`) : les copies consécutives d'un segment sont
retirées (la première reste) ; une séquence répétée en boucle dans un segment
est ramenée à une occurrence ; les défauts probables (écho du prompt réellement
soumis, écriture étrangère à la langue) quittent le transcript mais attendent
une décision. Aucun détecteur ne repose sur une liste de mots. Au-delà de 20 %
de la parole transcrite, ou si la langue paraît mal détectée, rien n'est retiré
pour ces défauts probables et un diagnostic global le signale. Tout texte
retiré reste en quarantaine ; le JSON brut reste immuable. La politique et ses
seuils sont consignés dans le run, le bilan dans le transcript.

`nemo transcript recover` peut créer un nouveau run de récupération à partir
d'une sortie brute vérifiable, sans relancer Whisper. L'éditeur accepte la
correction du texte, des horodatages, des intervenants et de la confiance, ainsi
que l'ajout, la suppression, la fusion, la division et le réordonnancement des
segments. Les validations canoniques sont centralisées dans `TranscriptionOutput` :
intervalles strictement positifs, débuts chronologiques, texte non vide, absence
de caractères de contrôle non blancs dans le texte et de tout caractère de
contrôle dans le libellé d'intervenant, et confiance finie dans `[0, 1]`. Les
chevauchements restent possibles. Lorsque la durée de l'audio est connue, aucun
segment ne peut la dépasser. Une liste vide peut être approuvée.

Chaque validation écrit une révision immuable, vérifie le brouillon courant,
verrouille le run contre les éditeurs concurrents et remplace le document FTS
par le contenu de la dernière révision approuvée. Avant une première révision,
la sortie ASR peut rester indexée avec son état de revue ; après approbation,
l'entrée FTS du run reflète la version humaine. Les lectures des JSON bruts,
transcripts et révisions sont limitées à 64 Mio ; les documents renvoyés par
l'éditeur sont également bornés et les champs de segment inconnus sont refusés.
La préparation Digest conserve une limite plus stricte de 32 Mio pour le
transcript source inclus dans son paquet de contexte.
Le JSON brut et les anciennes révisions restent conservés. Ces chemins
n'impliquent aucun service distant.

## Contrats applicatifs

Les cas d'usage reçoivent des entrées typées et retournent des résultats
`nemo_core::ApplicationResult<T>`. Les contrats couvrent les parcours
académiques, documents, recherche, audio/transcription, jobs, opérations IA,
Digest, Topics, Questions, Quiz, revue, export et diagnostic. Les entrées
sérialisables sont strictes et utilisent des énumérations pour les décisions
métier.

`nemo_app::run_with_events` adapte les callbacks `ExecutionProgress` vers un flux
`OperationEvent` indépendant du terminal. Les erreurs internes `AppError` peuvent être
converties en `ApplicationFailure` avec un code stable et un message générique ; les
messages détaillés restent disponibles à l'adaptateur natif et ne sont pas recopiés dans
les événements destinés aux interfaces. Les réponses d'interaction sont désérialisables
et `InteractionRequest::accepts_action` vérifie l'identifiant, le type et les choix permis.

## Opérations applicatives

- `nemo-core::application` porte les résultats applicatifs structurés, suggestions de commandes, événements d'opération et actions utilisateur typées.
- Toute opération IA s'exécute par `nemo_ai::AiRoute::execute` avec une stratégie métier (`DigestStrategy`, `SourceQuestionsStrategy`, `EnrichmentStrategy`, `QuestionDraftsStrategy`, `TopicSuggestionsStrategy`). Le moteur conserve le registre des opérations (`ai/runs`), les checkpoints validés (`ai/checkpoints`) et les appels fournisseur (`operations/<call-id>/`) ; `nemo-app` ne garde plus de registre d'opérations parallèle.
- `nemo ai list|show` lisent ce registre et ces checkpoints ; `nemo ai usage` lit la base d'usage de `nemo-ai`. Il n'existe pas de commande de relance générique : une opération se reprend en relançant sa commande métier (`digest run`, `digest resume`, `questions generate`, `topics suggest`). `scripts/check-nemo-ai-architecture.sh` refuse, hors de `nemo-ai`, tout appel `.generate_structured(` direct et tout usage de `AiOperationStore` dans le code de production.
- `nemo-app::resource_lifecycle` fournit une détection déterministe des doublons exacts normalisés et des similarités par jetons. Elle signale les ressemblances sans supprimer les formulations existantes.
- La suite de tests CLI est isolée dans `crates/nemo-cli/src/tests.rs` et la découverte dans `crates/nemo-cli/src/discovery.rs`. Les suites volumineuses de `nemo-app` sont isolées des implémentations dans `src/service/tests.rs` et `src/service/digest_context_tests.rs` (scindé par thème dans `src/service/digest_context_tests/`).


## Cycle de vie des opérations IA

Chaque opération métier (types `digest`, `digest_source_questions`,
`digest_enrichment`, `question_drafts`, `topic_suggestions`) est décrite par une
stratégie de `nemo-app` (`crates/nemo-app/src/service/*_strategy.rs`) : prompts,
unités de travail, validation des preuves et assemblage. Le moteur
`AiExecutionEngine` de `nemo-ai` décide du reste — One-Shot ou Map/Reduce,
regroupement ou subdivision des unités selon le budget réel, quotas, retries et
fallbacks. Les prompts, schémas JSON et validateurs de réponse vivent dans
`nemo-app/src/ai_contracts/`.

La persistance du moteur comporte trois niveaux dans le vault :

- `ai/runs/<operation-id>/` : manifeste de l'opération complète (`run.json` :
  type, version sémantique, empreinte des entrées et de la route, état, rapport)
  et `result.json` final. Un verrou exclusif empêche deux processus d'exécuter
  et de facturer la même opération ;
- `ai/checkpoints/<operation-id>/` : unités validées, réutilisées lors d'une
  reprise ;
- `operations/<call-id>/attempt-<n>/` : chaque appel fournisseur, avec requête
  structurée (sans secret de transport), réponse brute et artefacts
  intermédiaires immuables.

L'usage est enregistré hors vault, dans `ai/usage.sqlite3` du répertoire de
données utilisateur (`nemo ai usage` agrège donc tous les vaults), et l'état
des quotas/cooldowns dans `ai/runtime.sqlite3`.

Règle de relance : une opération relancée sur des entrées identiques renvoie
le résultat existant — rien n'est recalculé ni repersisté ; une opération
incomplète (échec, interruption) reprend depuis ses checkpoints et ne rejoue
que les unités non validées ; `--recompute` (`digest run`,
`questions generate`, `topics suggest`) force une nouvelle opération sans
réutiliser checkpoints ni résultat. Pour les topics, une proposition recalculée
de même cible remplace la suggestion encore en attente. `digest run` applique
en plus un préflight sur les runs Digest de la séance (`--resume`, `--abandon`).
Le détail des contrats est dans [Moteur IA `nemo-ai`](./nemo-ai-engine.md).

## Organisation interne de `nemo-app`

Les opérations de `NemoApp` sont réparties par responsabilité dans `crates/nemo-app/src/service/` :
- `lifecycle` : ouverture/initialisation du vault et cycle de vie du stockage ;
- `academic`, `sessions`, `topics`, `questions`, `quiz` : cas d'utilisation académiques ;
- `ingest`, `materials`, `pdf_extraction`, `audio_capture`, `audio`, `audio_recovery`, `processing` : ingestion et traitements locaux (`materials` gère la consultation des ressources, `pdf_extraction` l'extraction PDF ; l'indexation plein texte est dans `search`) ;
- `digest_context`, `digest_preflight`, `digest_run`, `digest_generation`, `digest_resume`, `digest_review` : étapes du cycle de vie Digest (préparation du paquet, décision de reprise/réutilisation, génération, reprise, revue) ;
- `digest_input`, `digest_sources`, `pdf_extraction_reuse`, `digest_packet_store`, `digest_review_store`, `digest_run_location`, `digest_artifact_io`, `approved_transcript` : entrée métier, collecte des sources, stockage des paquets, instantanés de revue, localisation des runs, écriture atomique des artefacts et transcription approuvée ;
- `ai_engine_call` : appel du moteur `nemo-ai` et relais de la progression, partagé par le Digest, la compaction, l'enrichissement et les questions ;
- `digest_source_questions`, `digest_enrichment` : persistance des questions sources et intégration de l'enrichissement explicite ;
- `digest_prompt`, `digest_review_support`, `digest_storage` : helpers spécialisés du pipeline Digest ;
- `digest_strategy`, `source_questions_strategy`, `enrichment_strategy`, `question_drafts_strategy`, `topic_suggestions_strategy` : stratégies métier exécutées par `nemo-ai` ;
- `ai` : consultation des opérations du moteur `nemo-ai` (registre et checkpoints) ;
- `diagnostics`, `diagnostic_helpers`, `resolvers`, `resource_helpers`, `transcription_revision` : diagnostics, résolution des références, chemins de ressources et révisions de transcription.

Hors de `service/`, `digest/` ne contient plus que les fondations déterministes du Digest (niveau de détail et segmentation sémantique des extraits) ; la planification et l'exécution appartiennent à `nemo-ai`.

`service/mod.rs` conserve la composition de `NemoApp` et les fonctions transversales ; les types de résultats sont répartis par domaine (`audio_types`, `transcription_types`, `digest_types`, `question_types`, `topic_types`, `workspace_types`, `ingest_types`) et réexportés par `pub use`, et `fs_guard` porte les lectures de fichiers bornées. L'échange de vaults (`exchange/`) sépare les règles portables communes (`portable`) et le plan d'import (`plan/` : `validate`, `destination`, `rewrite`, `materials`, `files`). Les sous-modules étendent le même type `NemoApp` ; cette séparation est organisationnelle et ne doit pas créer de chemins métier concurrents. Les méthodes publiques restent accessibles par l'API `nemo_app` existante.

Le sous-système de sauvegarde suit la même règle : `backup.rs` conserve la façade et les contrats ; `backup/create.rs`, `listing.rs` et `restore.rs` orchestrent les parcours, tandis que `database.rs`, `filesystem.rs` et `manifest.rs` isolent respectivement les contrôles SQLite, les opérations de fichiers et le format du manifeste. Les tests dédiés résident dans `backup/tests.rs`.

La séparation des sous-modules vise à rendre les changements localisés et révisables.
Les types partagés restent près de leur composition ; leur extraction doit suivre
les dépendances réelles et être accompagnée de tests.

## Organisation interne de la CLI

`crates/nemo-cli/src/cli/` sépare les définitions Clap, le routage et les traitements de présentation :
- `commands.rs` conserve `Cli`, la commande racine et la façade de réexportation ; `commands/` répartit les sous-commandes et arguments par domaine (`academic`, `resources`, `audio`, `digest`, `topics`, `questions`, `quiz`, `iteration`, `transcript`, `pdf`, `configuration` et `system`) ;
- `dispatch.rs` conserve l'initialisation, les commandes transversales et le routage ; `dispatch/` contient les dispatchers par domaine ;
- `configuration.rs` est la façade des opérations de configuration ; `configuration/` isole defaults, chemins, ASR, thèmes PDF, profils/providers, commandes provider et setup ;
- `handlers/` contient les traitements de présentation ou d'interaction spécialisés ; `output.rs` est l'unique façade de rendu ; `interactions.rs`, `support.rs` (avec `support/{emit,ai_route,progress}.rs`) et `logging.rs` portent les mécanismes transversaux correspondants.

Les définitions Clap restent la source de vérité de `nemo discover`. La référence CLI documente ces définitions mais ne remplace pas le parsing réel du binaire. Une commande nouvelle doit préserver les réexportations attendues par les dispatchers et les tests.

## Contrats IA et types Digest

Toute communication avec un modèle passe par `nemo-ai` (fournisseurs, routage, quotas, retries, usage, checkpoints). Les éléments propres aux fonctionnalités vivent hors de `nemo-ai` :

- les types de contenu Digest (`DigestItem`, `DigestDraft`, preuves de provenance, versions de schéma) et leur validation métier vivent dans `nemo_domain::digest`, partagés par `nemo-app`, `nemo-export` et `nemo-cli` ; ils ne connaissent ni fournisseur ni enveloppe de résultat modèle ;
- les prompts, schémas JSON et validateurs de réponse de Digest, Questions, Topics, enrichissement et questions sources vivent dans `nemo-app/src/ai_contracts/` ;
- les préférences utilisateur `nemo config defaults` (`DefaultsRegistry`) vivent dans `nemo-config`.

L'ancienne crate `nemo-llm` a été supprimée. Hors de `nemo-ai`, aucune crate ne construit d'adaptateur, de route ni de runtime fournisseur : l'application reçoit une route `nemo-ai` et refuse tout fournisseur qui n'en est pas une (quotas, retries et fallbacks seraient contournés). `scripts/check-nemo-ai-architecture.sh` le vérifie.

## Organisation interne de `nemo-export` et `nemo-web`

`nemo-export` sépare le catalogue (`catalog.rs`), les règles de sélection (`selection.rs`), le document normalisé (`document.rs`), les erreurs (`error.rs`), le thème (`theme.rs`) et le rendu Typst (`typst.rs`). `lib.rs` reste la façade de l'API d'export.

`nemo-web` sépare le serveur de quiz (`quiz.rs`), le transfert de fichiers (`upload.rs`) et les composants HTTP/réseau partagés (`shared.rs`). `lib.rs` conserve les points d'entrée publics. Les spans des handlers et du serveur restent vérifiés par `scripts/check-observability.sh`.

## Modèle métier et ingestion

- `AcademicYear` : période, libellé, fuseau et activation explicite.
- `Course` : matière durable dans une année ; le mot « cours » n'est jamais utilisé pour une occurrence.
- `Session` : occurrence datée d'un cours.
- `Material` : ressource indépendante des séances, caractérisée par une provenance (`source_kind`) et une modalité (`media_kind`) distinctes. Les ressources conservent leur SHA-256, leur taille et leurs liens many-to-many avec les séances.
- IDs UUIDv7 : générés à la création ; les préfixes courts sont des références de confort, pas des clés principales.

## SQLite

Les migrations fondatrices et incrémentales couvrent les années, cours, séances, ressources, associations, jobs/runs, blocs extraits, thèmes, digests, preuves, questions, quiz et historique. Le moteur pur `nemo-quiz` reste indépendant de SQLite. Le port `QuizRepository` de `nemo-core` est implémenté par `nemo-store` : plans immuables, sessions, réponses liées à leur version UUID exacte et agrégats d'historique par question/thème. `nemo-app` orchestre ces cas d'usage et la CLI les expose notamment via `nemo questions`, `nemo quiz`, `nemo stats` et `nemo iter`.

`SqliteStore::open` active les clés étrangères, WAL et `synchronous=NORMAL`, applique les migrations et expose des diagnostics d'intégrité et de disponibilité FTS5. `SearchRepository` conserve les documents canoniques dans `search_documents` ; les triggers maintiennent la projection FTS5 utilisée par `nemo search --type content`. Chaque extrait renvoie la ressource d'origine (directement, ou via le job de son extraction ou de sa transcription), pour le rattacher à son cours et à sa séance.

`crates/nemo-store/src/sqlite.rs` est la façade de connexion et de composition. Les repositories sont isolés dans `sqlite/` (`academic`, `context`, `materials`, `topics`, `questions`, `quiz`, `review_iterations`, `processing_jobs` et `search`). `migrations.rs` porte l'ordre et l'application des migrations ; `row_mapping.rs` regroupe les conversions de lignes et valeurs SQLite ; les tests du store sont dans `sqlite/tests.rs`. Toute évolution de schéma reste une migration incrémentale, testée depuis les versions antérieures, sans déplacer de logique hors des transactions qui garantissent les invariants.

## Vault

Les paramètres propres au vault sont stockés dans ses fichiers TOML versionnés. La base active se trouve dans `.nemo/state.sqlite3`, exclue de Git. La bibliothèque de fichiers s'organise sous `academic-years/<year>/courses/<course>/materials/<material-id>/`. Chaque ressource importée conserve `original.<ext>`, `metadata.json` versionné et un répertoire `extracted/` pour ses dérivations. Les chemins doivent être relatifs au vault et passer par les primitives de validation du crate `nemo-vault`. L'import vérifie la signature, copie vers un fichier temporaire puis renomme atomiquement, recalcule l'empreinte et n'enregistre la ressource qu'après validation du stockage.

## Defaults applicatifs centralisés

`config/defaults.json` est le fichier de référence versionné des valeurs par défaut de l'application. Il regroupe les choix par domaine (`app`, `cli`, `user_defaults`, `quiz`, `audio`, `transcription`, `document_extraction`, `web_quiz`, `processing`, `ai`, `pdf`) et utilise des sous-objets pour conserver une structure lisible. `schemas/defaults.schema.json` décrit son format ; `nemo-config` applique en plus les validations métier et les bornes avant toute exposition.

Au lancement de la CLI, `nemo-config::initialize()` sélectionne et parse le fichier une seule fois, puis conserve une structure immuable dans un `OnceLock`. Tous les crates consommateurs obtiennent une référence à cette même instance avec `nemo_config::defaults()` ; aucun module n'ouvre ou ne reparcourt le JSON lors de chaque lecture. La résolution est : `NEMO_DEFAULTS_PATH` si défini, sinon `defaults.json` dans le répertoire de données propre à Nemo (résolu selon la plateforme), puis copie embarquée au build si le fichier externe est absent. Un fichier explicite invalide provoque un échec clair au démarrage plutôt qu'un fallback silencieux.

`defaults.json` est la configuration des valeurs livrées par Nemo, pas le fichier des préférences personnelles. `nemo config defaults set` continue de gérer les surcharges utilisateur dans `defaults.toml` ; les options explicites de CLI priment sur ces surcharges. Les limites absolues et invariants de sécurité restent dans le code : un default ne peut pas lever un plafond de sécurité.

Le crate `nemo-config` ne dépend pas du domaine et peut être utilisé à la frontière de l'application et par les crates d'infrastructure. `nemo-domain` reste indépendant de la configuration du produit.

## Contrat multi-provider et capacités Digest

Le registre `ai/providers.toml` de `nemo-ai` (configuration utilisateur, hors vault) est la source de vérité des capacités et du comptage propres à chaque modèle. Chaque profil peut déclarer une fenêtre de contexte, une limite d'entrée distincte, une capacité de sortie, le mode de partage de la fenêtre, des pourcentages d'utilisation, un backend tokenizer et les coûts du format de requête. Les valeurs génériques des profils (endpoints, runtime, tokenizer, comptage, contrat de modèle, budgets et retry) sont regroupées dans la section `ai` de `config/defaults.json` et lues par `nemo-config` (un fichier installé qui ne déclare que l'ancienne section `llm` est migré à la lecture, puis cette section est retirée) ; les profils historiques restent lisibles et reçoivent ces valeurs lors de leur désérialisation.

`nemo-ai` expose le contrat provider, ses backends locaux de tokenisation, la comptabilisation canonique des requêtes structurées et le calcul des budgets sûrs. Les tokenizers fichier sont vérifiés par SHA-256 ; les estimateurs approximatifs conservent leur incertitude déclarée. L'exécution One-Shot/Map-Reduce (subdivision, regroupement Reduce, checkpoints et reprise) appartient au moteur `AiExecutionEngine` ; Digest n'y apporte que sa stratégie métier. Les commandes `digest plan` et `digest estimate` affichent le plan à blanc du moteur (`AiExecutionEngine::plan`), calculé par le même code que l'exécution et sans appel fournisseur ; `digest runs show` (avec `--budget` pour le seul rapport de budget) expose l'opération nemo-ai et les étapes validées d'un run. Voir [Fournisseurs IA](./llm-providers.md).

## Décisions non figées

Les embeddings et la gestion académique (devoirs, notes et échéances) ne font pas partie des fonctions livrées. Le débruitage vocal neuronal est livré, désactivé par défaut ; son intérêt dépend de l'enregistrement. Les fonctionnalités présentes doivent encore être validées sur des environnements réels : qualité ASR, capture microphone, diversité des PDF, rendu Typst, transfert depuis téléphone, coffre système et restauration déplacée. Les versions, licences, features et coûts des intégrations ajoutées doivent être vérifiés avant chaque release ; les performances ne sont jamais extrapolées à partir d'une autre machine.


## Recherche documentaire

`nemo-core` expose le port `SearchRepository`. `nemo-store` conserve les documents
canoniques dans `search_documents` et synchronise leur projection FTS5 à l'aide de
triggers installés par la migration v2. `nemo-app` orchestre l'indexation locale des
ressources importées et la recherche ; `nemo-cli` expose `search` et `index rebuild`.

Les contenus texte UTF-8 jusqu'à 2 Mio sont indexés depuis la copie immuable du vault.
Les transcriptions sont indexées sous une cible `transcript` identifiée par le run ; le titre
et la provenance restent cherchables lorsque le corps dépasse la limite FTS5. Les autres
médias ne sont indexés en contenu qu'après leur extraction/transcription. Aucun appel réseau
ou IA n'est effectué.

## Audio et capture

`nemo-core` définit des contrats indépendants du fournisseur (`AudioEngine`, inspection,
options et résultat de normalisation). Le nouveau crate `nemo-media` implémente ces contrats
avec FFprobe pour lire les métadonnées et FFmpeg pour produire une dérivation WAV PCM signé
16 kHz mono. Les appels utilisent `std::process::Command` avec des arguments séparés (aucun
shell), des délais, une capture de stderr bornée et une validation de la sortie par FFprobe.

`nemo-app` compose l'adaptateur FFmpeg, vérifie l'empreinte SHA-256 de
l'original, puis trace la normalisation comme un job et un run immuable. Chaque
tentative possède son propre dossier `derived/audio/run-<id>/` ; l'original
n'est jamais utilisé comme destination.

Les fichiers de travail d'une normalisation (WAV partiel, dossier de
DeepFilterNet3) ne sont pas dans ce dossier : `nemo-app` donne à l'adaptateur le
dossier `.nemo/work/audio/` du vault, et chaque exécution y crée un groupe
`<uuid>/` (`nemo_fs::scratch`) contenant `lock`, `output.partial.wav` et
`deepfilter/{source.wav,denoised/}`. Le verrou de `lock` tombe avec le processus :
la normalisation suivante retire les groupes dont le verrou est libre, et
`nemo doctor` les compte sans y toucher. Le WAV fini est publié par lien physique
(`publish_file_new`) ; si `.nemo` et `materials/` sont sur deux volumes (lien
symbolique, montage) et que le lien physique échoue, le WAV est copié à côté de la
sortie (`.nemo-*.partial`), synchronisé puis renommé.

Avant un débruitage DeepFilterNet3, la normalisation mesure l'espace libre du volume de
ce dossier (ou de son plus proche ancêtre existant, `nemo_fs::available_space_near`) et
refuse d'écrire s'il manque environ 0,8 Go par heure d'audio mono. L'étape `deep-filter`
reçoit le plus grand de `audio.normalization_timeout_seconds` et de la durée multipliée
par `audio.deep_filter_timeout_realtime_factor` (plafond 24 h) ; ce facteur est une
borne prudente, non une vitesse mesurée. La progression est répartie 0-15 %
(conversion), 85-99 % (fin de chaîne) autour du débruitage, qui n'émet que des signes
d'activité, et 100 % n'est émis qu'après la vérification de la sortie.

Les restes sans verrou de la 0.5.2
(`.nemo-audio-*.partial.wav` dans `run-*`) sont retirés selon leur âge. Un seul
prédicat, `nemo_vault::is_scratch_path`, écarte ces fichiers (et les dossiers qui
les contiennent) de la sauvegarde, de l'export `.nemo-pack` et du balayage. Deux
styles de verrou coexistent : `nemo_fs::lock` (`File::try_lock`) pour les groupes
de travail, `fs2` dans le magasin de ressources de `nemo-deps`.

Restes d'un arrêt brutal (kill -9, coupure) : un seul mécanisme, dans
`nemo_fs::scratch`. Un travail volumineux écrit soit dans un groupe verrouillé
(`ScratchGroup`, dossier `<uuid>/` dont le fichier `lock` tombe avec le
processus : audio, pages rendues par l'OCR et réception `--upload` sous
`.nemo/work/`, préparation d'un appel IA sous `ai/operation-staging/`, copie de
validation d'une restauration et compilation PDF sous `work/` du dossier de
données de Nemo), soit dans un fichier partiel (`scratch::partial::PartialFile`,
`.nemo-<genre>-<uuid>.partial`) que son auteur garde verrouillé : copie d'original
dans le vault, archive `.nemo-pack` ou ZIP dans le dossier de sortie. Tout
temporaire de `nemo_fs::write_atomic` porte le même nom (`.nemo-write-<uuid>.partial`).
Le balayage retire ce dont le verrou est libre. Pour un fichier partiel, il exige en
plus une minute sans écriture : un fichier d'une version qui ne le verrouillait pas
(dont le temporaire `.<nom>.<pid>.<uuid>.partial` de la 0.5.2), ou d'un système de
fichiers sans verrous, ne doit pas être pris à un processus vivant. `NemoApp::open`
balaie `.nemo/work/*`, `ai/operation-staging/` et tout le vault (sauf `.nemo/backups`
et `.git`), retire les dossiers de ressource restés vides et purge les points de
reprise de transcription distante périmés ; chaque commande balaie les dossiers de
configuration, de données et de travail de l'utilisateur
(`nemo_config::sweep_user_leftovers`). Un export, une compilation PDF et une réception
balaient aussi leur propre dossier de sortie. `nemo doctor` rend compte de ce qui a
été retiré et de ce qui reste (contrôle `crash_leftovers`). Un programme externe qui
écrit dans un fichier (Typst) n'a jamais de verrou sur ses données : son fichier vit
dans un groupe.

La capture utilise le port `AudioCaptureEngine` et l'adaptateur CPAL.
`nemo audio devices` énumère les entrées ; un callback convertit les formats
pris en charge vers PCM16 et pousse les frames dans une file SPSC bornée. Un
thread writer écrit le WAV et synchronise périodiquement le fichier partiel.
L'orchestration crée les jobs/runs, le manifeste et les commandes
`nemo ingest record`/`nemo ingest recover` ; une capture prête peut être importée dans
le vault. La capture dépend des périphériques et pilotes audio présents sur
l'hôte.

## Transcription locale

`nemo-core` définit `TranscriptionEngine`, `TranscriptionOptions`, `TranscriptionOutput`, `TranscriptionSegment`, les IDs logiques et les préférences ASR. `nemo-asr` fournit deux adaptateurs derrière ce contrat : `FasterWhisperEngine` lance le worker externe `nemo-faster-whisper-worker`, tandis que `WhisperCliEngine` lance `whisper-cli`. La factory choisit l'adaptateur depuis les préférences globales. `NemoApp` ne résout ce runtime (préférences, migration, moteur, racine des modèles) qu'à la première utilisation : ouvrir un vault ne lit pas la configuration ASR. Les processus sont lancés avec des arguments séparés, sans shell.

Le worker faster-whisper communique sa version et ses capacités à Nemo, puis émet des événements JSON Lines de supervision ; le résultat complet reste un fichier JSON validé après la fin du processus. Le texte des segments ne transite pas dans le flux d'événements. Les événements moteur ne remplacent pas le heartbeat du superviseur Rust. Les deux adaptateurs produisent le contrat de résultat commun attendu par `nemo-core`.

`nemo-app` compose les ports audio et ASR. Avant toute normalisation audio coûteuse, le préflight valide le moteur, le modèle local, le profil technique, les options et les empreintes. `transcribe_audio` crée ensuite une dérivation WAV auditable (job/run de normalisation), puis un job/run ASR distinct. Il conserve le JSON brut et un transcript canonique versionné, les timestamps en millisecondes, la langue détectée, la version du moteur, l'identité et les empreintes du modèle et des sources. Les empreintes du modèle et du WAV sont revérifiées après l'exécution. Le transcript ne remplace ni ne modifie la ressource originale. Le texte des segments est indexé sous `transcript:<run-id>` dans FTS5 afin que `nemo search` puisse le retrouver ; le texte de très grande taille n'est pas copié intégralement dans l'index.

Les options de transcription peuvent inclure un contexte initial et un lexique
technique bornés ; un profil durable peut être associé à chaque cours et est
résolu depuis le cours propriétaire de la ressource, indépendamment du contexte
actif. La résolution suit la priorité global Nemo < cours < exécution. Un seul
code de langue est transmis au moteur sélectionné selon ses capacités ; les options
spécifiques à chaque backend sont validées par le profil technique.

La normalisation FFmpeg propose les profils `minimal`, `speech` et
`lecture-room`. Un préambule facultatif de bruit (5, 10, 15 ou 20 secondes) est
mesuré au début du flux puis conservé dans le WAV ; aucun découpage temporel
n'est appliqué. En terminal interactif, la CLI permet d'écouter l'original et
la dérivation puis de refaire une passe depuis l'original avant l'inférence.

Le parseur ASR met en quarantaine les segments individuellement incohérents ;
le nettoyage décrit plus haut raccourcit les boucles, retire les copies et met
les défauts probables en attente de décision. Le JSON brut est conservé et les
segments exploitables sont écrits dans le transcript. `nemo transcript
edit` permet de corriger, supprimer, fusionner et diviser des blocs, puis crée
une révision approuvée, immuable et chaînée. Les options effectives, profils et empreintes restent conservés avec les artefacts. Le catalogue de modèles ne télécharge que des révisions immuables épinglées et vérifie tailles et empreintes avant de publier un modèle dans le cache. Le worker faster-whisper est une ressource du catalogue `nemo-deps` (`nemo deps tools install`) : bundle de la dernière release de `nemo_faster_whisper_worker`, publié par la CI de son propre dépôt, vérifié par le `SHA256SUMS.txt` de cette release puis par son manifeste de capacités.


## Présentation commune et événements d'opération

Le helper de sortie générique de la CLI sérialise d'abord le résultat applicatif, enrichit
les objets d'une référence courte lorsque leur identifiant le permet, puis construit un
`nemo_core::PresentationModel`. `emit_presentation` délègue au `PrettyRenderer` en mode
terminal et au `JsonRenderer` en mode automatisation. Le JSON expose directement l'enveloppe
structurée du modèle (`title`, `badge`, `sections` et `data` facultatif) ; aucun payload de
compatibilité parallèle n'est conservé. Les tableaux, listes, arbres, panneaux et groupes
clé-valeur restent des modèles sémantiques ; les renderers ne portent aucune règle métier.

Les opérations longues CLI raccordées publient `Started`, `Progress`, puis `Completed` ou
`Error` avec un identifiant UUIDv7 et, lorsqu'il est connu, un identifiant de run. La
progression est masquée via `nemo_core::redact_secrets` avant log et diffusion. L'adaptateur
local peut conserver l'erreur native pour un diagnostic opérateur ; le contrat événementiel
n'expose que l'échec normalisé. Les événements sont synchrones et destinés aux adaptateurs locaux ; ils ne
constituent pas un transport générique asynchrone ou persistant. Le serveur
web actuellement livré suit ses propres flux HTTP.

Les entrées typées de `nemo-app` couvrent désormais les parcours académiques, documents,
recherche, audio/transcription, jobs, opérations IA, Digest, Topics, Questions, Quiz,
revues, export et diagnostic. Les méthodes historiques restent volontairement disponibles
et sont appelées par les façades ; les adaptateurs ne doivent plus les utiliser directement
lorsqu'un cas d'usage typé existe. Les accès au vault ou aux handles d'exécution locaux
(restauration, ouverture d'un fichier, contrôle d'une capture active) restent des
responsabilités d'adaptateur/infra et doivent être isolés avant d'être exposés à une GUI.


## Contrats typés de sauvegarde et continuité de présentation

Les parcours de sauvegarde exposent désormais des entrées applicatives strictes pour le
catalogue, la création, la vérification par référence/chemin et la prévalidation ou restauration.
Les commandes CLI appellent ces façades au lieu des méthodes historiques. La restauration
reste un cas d'usage statique parce qu'elle cible un vault de destination qui n'est pas encore
ouvert ; ses validations de chemin et d'intégrité restent dans le moteur de sauvegarde.

Le chemin d'export Typst utilise le même cas d'usage de construction du document que l'export
PDF. Les commandes de sauvegarde et de restauration publient des événements d'opération de
début et de fin ; les opérations qui exposent déjà un callback continuent de publier leur
progression réelle, sans inventer de pourcentage lorsqu'il n'est pas disponible.

## Journalisation CLI

Le binaire CLI installe une seule destination `tracing` : les fichiers rotatifs dans
`.nemo/logs/` du vault actif (ou dans le dossier de données utilisateur avant l'initialisation
d'un vault). Il n'existe aucune couche console pour les événements techniques. Les journaux
sont quotidiens, découpés par segments de 10 Mio et conservés 14 jours. WARN/ERROR sont
journalisés par défaut ; `--info` active INFO et `--debug` active DEBUG. En l'absence
de ces options, `RUST_LOG` règle ce filtre de fichier. `--quiet` n'altère pas ce filtre : il agit uniquement sur
les progressions et notifications routinières du renderer. Les messages applicatifs
conservent leur présentation sémantique via `PresentationModel`/`PrettyRenderer` ou
`JsonRenderer`. La progression NDJSON demeure sur `stderr` et les résultats `--json`
sur `stdout`.

## Renderers communs pour les vues métier spécialisées

Les vues de détail de Digest et des comparaisons de runs, les sessions et statistiques
Quiz, les détails et versions de Questions, les itérations de revue, les listes de documents,
le catalogue PDF et le catalogue des builds construisent désormais des `PresentationModel`.
Elles délèguent ainsi leur affichage Pretty/JSON aux mêmes renderers que les sorties génériques.
Le JSON suit exclusivement l'enveloppe `PresentationModel` ; le payload historique et les
rendus JSON particuliers ont été supprimés. Les entrées interactives (prompts, réponses de
quiz, choix d'itération et menus de périphériques) restent dans l'adaptateur CLI, mais leur
texte visible est rendu par `cli::output` avant la lecture utilisateur.

Toutes les autres sorties textuelles, y compris les erreurs Clap, les sorties d'outils
externes capturées et les vues de progression, passent par `cli::output`. Les macros Rust
natives d'écriture terminal sont interdites et vérifiées par `scripts/check-cli-renderer.sh`.
Les seuls accès explicites à stdout/stderr sont confinés à l'implémentation du renderer,
aux adaptateurs qui lui transmettent un handle et aux tests de capacité TTY. Les événements
`tracing` sont dirigés vers les fichiers rotatifs, sans destination console. Les macros `nemo_*`
sont de simples façades vers `cli::output` : elles ne possèdent aucun formatage métier.
Les caractères de contrôle du curseur ne servent qu'au remplacement d'une ligne transitoire.
Le crate `nemo-web` ne possède aucun affichage terminal : il remet les informations de
démarrage aux callbacks de l'adaptateur CLI, qui les transforme en `PresentationModel`.

## Corrélation des opérations et journalisation applicative

`ExecutionProgress` peut transporter les identifiants `operation_id`, `ai_operation_id` et
`run_id`. Le runner enrichit progressivement le même `OperationEvent` dès que les identifiants
persistants sont connus ; les événements `Progress`, `Completed` et `Error` gardent ainsi la
corrélation complète même lorsqu'un ProcessingRun ou une opération IA est créé après le début
du cas d'utilisation. Les identifiants absents sont omis du JSON plutôt que sérialisés comme
`null`. La CLI conserve ces métadonnées dans les événements NDJSON de progression sur `stderr` :
un document compact par ligne, sans `ai_operation_id` ni `run_id` quand ils sont absents
(`percent` vaut `null` tant que l'avancement est inconnu).

Le démarrage d'un `ProcessingRun`, ses changements d'état, ses reprises, ses interruptions et
son annulation émettent des événements `tracing` structurés avec les identifiants du job et du
run. La création d'une opération IA enregistre son identifiant dans le span courant. Les
adaptateurs LLM ajoutent des spans de requête, de fallback et de retry, avec les identifiants
fournisseur/profil/modèle, les compteurs de jetons disponibles, la durée et les codes d'échec
stables. Les prompts, corps bruts, corrections, valeurs de secrets et messages de transport ne
sont pas journalisés. Les tailles de réponses peuvent être enregistrées, jamais leur contenu.

Les générations Digest, Topics et Questions relaient les événements du moteur `nemo-ai`
vers leur callback de progression ; elles publient l'identifiant d'opération IA et leur
identifiant de run dès qu'ils sont connus. Les API historiques restent compatibles et
utilisent un callback silencieux lorsqu'aucun adaptateur de progression n'est fourni.

La journalisation fichier rotative reste indépendante des sorties métier : WARN/ERROR sont
écrits par défaut, `--info`, `--debug` et `RUST_LOG` modifient uniquement le filtre du fichier.
Aucun événement `tracing` n'est affiché dans le terminal. Les notifications utilisateur sont
émises séparément et rendues par la façade centrale ; le mode JSON réserve `stdout` au résultat
et `stderr` aux événements NDJSON de progression. Aucun log technique n'est injecté dans les
payloads JSON métier.

Depuis le 27 novembre 2026, les 120 entrées de cas d'utilisation publiques de `NemoApp`
(y compris la variante avec progression) sont instrumentées par un span portant un nom
d'opération stable et `skip_all`, ce qui interdit l'enregistrement
automatique de leurs arguments. Le runner utilise l'`operation_id` comme `correlation_id`
transversal et ajoute les identifiants de run et d'opération IA lorsqu'ils sont créés.

Le helper `nemo_core::redact_secrets` couvre aussi les champs d'authentification, mots de
passe, clés API et tokens dans les formats d'en-tête, d'affectation et JSON. Il doit être
appelé explicitement pour les messages libres ; il ne constitue pas un filtre implicite des
champs `tracing`. `scripts/check-observability.sh` vérifie que chaque cas d'utilisation
reste instrumenté avec `skip_all`. Les points d'entrée du serveur Web, la réception d'upload
et les handlers quiz possèdent également des spans `skip_all`. Le subscriber reste la
responsabilité de l'hôte : la CLI l'initialise, tandis que les intégrateurs de `nemo-web`
configurent leur propre subscriber.
