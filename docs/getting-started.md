# Guide de démarrage — Nemo

Ce guide te mène de zéro à un workflow complet. Il suit le parcours type d'un
étudiant, dans l'ordre où les commandes apparaissent dans `nemo --help` :

```text
setup → année / cours / séance → import ou enregistrement → transcription
      → digest → revue → topics / questions → quiz → export PDF / sauvegarde
```

Chaque étape explique aussi le mécanisme qu'elle utilise, pour savoir ce que
Nemo fait (et ne fait pas) à ta place.

## Sommaire

1. [Installation](#1-installation)
2. [Vérifier les dépendances](#2-vérifier-les-dépendances)
3. [Configurer Nemo et créer le vault](#3-configurer-nemo-et-créer-le-vault)
4. [Organiser ton contenu](#4-organiser-ton-contenu)
5. [Importer ou enregistrer des sources](#5-importer-ou-enregistrer-des-sources)
6. [Transcrire un audio](#6-transcrire-un-audio)
7. [Générer un digest IA](#7-générer-un-digest-ia)
8. [Réviser et adopter le digest](#8-réviser-et-adopter-le-digest)
9. [Notions (topics) et questions](#9-notions-topics-et-questions)
10. [Réviser avec un quiz](#10-réviser-avec-un-quiz)
11. [Exporter en PDF](#11-exporter-en-pdf)
12. [Rechercher, sauvegarder et suivre l'historique](#12-rechercher-sauvegarder-et-suivre-lhistorique)
13. [Concepts clés](#13-concepts-clés)

---

## 1. Installation

Suis les instructions d'installation dans le [README](../README.md#installation-rapide).

```bash
# Linux / macOS — script d'installation automatique
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash
```

Après installation, ouvre un **nouveau terminal** et vérifie :

```bash
nemo --version
```

---

## 2. Vérifier les dépendances

Nemo a besoin de quelques outils externes selon les fonctionnalités utilisées.

```bash
nemo doctor
```

`nemo doctor` inspecte les dépendances système même si aucun vault n'a encore été
initialisé. Dans ce cas, il indique simplement que les contrôles propres au vault
sont reportés. Après création du vault, la même commande ajoute les contrôles de
la base SQLite, des permissions et de l'espace disque.

Les dépendances clés :

| Dépendance | Usage | Installation |
|-----------|-------|-------------|
| FFmpeg | Inspection, lecture et normalisation audio | `nemo deps install --needed` |
| Worker faster-whisper ou `whisper-cli` | Moteur ASR sélectionné dans `nemo config asr` | Dépend de `asr.default_engine` ; le worker faster-whisper est actuellement fourni manuellement |
| Modèle logique ASR | Poids du moteur sélectionné | `nemo config asr local model download <modèle>` (révisions Hugging Face épinglées, vérifiées avant installation) |
| Poppler | Extraction PDF | `nemo deps install --needed` |
| Tesseract | OCR (optionnel) | `nemo deps install --all` |
| Typst | Export PDF (optionnel) | `nemo deps install --all` |

Le catalogue intégré distingue les dépendances nécessaires à une fonction,
les options facultatives et les outils conditionnels nécessaires à une
installation donnée. `nemo doctor` est en lecture seule : il n'installe rien et
ne télécharge aucun modèle ASR. Le worker faster-whisper n'a pas encore de source
de release officielle déclarée dans le catalogue : il doit être fourni
manuellement. Les modèles se téléchargent explicitement avec
`nemo config asr local model download` ; consulte le [guide ASR](./asr.md) pour les
moteurs, les modèles et les contrôles disponibles.

```bash
# Installer les dépendances Required et leurs prérequis résolus
nemo deps install --needed

# Inclure en plus les dépendances Optional (OCR, Typst, runtimes locaux)
nemo deps install --all
```

Nemo utilise APT/DNF/Pacman selon `ID` / `ID_LIKE` sur Linux, Homebrew sur macOS
et WinGet sur Windows lorsque les paquets sont disponibles. La commande affiche
d'abord les actions et les sources retenues. Elle peut proposer des étapes
manuelles au lieu d'exécuter une installation non déclarée ; les outils C++ de
Visual Studio sur Windows, par exemple, doivent être préparés par l'utilisateur.
En mode non interactif ou JSON, confirme explicitement avec `--yes`. Pour
inspecter le catalogue, les états et les méthodes de résolution, utilise
`nemo deps list`. Les détails par système sont dans le [guide des dépendances](./dependencies.md).

---

## 3. Configurer Nemo et créer le vault

Le **vault** est le répertoire où Nemo stocke toutes tes données (base SQLite,
documents importés, transcriptions, digests, questions…). Nemo choisit le
vault dans cet ordre : option `--vault <chemin>` ou variable `NEMO_VAULT`,
puis default `vault.path` (enregistré automatiquement par `nemo init` et
`nemo setup`), puis le dossier `vault` du répertoire de données utilisateur.

```bash
# Assistant interactif pas à pas (vault, fuseau horaire, fournisseur IA facultatif)
nemo setup

# Ou initialisation manuelle dans ~/nemo-vault
nemo --vault ~/nemo-vault init --timezone Europe/Paris

# Vérifier l'environnement et le vault
nemo doctor
```

> **Conseil :** choisis un répertoire sur un disque avec suffisamment d'espace (les fichiers audio/vidéo peuvent être volumineux).

La configuration est séparée en deux mécanismes indépendants, décrits dans
[Defaults et contexte CLI](./cli-defaults-and-context.md) :

- les **defaults** (`nemo config defaults`) choisissent l'outil ou le réglage
  (fournisseur IA, niveau de détail, OCR, taille des quiz…) ;
- le **contexte courant** (`nemo context`) choisit l'objet académique sur
  lequel travailler (année, cours, séance).

### Découvrir les commandes (`nemo discover`)

`nemo discover` affiche l'arbre complet des commandes, sous-commandes, arguments
et valeurs par défaut, généré depuis les définitions réelles du binaire :

```bash
# Arbre complet dans le terminal
nemo discover

# Filtrer sur une commande ou un sous-arbre
nemo discover --command digest
nemo discover --command digest.runs.list

# Sortie JSON structurée (idéale pour les scripts et agents IA)
nemo discover --json
```

---

## 4. Organiser ton contenu

Nemo utilise une hiérarchie **Année → Cours → Séance**. Un cours est une
matière durable ; une séance est une occurrence datée de ce cours.

```bash
# Créer l'année académique (elle devient l'année active)
nemo year new "2025-2026"

# Créer un cours dans l'année active (il devient le cours courant)
nemo course new "Algorithmes et structures de données"

# Créer une séance (date du jour par défaut ; elle devient la séance courante)
nemo session new --title "Séance 1 — Introduction aux graphes"
nemo session new --date 2026-11-11 --title "Séance 2 — Parcours"

# Voir le contexte courant et la journée
nemo context show
nemo today

# Changer de cours ou de séance
nemo context use <référence-cours-ou-séance>
nemo context set --course <référence-cours> --session <référence-séance>
```

Les commandes qui attendent une séance utilisent la référence explicite, sinon
la séance courante, sinon la séance unique du contexte ; en cas d'ambiguïté,
Nemo s'arrête et demande une référence. Une résolution implicite ne modifie
jamais le contexte.

---

## 5. Importer ou enregistrer des sources

Avec le contexte courant défini (cours + séance), importe tes fichiers. La
provenance intellectuelle (`--source`) est obligatoire :
`professor_lecture`, `professor_material`, `exercise`, `lab_report`,
`personal_note`, `external_reference` ou `other`.

```bash
# Importer un support de cours PDF
nemo doc add cours-graphes.pdf --source professor_material

# Importer l'enregistrement de la séance
nemo doc add enregistrement-seance1.m4a --source professor_lecture

# Ou enregistrer directement le microphone dans la séance courante
nemo ingest record devices
nemo ingest record --source professor_lecture

# Recevoir un fichier depuis un téléphone du réseau local
nemo doc add --upload --source professor_lecture

# Lister les documents de la séance courante, ou tous ceux du vault
nemo doc list
nemo doc list --all
```

`nemo doc add` est un alias de `nemo ingest add`. Nemo vérifie la signature du
fichier, calcule son empreinte SHA-256 et le copie dans le vault ; l'original
n'est jamais modifié et les doublons du même cours sont détectés. Une ressource
appartient à un cours et peut être liée à plusieurs séances (`nemo doc link`).

Pour un PDF, `nemo extract <référence>` affiche le texte natif (avec `--ocr`
pour les pages scannées). Ce n'est pas un prérequis du digest :
`nemo digest prepare` extrait lui-même les PDF et textes de la séance.

---

## 6. Transcrire un audio

> **Prérequis :** le moteur ASR sélectionné et son modèle doivent être présents et compatibles (`nemo config asr show`). Le worker faster-whisper est fourni manuellement ; voir le [guide ASR](./asr.md).

```bash
# Lancer la transcription d'un enregistrement importé
nemo transcribe <référence-ressource>

# Consulter la transcription
nemo transcript show <référence-ressource>

# Corriger (ouvre l'éditeur configuré), puis valider explicitement
nemo transcript edit <référence-ressource>
nemo transcript validate <référence-ressource>

# Exporter en SRT / VTT
nemo transcript show <référence-ressource> --format srt --output cours.srt
```

**Important :** le digest n'utilise que des transcriptions **validées**. Tant
que `nemo transcript validate` n'a pas créé de révision approuvée, l'audio est
ignoré par `nemo digest prepare`, qui l'indique dans les ressources omises.

Les profils de transcription par cours (langue, prompt, lexique) se règlent
avec `nemo course transcription-profile-set` ; les options de `nemo transcribe`
les complètent ou les remplacent pour une exécution.

### Corriger et récupérer une transcription

`nemo transcript edit <ressource>` ouvre un document JSON de travail persistant
avec l'éditeur configuré (`--editor`, puis `NEMO_EDITOR`, `VISUAL`, `EDITOR` ou
application système). Tu peux aussi demander son chemin avec
`nemo transcript path <ressource>` et l'ouvrir dans n'importe quel éditeur.

L'enregistrement ou la fermeture de l'éditeur ne valide jamais le transcript.
Après tes modifications, lance explicitement `nemo transcript validate <ressource>`.
Nemo relit le fichier, vérifie sa provenance et les segments, puis crée une
nouvelle révision immuable. Pour la quarantaine, utilise `edit --quarantine`,
puis `nemo transcript reconcile <ressource>` ; la réconciliation réintègre les
blocs valides mais ne valide pas la transcription principale.

Si un run Whisper a échoué après avoir conservé son JSON brut, tu peux essayer
`nemo transcript recover <JOB_REF>`. Cette commande analyse le fichier déjà
produit et ne relance pas l'inférence. Les blocs localement invalides sont
placés dans `diagnostics` avec leur texte d'origine ; vérifie l'audio avant de
réintégrer un bloc et ne lui invente pas d'horodatage. L'original Whisper et
chaque révision humaine restent conservés. Le guide [Révisions de transcription](./transcription-revisions.md)
détaille le format, les règles et les limites.

---

## 7. Générer un digest IA

> **Prérequis :** un fournisseur LLM configuré. Voir [Fournisseurs IA](./llm-providers.md).

Le digest est un résumé structuré de ta séance (points clés, définitions,
formules…) construit **uniquement** à partir des sources de la séance : PDF,
textes et transcriptions validées. Avec un fournisseur distant (par exemple
Anthropic, Gemini ou OpenAI), le contenu transmis pour la génération quitte ta
machine. Un fournisseur local comme Ollama évite cet envoi par Nemo.

```bash
# Configurer un fournisseur (exemple avec Ollama local)
nemo config providers add ollama-local --kind ollama --model llama3.2 --default

# 1. Préparer le paquet de contexte (aucun appel IA)
nemo digest prepare

# 2. Facultatif : voir le plan et estimer les jetons (aucun appel fournisseur)
nemo digest plan
nemo digest estimate

# 3. Générer le digest
nemo digest run
nemo digest run --detail-level concise --instructions "Insiste sur les exemples"
nemo digest run --enrich     # ajoute des compléments pédagogiques hors sources
```

### Ce que fait `digest run`

Toutes les opérations IA de Nemo passent par le moteur `nemo-ai` : il choisit
le mode One-Shot ou Map-Reduce selon la taille des sources et les capacités du
modèle, applique budgets, quotas, retries et fournisseurs de secours
(`--no-fallback` pour les désactiver), enregistre chaque étape validée comme
**checkpoint** et comptabilise l'usage. Le détail est dans
[Moteur IA `nemo-ai`](./nemo-ai-engine.md) et
[Budgets adaptatifs des digests](./digest-adaptive-budget.md).

Pendant le même run, Nemo détecte aussi les questions posées dans les sources
(questions sources). L'**enrichissement** — des compléments pédagogiques qui ne
viennent pas des sources — n'est jamais implicite : il faut `--enrich`, ou le
default `digest.enrichment` ; `--no-enrich` l'emporte sur ce default. Les
éléments enrichis sont marqués et restent soumis à ta revue.

### Relancer sans tout recalculer

Avant tout appel IA, `digest run` calcule l'empreinte des entrées (sources du
paquet, niveau de détail, consigne, enrichissement, profil fournisseur et
modèle) et la compare aux runs de la séance :

| Situation | Comportement par défaut |
|-----------|-------------------------|
| Un run terminé existe aux mêmes entrées | Il est renvoyé tel quel : rien n'est recalculé ni repersisté, aucun appel IA |
| Un run incomplet (échec, interruption) existe aux mêmes entrées | Il est repris depuis ses checkpoints : seules les étapes non validées sont rejouées |
| Un run incomplet existe sur d'autres entrées | Nemo refuse et demande de choisir : `--resume <run>` ou `--abandon` |
| Aucun run correspondant | Nouveau run |

Options pour décider autrement :

- `--recompute` : recalcule entièrement, même si un run terminé existe ;
- `--abandon` : abandonne les runs incomplets de la séance puis recalcule ;
- `--resume <run>` ou `nemo digest resume <run>` : reprend un run précis avec
  ses entrées, son profil et son modèle d'origine.

La même règle vaut pour `nemo questions generate` et `nemo topics suggest`
(voir plus bas), avec leur propre option `--recompute`.

### Suivre les runs et la consommation

```bash
nemo digest runs list            # runs non aboutis, reprenables ou à vérifier
nemo digest runs show <run-ref> --budget
nemo digest runs show <run-ref>  # étapes, budgets, usage IA et opération nemo-ai d'un run
nemo runs diff <run-ref>         # compare au run réussi précédent de la séance
nemo ai list                     # opérations du moteur nemo-ai du vault
nemo ai show <operation-id>      # état, rapport et checkpoints d'une opération
nemo ai usage --days 30 --by model
```

---

## 8. Réviser et adopter le digest

Le digest généré est en état `needs_review` : aucun élément n'est considéré
comme fiable avant ta validation.

```bash
# Revue interactive : choisir pour chaque élément, puis confirmer le lot
nemo iter start digest --run <run-ref>

# Ou élément par élément
nemo review <run-ref>
nemo review <run-ref> approve <item-id>
nemo review <run-ref> reject <item-id> --reason "hors sujet"
nemo review <run-ref> edit <item-id> --content "Contenu corrigé"

# Adopter les éléments approuvés en notes Markdown versionnées
nemo review <run-ref> adopt
```

Une correction (`edit`) remet l'élément en attente. Seuls les éléments
approuvés servent ensuite à générer des questions et sont adoptés en notes.
Voir [Revue humaine interactive](./review-iterations.md).

---

## 9. Notions (topics) et questions

Les **topics** sont les notions du cours ; les questions générées s'y
rattachent. Les suggestions IA utilisent les mêmes sources que le digest et ne
modifient rien tant que tu ne les as pas acceptées.

```bash
# Proposer des topics pour la séance, puis les accepter ou rejeter
nemo topics suggest
nemo iter start topics           # ou : nemo topics accept|reject <suggestion-ref>
nemo topics list

# Générer des questions brouillon depuis les éléments approuvés du digest
nemo questions generate --run <run-ref>

# Relire et approuver les questions (seules les approuvées vont en quiz)
nemo iter start questions
nemo questions list --state draft
```

`nemo questions generate` exige au moins un topic accepté pour la séance du
run. Relancé sur des entrées identiques, il renvoie le résultat existant sans
appel IA ; `--recompute` force un recalcul sans recréer les énoncés déjà
présents. De même, `nemo topics suggest --recompute` recalcule et une
proposition de même cible remplace la suggestion encore en attente.

Détails : [Taxonomie des topics](./topics.md) et
[Questions et quiz](./questions-and-quizzes.md).

---

## 10. Réviser avec un quiz

```bash
# Quiz interactif dans le terminal (cours courant)
nemo quiz
nemo quiz --count 10 --topic <topic-ref>

# Ou dans le navigateur (boucle locale par défaut, --lan pour un téléphone)
nemo quiz web

# Reprendre, consulter, exporter
nemo quiz sessions
nemo quiz resume <quiz-ref>
nemo quiz export-anki --output cartes.tsv
nemo stats
```

Le quiz est composé de façon déterministe parmi les questions approuvées ; il
évite de reproposer trop tôt une question déjà répondue
(`--repeat-after-days`, default `quiz.repeat_after_days`).

---

## 11. Exporter en PDF

> **Prérequis :** [Typst](https://typst.app) installé et accessible dans `PATH`.

```bash
# Voir les éléments disponibles pour l'export
nemo build list-elements <session-ref>

# Générer un PDF du support de cours (dernier run valide de la séance)
nemo build <session-ref> --output support-graphes.pdf

# Générer un PDF en format examen et l'ouvrir
nemo build <session-ref> --profile exam --output examen.pdf --open

# Écrire seulement la source Typst
nemo build <session-ref> --format typst
```

Les profils (`essential`, `understanding`, `practice`, `exam`, `complete`) et
les thèmes sont décrits dans [Export PDF](./pdf-export.md).

---

## 12. Rechercher, sauvegarder et suivre l'historique

```bash
# Recherche : années, cours, séances, documents et audios, puis texte indexé
nemo search audit 2026
nemo search "parcours en largeur" --type content
nemo search audit --type course --use 1   # fait du cours trouvé le contexte
nemo index rebuild

# Sauvegarde vérifiée du vault et restauration (prévalidation d'abord)
nemo backup --verify
nemo backup list
nemo restore <chemin-sauvegarde> --dry-run

# Historique Git des artefacts versionnables du vault
nemo history checkpoint --message "Fin de la séance 1"
nemo history log

# Traitements enregistrés (transcriptions, normalisations…)
nemo jobs list
```

---

## 13. Concepts clés

| Concept | Description |
|---------|-------------|
| **Vault** | Répertoire de données Nemo. Contient la base SQLite, les fichiers importés, les artefacts. |
| **Référence** | Identifiant court (préfixe de l'UUID, ex. `01a2022fc182da49`) ou complet, affiché par les commandes. |
| **Contexte courant** | Année, cours et séance sur lesquels les commandes travaillent sans référence explicite. |
| **Default** | Préférence persistée (`nemo config defaults`) : fournisseur, niveau de détail, OCR, quiz… |
| **Run** | Exécution d'un traitement (transcription, digest…). Immuable une fois terminé. |
| **Opération IA / checkpoint** | Exécution suivie par `nemo-ai` ; chaque étape validée est un checkpoint réutilisé lors d'une reprise. |
| **Révision** | Version d'une correction humaine. Les révisions s'accumulent sans écraser les précédentes. |
| **Digest** | Résumé structuré généré par un LLM à partir des sources approuvées d'une séance. |
| **Adoption** | Action qui transforme les éléments approuvés d'un digest en notes Markdown versionnées et indexées. |
| **Provider** | Profil de configuration d'un fournisseur LLM. Plusieurs providers peuvent coexister. |

---

## Besoin d'aide ?

- 📖 [Référence CLI complète](./cli-reference.md)
- 🐛 [Signaler un bug](https://github.com/Dasero197/nemo/issues)
- 💬 [Discussions](https://github.com/Dasero197/nemo/discussions)
