# Workflow d'implémentation Nemo — patch par patch

## Rôles et boucle de travail

1. Le contrat NEMO v1.0 et les décisions RETENU / À MESURER / REPORTÉ fixent le comportement attendu. Le patch 004 ajoute le cycle de vie persistant des jobs et runs ; il ne déclenche aucun moteur ASR/OCR/LLM.
2. Chaque patch a un périmètre étroit et une branche Git dédiée (pas de branche par cours ou séance).
3. Le développeur exécute les scripts localement sur Fedora (environnement courant) ou Ubuntu avec Rust installé.
4. Il transmet le rapport Git, les sorties de `cargo check`, Clippy et tests, ainsi que tout échec intégral.
5. Le patch suivant n'est préparé qu'après analyse des résultats et résolution des régressions bloquantes.

## Premier setup Git

Le workspace remis est un dossier source, pas un dépôt Git initialisé. À l'extraction :

```bash
git init
git add .
git commit -m "chore: bootstrap Nemo Phase 0 workspace"
git branch -M main
```

La copie du contrat jointe est `docs/specification/Nemo_Specification_Implementation_v1.0.md`.

## Contrôles locaux

```bash
./scripts/bootstrap-check.sh
cargo generate-lockfile       # une fois, produit Cargo.lock pour la plateforme ; le committer
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
./scripts/patch-report.sh
```

`verify.sh` exécute :

1. contrôle de format Rust avec `cargo fmt --all -- --check`, sauf si `NEMO_SKIP_FORMAT=1` ;
2. `cargo check` workspace, tous targets/features ;
3. Clippy strict (`-D warnings`) ;
4. tests de tous les crates ;
5. génération de documentation sans avertissements.

Le workflow patch par patch utilise `NEMO_SKIP_FORMAT=1` pour ne pas réécrire la présentation du code. Le formatage est une opération séparée et explicite, jamais une conséquence de l'application ou de la clôture d'un patch.

Les contrôles système spécialisés ne déclenchent pas de traitements audio, OCR ou LLM.

## Démarrer un patch suivant

Après le commit de base et avec un arbre propre :

```bash
./scripts/git-new-patch.sh <slug>
```

Le script crée `patch/<slug>`. N'utilise pas une branche par séance/cours. Un seul vault et une seule base SQLite active restent la source de vérité.

## Terminer un patch

```bash
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
./scripts/patch-report.sh
./scripts/git-finish-patch.sh "feat(scope): description"
```

`git-finish-patch.sh` relance les contrôles sans formatage automatique, vérifie le diff et crée un commit avec le message fourni après confirmation. Si un contrôle échoue, il s'arrête sans committer.

## Rapport à transmettre dans la conversation

Copie-colle le contenu complet de `patch-report.txt` généré par `patch-report.sh`. En cas de test en échec, ajoute la commande et toute la sortie d'erreur, notamment la première erreur de compilation (les erreurs suivantes peuvent n'être que des conséquences).

Inclure également :

```bash
git status --short
git log -1 --oneline
rustc --version
cargo --version
```

Ne modifie pas manuellement `Cargo.lock` pour résoudre un problème de dépendance. On examine le graphe et les contraintes avant de changer une version.

## Politique de commit

- Un patch = un objectif principal.
- Ne jamais committer `.env`, clés, données réelles, audio, PDF de cours ou `.nemo/`.
- Les migrations appliquées ne sont pas réécrites : ajouter `0002_...sql`, etc.
- Pas de rebase destructif ou de reset dur sans sauvegarde et consigne explicite.
- Ne pas merger si la CI ou un contrôle requis échoue.


## Patch 005 — fondation audio locale

Ce patch introduit `nemo-media`, un adaptateur FFmpeg/FFprobe derrière le port `AudioEngine` de `nemo-core`. Il expose l'inspection des flux et la normalisation non destructive vers WAV PCM signé 16 bits, mono, 16 kHz. Les sorties sont rangées par run dans `derived/audio/`, accompagnées d'un manifeste versionné et ignorées par Git.

Commandes livrées :

```bash
nemo audio inspect <resource-ref>
nemo audio normalize <resource-ref>
```

Les exécutables `ffmpeg` et `ffprobe` doivent être dans `PATH`. `nemo doctor` signale leur présence ou leur absence. Le Patch 005 ne réalise ni capture micro CPAL, ni débruitage ; la transcription Whisper est introduite séparément dans le Patch 006.


## Patch 006 — POC de transcription Whisper.cpp

