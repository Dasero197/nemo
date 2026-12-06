# Guide de démarrage — Nemo

Ce guide te mène de zéro à un workflow complet en moins de 15 minutes.

## Sommaire

1. [Installation](#1-installation)
2. [Vérifier les dépendances](#2-vérifier-les-dépendances)
3. [Initialiser ton premier vault](#3-initialiser-ton-premier-vault)
4. [Organiser ton contenu](#4-organiser-ton-contenu)
5. [Importer des documents](#5-importer-des-documents)
6. [Transcrire un audio](#6-transcrire-un-audio)
7. [Générer un digest IA](#7-générer-un-digest-ia)
8. [Réviser et adopter](#8-réviser-et-adopter)
9. [Créer des quiz](#9-créer-des-quiz)
10. [Exporter en PDF](#10-exporter-en-pdf)
11. [Concepts clés](#11-concepts-clés)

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
| Worker faster-whisper ou `whisper-cli` | Moteur ASR sélectionné dans `nemo config asr` | Dépend de `asr.default_engine` ; faster-whisper est actuellement fourni manuellement |
| Modèle logique ASR | Poids du moteur sélectionné | Téléchargement Nemo non activé avant qualification des manifestes |
| Poppler | Extraction PDF | `nemo deps install --needed` |
| Tesseract | OCR (optionnel) | `nemo deps install --all` |
| Typst | Export PDF (optionnel) | `nemo deps install --all` |

Le catalogue intégré distingue les dépendances nécessaires à une fonction,
les options facultatives et les outils conditionnels nécessaires à une
installation donnée. `nemo doctor` est en lecture seule : il n'installe rien et
ne télécharge aucun modèle ASR. Le worker faster-whisper n'a pas encore de source
de release officielle déclarée dans le catalogue : il doit être fourni
manuellement. Les modèles ne peuvent pas encore être téléchargés par Nemo ;
consulte le [guide ASR](./asr.md) pour connaître les limites et contrôles disponibles.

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

## 3. Initialiser ton premier vault (ou utiliser `nemo setup`)

Le **vault** est le répertoire où Nemo stocke toutes tes données (base SQLite, documents, transcriptions, etc.).

```bash
# Assistant interactif pas à pas (vault, fuseau horaire, provider IA)
nemo setup

# Ou initialisation manuelle dans ~/nemo-vault
nemo init ~/nemo-vault

# Vérifier que tout est en ordre
nemo status
```

### Découvrir les commandes (`nemo discover`)

Nemo intègre une commande d'auto-découverte qui affiche l'arbre complet de toutes les commandes, sous-commandes, arguments et valeurs par défaut :

```bash
# Arbre complet dans le terminal
nemo discover

# Filtrer sur une commande ou un sous-arbre
nemo discover --command digest
nemo discover --command digest.runs.list

# Sortie JSON structurée (idéale pour les scripts et agents IA)
nemo discover --json
```

> **Conseil :** choisis un répertoire sur un disque avec suffisamment d'espace (les fichiers audio/vidéo peuvent être volumineux).

---

## 4. Organiser ton contenu

Nemo utilise une hiérarchie **Année → Cours → Séance**.

```bash
# Créer l'année académique
nemo year new "2025-2026"

# Créer un cours
nemo course new "Algorithmes et structures de données"
# Nemo sélectionne automatiquement le cours créé comme contexte courant

# Créer une séance
nemo session new "Séance 1 — Introduction aux graphes"

# Voir le contexte courant
nemo status

# Naviguer entre les contextes
nemo use course <référence-cours>
nemo use session <référence-séance>
nemo today   # sélectionne la séance du jour si elle existe
```

---

## 5. Importer des documents

Avec le contexte courant défini (cours + séance), importe tes fichiers :

```bash
# Importer un PDF
nemo doc add cours-graphes.pdf

# Importer un audio
nemo doc add enregistrement-seance1.m4a

# Lister les documents de la séance courante
nemo doc list

# Lister tous les documents d'un cours
nemo doc list --all
```

Nemo calcule l'empreinte SHA-256 de chaque fichier et le copie dans le vault. Les doublons dans le même cours sont détectés automatiquement.

---

## 6. Transcrire un audio

> **Prérequis :** le moteur ASR sélectionné et son artefact de modèle doivent être présents et compatibles. Les installations neuves ne sont pas encore entièrement automatisées : le worker faster-whisper est fourni manuellement et le téléchargement des modèles par Nemo est bloqué tant que les manifestes ne sont pas qualifiés. Voir le [guide ASR](./asr.md).

```bash
# Lancer la transcription d'un enregistrement importé
nemo transcribe <référence-ressource>

# Consulter la transcription
nemo transcript show <référence-ressource>

# Corriger manuellement (ouvre l'éditeur configuré)
nemo transcript edit <référence-ressource>

# Exporter en SRT / VTT
nemo transcript show <référence-ressource> --format srt --output cours.srt
```

Les révisions humaines sont immuables : chaque correction crée une nouvelle révision, sans écraser l'original.

---

### Corriger et récupérer une transcription

Après une transcription, `nemo transcript edit <ressource>` ouvre un document
JSON de travail persistant avec l'éditeur configuré (`NEMO_EDITOR`, `VISUAL`,
`EDITOR` ou application système). Tu peux aussi demander son chemin avec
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

## 7. Générer un digest IA

> **Prérequis :** un fournisseur LLM configuré. Voir [Fournisseurs IA](./llm-providers.md).

Le digest est un résumé structuré de ta séance (points clés, définitions, formules…).
Avec un fournisseur distant (par exemple Anthropic, Gemini ou OpenAI), le contenu transmis pour la génération quitte ta machine. Un fournisseur local comme Ollama évite cet envoi par Nemo.

```bash
# Configurer un provider (exemple avec Ollama local)
nemo config providers add ollama-local --kind ollama --model llama3.2 --default

# Préparer le paquet (assemble les sources approuvées)
nemo digest prepare

# Estimer le coût avant génération
nemo digest estimate

# Lancer la génération
nemo digest run

# Suivre la progression
nemo digest runs show
```

---

## 8. Réviser et adopter

Le digest généré est en état `needs_review` jusqu'à ta validation humaine.

```bash
# Ouvrir la revue interactive
nemo iter start digest --run <run-ref>

# Approuver / rejeter / corriger des éléments
nemo review <run-ref>
nemo review <run-ref> approve <item-id>
nemo review <run-ref> reject <item-id> --reason "hors sujet"
nemo review <run-ref> edit <item-id> --content "Contenu corrigé"

# Adopter le digest (génère une note Markdown versionnée)
nemo review <run-ref> adopt
```

---

## 9. Créer des quiz

```bash
# Générer des questions depuis le digest adopté
nemo questions generate --session <session-ref>

# Lancer un quiz interactif dans le terminal
nemo quiz start

# Ou lancer le quiz dans le navigateur (loopback par défaut)
nemo quiz web
# Puis ouvrir l'URL affichée dans ton navigateur
```

---

## 10. Exporter en PDF

> **Prérequis :** [Typst](https://typst.app) installé et accessible dans `PATH`.

```bash
# Voir les éléments disponibles pour l'export
nemo build list-elements <session-ref>

# Générer un PDF du support de cours
nemo build <session-ref> --format pdf --output support-graphes.pdf

# Générer un PDF en format examen
nemo build <session-ref> --format pdf --profile exam --output examen.pdf --open
```

---

## 11. Concepts clés

| Concept | Description |
|---------|-------------|
| **Vault** | Répertoire de données Nemo. Contient la base SQLite, les fichiers importés, les artefacts. |
| **Référence** | Identifiant court stable (ex. `s1`, `c3`) pour accéder à une entité. |
| **Run** | Exécution d'un traitement (transcription, digest…). Immuable une fois terminé. |
| **Révision** | Version d'une correction humaine. Les révisions s'accumulent sans écraser les précédentes. |
| **Digest** | Résumé structuré généré par un LLM à partir des sources approuvées d'une séance. |
| **Adoption** | Action qui valide un digest révisé et crée une note Markdown indexée. |
| **Provider** | Profil de configuration d'un fournisseur LLM. Plusieurs providers peuvent coexister. |

---

## Besoin d'aide ?

- 📖 [Référence CLI complète](./cli-reference.md)
- 🐛 [Signaler un bug](https://github.com/Dasero197/nemo/issues)
- 💬 [Discussions](https://github.com/Dasero197/nemo/discussions)