Le patch 006 introduit le port `TranscriptionEngine` dans `nemo-core`, le crate adaptateur externe `nemo-asr`, la composition de la transcription dans `nemo-app` et `nemo transcribe` dans la CLI. Il ne télécharge ni binaire ni modèle automatiquement. `scripts/install-whisper.cpp.sh` construit la version upstream épinglée ; `scripts/download-whisper-model.sh` télécharge explicitement un modèle GGML pris en charge.

Les tests de `nemo-asr` utilisent un exécutable simulé : ils ne téléchargent pas de poids et ne prétendent pas mesurer la qualité/performance ASR. Après les contrôles automatisés, comparer `base` et `small-q5_1` sur des extraits autorisés représentatifs, conserver une transcription de référence corrigée, mesurer le RTF et relever la mémoire sur la machine cible. Ne pas fixer un modèle par défaut avant ces mesures.


## Patch 007 — contexte et lexique Whisper

Le patch 007 ajoute un contexte initial et un lexique technique facultatifs à `nemo transcribe`. Les limites sont validées avant l'exécution ; le prompt effectivement transmis est conservé dans l'artefact canonique. Le fichier de lexique est UTF-8, un terme par ligne.

## Patch 008 — progression d'exécution

Le patch 008 ajoute `ExecutionProgress` dans `nemo-core`. Les adaptateurs publient les pourcentages réellement fournis par FFmpeg/Whisper et des événements d'activité lorsqu'aucun pourcentage fiable n'existe. Les événements sont visibles dans le terminal ou en NDJSON sur `stderr`; les pourcentages mesurés sont persistés dans les jobs.

## Patch 009 — révisions de transcription

Le patch 009 ajoute `nemo transcript edit <JOB_REF> <RUN_REF>`. Chaque enregistrement crée un JSON de révision immuable et approuvé, chaîné à la révision précédente. Le transcript brut, les horodatages, le nombre/l'ordre des segments et les métadonnées locuteur/confiance restent protégés. La recherche FTS5 utilise la dernière révision approuvée.

La clôture de ce patch exige le test du cycle complet (édition, persistance, rechargement, chaînage, rejet d'un brouillon obsolète et immutabilité du brut), puis `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` et le rapport Git. Elle ne signifie pas que toute la Phase 2 est terminée : la capture CPAL, les benchmarks ASR et l'évaluation du débruitage restent ouverts.

## Consultation et export des transcriptions

Après `nemo transcribe`, relever les références du job et du run dans le résumé ou
avec `nemo jobs show <job-ref>`. La CLI permet ensuite de consulter la version
courante (dernière révision approuvée si elle existe, sinon source brute) et de
l'exporter en texte, SRT, WebVTT ou JSON :

```bash
nemo transcript show <job-ref> <run-ref>
nemo transcript show <job-ref> <run-ref> --format srt --output cours.srt
nemo transcript show <job-ref> <run-ref> --format vtt --output cours.vtt
nemo --json transcript show <job-ref> <run-ref>
```

L'export vers un chemin refuse l'écrasement d'un fichier existant.


## État fonctionnel en novembre 2026

- Patch 012 : extraction PDF native par page, OCR Tesseract opt-in sur pages sans texte natif.
- Patch 013 : première préparation persistée d'un paquet de contexte PDF traçable (`nemo digest prepare`).
- Patch 014 : paquet de contexte v2, ajout des fichiers texte et des seules transcriptions approuvées, collecte des termes de lexique mémorisés et exclusions explicites par ressource. Aucun appel LLM n'est encore effectué.
- Patchs 015–017 : contrat LLM, registre multi-provider et adaptateurs HTTP Anthropic, Gemini, OpenAI-compatible, Ollama et llama.cpp.
- Patch 018 : `nemo digest run`, job/run immuable, requête et réponse brute auditées, validation locale des preuves.
- Patchs 019/019a : defaults séparés du contexte courant, résolution des choix uniques et sélection implicite de la séance/cours.
- Patch 020 : revue humaine append-only des éléments, corrections qui repassent en attente, approbation/rejet et adoption Markdown versionnée limitée aux éléments approuvés.
- Patch 027 : `nemo runs diff`, comparaison des éléments par ID et mesure déterministe de la couverture des sources entre deux générations réussies.
- Étapes restantes pour Phase 4 après le patch 027 : coffre keyring/Secret Service, test de connectivité provider et gestion des topics (taxonomie, alias, relations et suggestions soumises à revue).
