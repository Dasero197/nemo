# NEMO
## Spécification fonctionnelle et dossier de conception technique

**Version :** 1.1 — baseline de conception fonctionnelle et technique
**Date :** 17 novembre 2026
**Statut :** document de conception ; les fonctions livrées et les commandes disponibles sont décrites dans le code et la documentation d'utilisation  
**Produit :** Nemo (nom de travail ; NNemo reste une solution de repli si le nom ou le binaire est déjà occupé)

---

## Sommaire

0. Comment lire et utiliser ce document  
1. Vision du produit  
2. Utilisateurs, environnement et contraintes matérielles  
3. Vocabulaire et modèle conceptuel  
4. Parcours utilisateur  
5. Interface CLI proposée  
6. Architecture logicielle cible  
7. Modèle de données initial  
8. Dépendances et briques externes  
9. Organisation des fichiers et Git  
10. Quiz, progression et répétition espacée  
11. Gestion académique — phase ultérieure  
12. Sécurité, confidentialité et robustesse  
13. Commande `doctor` et diagnostic du poste  
14. Tests et critères d'acceptation  
15. Plan d'implémentation par incréments  
16. Risques et mesures de réduction  
17. Décisions encore ouvertes  
18. Politique IA/déterministe et orchestration intelligente  
19. Références techniques  
Annexes A à D — démonstration, contrats, exemples CLI et règles d'implémentation

---

## 0. Comment lire et utiliser ce document

Ce document conserve la baseline de conception et les évolutions envisagées.
Il n'est pas un inventaire de l'état publié : certaines commandes ou fonctions
décrites ici peuvent ne pas être livrées, et des choix peuvent avoir évolué.
Pour l'état actuel, consulter le [guide de démarrage](../getting-started.md),
la [référence CLI](../cli-reference.md) et les documents fonctionnels reliés
depuis l'[index de la documentation](../README.md).

Trois statuts sont utilisés :

- **RETENU** : décision de conception à respecter, sauf décision explicite de révision.
- **À MESURER** : choix technique qui dépend de tests sur la machine et des supports de cours réels. Ne pas le figer sur la base d'une supposition.
- **REPORTÉ** : fonction prévue à terme, mais hors du premier produit utilisable.

Le but n'est pas de développer un « système d'exploitation académique » dès la première version. Le but est de livrer tôt un flux de travail personnel fiable, puis de l'étendre sans devoir réécrire les données ni les fondations.

## 1. Vision du produit

Nemo est un assistant académique **local-first**, piloté d'abord par une interface en ligne de commande Rust, qui aide à organiser les cours, transformer les supports en connaissances exploitables et préparer les révisions. Il doit rester utilisable sans Obsidian, Anki, un compte cloud ou un modèle propriétaire. Ces outils peuvent être des destinations d'export ou des fournisseurs optionnels, jamais des dépendances obligatoires du produit.

### 1.1 Deux axes fonctionnels

**Axe A — Gestion des cours et apprentissage (priorité absolue)**

- Organiser les années académiques, matières/modules et séances de cours.
- Enregistrer une séance ou importer un audio existant, notamment un fichier M4A provenant de l'iPhone.
- Ajouter les documents du professeur, les exercices, les images, les supports et éventuellement des scans personnels.
- Extraire le texte, transcrire les audios, conserver les horodatages et relier chaque résultat à ses sources.
- Préparer un dossier d'entrée pour un LLM local ou distant, puis produire des notes structurées, synthèses, fiches, cartes de révision et QCM.
- Permettre la correction humaine des transcriptions et productions IA avant leur adoption.
- Réviser depuis le terminal ou une interface web locale, suivre les réponses et cibler les notions insuffisamment maîtrisées.
- Exporter en Markdown, PDF, CSV/TSV pour Anki, et Markdown compatible Obsidian.

**Axe B — Gestion académique personnelle (phase ultérieure)**

- Devoirs, TP, projets, examens, échéances et documents académiques.
- Notes/résultats et suivi de progression.
- Vue quotidienne « où j'en suis / que reste-t-il / quelle est la prochaine action ? ».
- Historique de travail et éventuellement suivi du temps.

**RETENU :** l'axe A est la première cible de livraison. L'axe B ne doit pas retarder le parcours cours → révision.

### 1.2 Principes non négociables

1. **Les originaux ne sont jamais détruits ou modifiés par les pipelines.** Un audio bruité reste disponible ; tout filtrage crée une dérivation.
2. **Les résultats générés sont traçables.** Une note, une carte ou une question doit pouvoir renvoyer au document/page ou au segment audio qui l'étaye.
3. **L'humain garde le dernier mot.** Les sorties IA sont des propositions. Une correction manuelle approuvée ne doit pas être écrasée silencieusement lors d'une nouvelle génération.
4. **Le cœur n'exige pas d'IA.** Navigation, recherche textuelle, états, échéances, calcul des scores et correction des QCM sont déterministes.
5. **Les fonctions coûteuses sont explicites.** Transcription, OCR, génération LLM et sauvegardes longues affichent leur cible, leur état et leur progression.
6. **Pas de daemon obligatoire en v1.** Les commandes foreground avec suivi d'état suffisent au départ ; un exécuteur de jobs détaché pourra venir ensuite.
7. **Pas de branches Git par séance en v1.** Les séances sont isolées par dossiers et états, et non par branches contenant une base SQLite divergente.
8. **Pas de difficulté comme axe central du QCM.** La sélection est fondée sur cours, thèmes, récence, erreurs et répétitions ; le niveau de difficulté n'est pas une dimension de classement v1.
9. **Déterministe d'abord, IA en renfort.** Toutes les fonctions non-Digest doivent rester pleinement utilisables sans modèle IA. L'IA peut enrichir, classer, rapprocher, proposer ou organiser, mais elle ne devient jamais une dépendance obligatoire du parcours.
10. **Le digest est la seule exception fonctionnelle.** La synthèse sémantique structurée d'un ensemble de sources est une opération IA ; si aucun fournisseur n'est disponible, Nemo conserve les sources et leurs extractions mais signale clairement que le digest n'a pas été produit.
11. **L'IA propose, Nemo contrôle.** Les suggestions IA passent par des contrats structurés, des références vérifiables et, selon leur impact, une approbation humaine. Elles ne remplacent jamais les règles métier ou la correction déterministe.

## 2. Utilisateurs, environnement et contraintes matérielles

### 2.1 Utilisateur cible initial

Un utilisateur unique, développeur full-stack, étudiant en master orienté données/IA, travaillant principalement en français, avec des ressources de cours parfois en anglais et éventuellement en portugais. Les cours comportent des explications orales, du vocabulaire spécialisé, des formules, des schémas, des PDF et des exercices.

### 2.2 Machine de référence

- HP EliteBook 850 G5.
- Intel Core i5-8250U, 4 cœurs / 8 threads, génération 8.
- 32 Go RAM.
- Intel UHD 620, sans GPU NVIDIA dédié.
- Ubuntu 24.04, environnement GNOME/Wayland.
- Stockage interne NVMe 512 Go, avec possibilité de sauvegarde externe.

**Conséquence :** la mémoire permet d'expérimenter certains modèles de quelques milliards de paramètres, mais le CPU est le facteur limitant des traitements IA soutenus. Ne jamais promettre qu'un modèle sera « rapide » avant mesure sur cette machine.

### 2.3 Contraintes de conception

- Le fonctionnement sans connexion Internet doit rester possible pour les données locales, la recherche, les exports déjà installés et les modèles déjà téléchargés.
- Le téléchargement initial des poids des modèles et les appels à un fournisseur distant nécessitent évidemment un réseau.
- Les enregistrements de cours peuvent être volumineux. Le disque de données doit pouvoir être déplacé ou sauvegardé séparément du binaire et de la configuration utilisateur.
- L'application ne doit pas être dépendante d'un seul LLM, d'un seul fournisseur d'API, d'un seul logiciel de notes ou d'un seul lecteur PDF.
- Les règles concernant l'enregistrement des cours, l'autorisation du professeur et les données de tiers doivent être respectées par l'utilisateur. Nemo doit afficher un rappel avant une première capture, sans prétendre décider de la légalité à sa place.

## 3. Vocabulaire et modèle conceptuel

Le domaine doit distinguer clairement les concepts suivants.

| Concept | Définition | Exemple |
|---|---|---|
| Année académique | Période académique configurable | 2026-2027 |
| Cours / matière | Unité d'enseignement durable | Apprentissage automatique |
| Séance | Une rencontre/cours particulier à une date donnée | Cours du 06/11/2026 |
| Ressource | Un fichier ou support importé une seule fois | Diaporama PDF, enregistrement M4A, exercice |
| Association séance-ressource | Lien entre une ressource et une ou plusieurs séances | Le même polycopié lié à 3 séances |
| Source | Provenance intellectuelle du contenu | Professeur, support officiel, note personnelle |
| Modalité | Format matériel | Audio, PDF, image, texte |
| Traitement / job | Opération calculée sur les sources | Transcription, OCR, génération de digest |
| Run | Exécution immuable d'un traitement | Transcription Whisper small Q5 d'une ressource |
| Digest | Résultat structuré et versionné de compréhension du cours | Résumé, sections, définitions, formules, QCM |
| Thème | Étiquette de contenu, enrichissable | Régression, régularisation L2 |
| Quiz | Session de révision composée de questions | 10 questions sur la régression |
| Tentative / réponse | Historique de réponse de l'utilisateur | Question 3, réponse B, incorrecte |
| Tâche académique | Action avec échéance ou état | Rendre le TP avant le 20/11 |

**RETENU :** « cours » désigne la matière/module ; « séance » désigne une occurrence de cours. Ne pas employer le même mot pour les deux dans le domaine ou l'API.

La ressource est indépendante de la séance : une ressource peut être liée à plusieurs séances et une séance peut recevoir plusieurs ressources. Une même ressource ne doit pas être copiée physiquement à chaque liaison.

Les deux classifications suivantes sont distinctes :

- `source_kind` : `professor_lecture`, `professor_material`, `exercise`, `lab_report`, `personal_note`, `external_reference`, `other` ;
- `media_kind` : `audio`, `pdf`, `image`, `document`, `text`, `other`.

Le fait qu'un fichier soit un audio ne signifie pas que sa provenance est « enregistrement du professeur ». Il faut préserver ces deux dimensions séparément.

## 4. Parcours utilisateur (user flows)

### 4.1 Premier démarrage

1. Après installation, `nemo doctor` inspecte les outils externes depuis le catalogue `nemo-deps`, même sans vault ; il reste en lecture seule et ne teste pas la connectivité des fournisseurs distants.
2. `nemo deps list` affiche les méthodes de résolution disponibles ; `nemo deps tools install --needed` prépare les dépendances requises et leurs prérequis, tandis que `--all` ajoute les dépendances optionnelles.
3. `nemo setup` crée ou configure le vault et propose le fuseau horaire ; `nemo init --vault PATH` permet une initialisation explicite. Si un vault existe, `nemo doctor` ajoute ses contrôles de persistance.
4. Les fournisseurs IA sont configurés séparément. Aucun secret n'est écrit en clair dans le fichier TOML du vault.
5. L'utilisateur peut créer une année académique et ses premiers cours.

### 4.2 Créer un cours et une séance

1. `nemo course new "Apprentissage automatique"` crée un cours dans l'année sélectionnée.
2. `nemo session new --course <cours> [--date YYYY-MM-DD]` crée une séance.
3. L'identifiant interne est stable (UUIDv7 ou ULID). L'identifiant court n'est qu'un alias lisible.
4. Le chemin de séance utilise une date et un identifiant court, par exemple `2026-11-06_k4p9x2`. Le titre peut changer sans renommer l'identifiant ou casser les liens.
5. `nemo context use <ref>` sélectionne le cours/la séance active pour les commandes suivantes.

### 4.3 Importer un support

1. `nemo ingest add <chemin> --source professor_material` détecte le type de fichier par signature/MIME autant que possible, et non seulement par extension. La provenance `exercise` (énoncé/support de TP) est distincte de `lab_report` (compte rendu/résultats de TP) afin que les deux soient transmis séparément au digest.
2. `nemo ingest add --upload --source <source> [--session <ref>|--course <ref>]` remplace le chemin local par un transfert depuis un appareil du réseau local. Le terminal affiche une URL temporaire et un QR avec jeton à usage unique ; la page web propose seulement de choisir et transférer un fichier (tous formats, y compris les enregistrements audio), sans choix de provenance. Le transfert est unique, borné à 512 Mio, expiré au bout de 15 minutes et le serveur s'arrête dès sa réception ; Nemo reprend alors l'import normal et inspecte la signature du contenu.
3. L'utilisateur confirme le cours/séance cible si elle n'est pas déterminée explicitement.
4. Nemo conserve le nom d'origine, la taille, la date connue, l'empreinte SHA-256 et les métadonnées disponibles.
5. La ressource est stockée dans la bibliothèque du cours et liée à la ou aux séances choisies.
6. Si plusieurs séances sont concernées, l'utilisateur peut les sélectionner en une fois ou exécuter `doc link` plus tard.
7. L'import ne déclenche pas un OCR ou une génération LLM coûteuse sans consentement explicite ou option de configuration.
8. Si `--session` est absent et qu'aucun contexte courant fiable n'existe, l'assistant interactif propose explicitement : créer une nouvelle séance, choisir une séance existante ou importer seulement dans la bibliothèque du cours. Il n'invente jamais la cible.
9. En mode non interactif (`--no-interactive`), toutes les informations nécessaires doivent être fournies par options ; sinon la commande échoue avec une suggestion de syntaxe.
10. `source_kind` est donné par l'utilisateur ou la commande ; les tags de contenu (`topics`) sont un axe distinct et peuvent être enrichis plus tard par l'IA.

### 4.4 Enregistrer un cours en direct

1. `nemo ingest record --session <ref>` démarre une capture CPAL après affichage du périphérique, du format, du cours et de la séance.
2. Le flux audio est écrit continuellement sur disque via une file bornée et un thread d'écriture ; le callback audio ne doit pas effectuer d'opérations disque bloquantes.
3. L'interface affiche durée, état, niveau/indicateur audio si disponible, pause, reprise et arrêt.
4. Le fichier est d'abord écrit sous un nom temporaire `.partial`. À l'arrêt normal, le fichier est finalisé, ses métadonnées sont enregistrées et l'empreinte est calculée.
5. Au démarrage suivant, Nemo détecte les captures `.partial` et propose de les récupérer plutôt que de les supprimer.
6. La capture en direct sur PC est distincte de l'import d'un fichier M4A enregistré sur iPhone.

### 4.5 Transcrire un audio importé ou enregistré

1. `nemo transcribe <session|resource>` résout la ressource audio et son cours propriétaire, indépendamment du contexte actif, puis vérifie l'empreinte de l'original.
2. L'original audio reste immuable. Les profils `minimal`, `speech` et `lecture-room` créent chacun une dérivation indépendante depuis cet original ; une dérivation normalisée n'est jamais retraitée en chaîne.
3. Un préambule facultatif de bruit (5, 10, 15 ou 20 secondes) peut être déclaré à l'import ou capturé avant le cours. Il reste dans l'original et dans la dérivation ; FFmpeg l'analyse pour apprendre le profil de bruit, sans le couper ni décaler les timestamps.
4. La langue effective est unique pour chaque run Whisper : défaut global Nemo, puis profil du cours, puis option explicite de l'exécution. Pour une séance bilingue, l'utilisateur choisit la langue prioritaire ; le modèle multilingue peut reconnaître des mots d'une autre langue, mais Nemo ne transmet pas une liste de langues au CLI Whisper.
5. Le prompt initial et le lexique du cours sont complétés par les options de l'exécution, sauf remplacement explicite. Ils orientent la reconnaissance sans autoriser l'invention d'un terme absent de l'audio.
6. Le run conserve la configuration effective, la version moteur, les empreintes du modèle et du WAV normalisé, le manifeste et la sortie JSON brute. Les runs et sources ne sont jamais écrasés.
7. Les anomalies locales d'un segment (offsets absents/invalides, durée nulle ou négative, désordre, texte absent/non textuel ou contenant des caractères de contrôle) sont isolées dans les diagnostics avec le texte original lorsqu'il est disponible. Les boucles de décodage avérées sont raccourcies ou retirées, les défauts probables mis en attente de décision, avec une limite globale ; leur texte reste en quarantaine. Le parseur borne l'adoption à 250 000 segments et signale les segments supplémentaires.
8. `nemo transcript recover <job>` crée un run de récupération à partir du JSON brut vérifiable d'un job échoué/interrompu sans relancer Whisper. Une sortie JSON globale illisible ou tronquée reste une erreur nécessitant une inspection manuelle ; le fichier brut est conservé.
9. `nemo transcript edit <resource>` permet de modifier texte, timestamps, intervenant et confiance, ainsi que d'ajouter, supprimer, fusionner, diviser et réordonner des segments. Une liste vide peut être approuvée. Les débuts doivent être chronologiques, les intervalles strictement positifs et les fins dans la durée audio connue ; les chevauchements restent permis.
10. La validation canonique est commune aux sorties ASR, aux brouillons édités et aux révisions relues : texte non vide pour chaque segment retenu, pas de caractères de contrôle non blancs dans le texte, aucun caractère de contrôle dans le libellé d'intervenant, confiance finie dans `[0, 1]`, identifiants et métadonnées de révision cohérents. Une correction crée une révision immuable chaînée à la précédente ; le JSON brut et les révisions antérieures restent intacts.
11. Les lectures de JSON Whisper, de transcript et de révision sont bornées à 64 Mio ; les documents de travail externes persistants sont soumis à la même limite et les champs de segment inconnus sont refusés. Éditer, enregistrer ou fermer un éditeur ne vaut jamais validation : seule une commande explicite relit le document et crée une révision immuable. La préparation du contexte Digest conserve une limite spécifique de 32 Mio pour le transcript source. Les révisions d'un run sont verrouillées pendant leur création afin d'éviter deux branches partageant le même parent. Avant toute révision humaine, la recherche peut exposer la sortie ASR avec son état de revue ; dès qu'une révision approuvée existe, son contenu remplace celui du brut dans l'entrée FTS du run.
12. Les traitements restent locaux, affichent la progression et réutilisent les artefacts validés lorsqu'une reprise est possible. Une erreur de validation isolée ne doit pas déclencher une nouvelle inférence Whisper.

### 4.6 Extraire le texte et faire l'OCR

1. `nemo extract <resource>` commence par rechercher le texte natif dans le document.
2. Pour un PDF mixte, les pages contenant déjà du texte sont extraites et les pages image sont candidates à l'OCR.
3. Les images et scans sont OCRisés seulement à la demande ou selon une option explicite.
4. Le résultat conserve le numéro de page, les blocs, la langue, la confiance si disponible et la provenance.
5. Pour une page mêlant texte natif et texte incorporé dans une image, le texte natif est gardé ; Nemo peut ensuite OCRiser les zones image pertinentes ou une dérivation de page, puis fusionner les résultats en évitant les doublons. Une page qui contient quelques caractères natifs n'est pas automatiquement considérée comme entièrement exploitable.
6. L'OCR ne doit jamais remplacer le texte natif extrait. Les blocs natifs et OCR restent identifiables et peuvent coexister si le rapprochement/dédoublonnage est incertain.
7. Les tableaux, formules, schémas, captures d'écran et écritures manuscrites peuvent être mal reconnus. Nemo conserve le support original et signale les pages qui nécessitent une vérification visuelle.
8. Les scans de notes manuscrites peuvent être attachés à la séance ; l'OCR manuscrit n'est pas une promesse du MVP.

### 4.7 Construire le paquet de contexte pour l'IA

1. `nemo digest prepare <session>` réunit les transcriptions approuvées, les textes extraits, les documents liés et le lexique pertinent.
2. Chaque extrait est accompagné de son `source_id`, de son type de source et de son intervalle (timestamps ou page/section).
3. Le paquet est découpé en segments adaptés à la fenêtre de contexte du fournisseur. Les segments sont identifiables et reproductibles.
4. L'utilisateur voit les sources incluses et peut exclure une ressource ou une transcription non corrigée.
5. Les contenus personnels/du professeur ne sont envoyés à aucun service distant tant que l'utilisateur n'a pas explicitement sélectionné un fournisseur distant et lancé la génération.

### 4.8 Générer, vérifier et approuver un digest

1. `nemo digest run <session> --provider <provider> --model <model>` lance la génération.
2. La réponse doit satisfaire un schéma JSON versionné. Une réponse invalide est conservée dans le journal technique mais n'est pas adoptée comme digest exploitable.
3. La génération peut s'effectuer en plusieurs passes : extraction locale par segment, fusion, puis contrôle de couverture par rapport aux sources.
4. Les éléments produits contiennent des références vers les sources, pages ou timestamps.
5. Les contradictions entre supports et cours oraux sont signalées, jamais silencieusement arbitrées. Les propos du professeur, les supports officiels et les notes personnelles gardent leurs provenances respectives.
6. Les incertitudes et affirmations insuffisamment soutenues sont signalées.
7. L'utilisateur ouvre `nemo review <run>` et approuve, corrige ou rejette les éléments.
8. Une correction approuvée est prioritaire et reste intacte lors d'une nouvelle génération. Une nouvelle génération crée un nouveau run et propose un diff, elle ne remplace pas l'ancien.
9. Digest v2 ajoute les finalités `memorize`, `understand`, `apply`, `revise`, `prepare_exam`, une importance `essential`, `important` ou `supplementary`, et des représentations facultatives `compact` / `detailed`. Le contenu canonique reste la référence et toute affirmation demeure sourcée.
10. Les nouveaux types `essential_point`, `comprehension_question`, `application`, `key_command`, `comparison`, `exam_guidance` et `revision_checklist` rendent explicites des contenus auparavant difficiles à classer. Les digests v1 demeurent lisibles ; aucune migration destructive n'est effectuée.

### 4.9 Réviser

1. `nemo quiz --course <ref> [--topic <topic>] --count 5` sélectionne un pool de questions.
2. Le système propose une session de 5 ou 10 questions selon le volume disponible ; l'utilisateur peut demander un nombre différent.
3. Les QCM mono-réponse et multi-sélection sont possibles ; la règle de correction est explicite dans la question.
4. La correction est déterministe à partir de la clé approuvée ; le LLM n'est pas appelé pour décider si une option est correcte.
5. Nemo enregistre chaque réponse, les choix, la correction, le temps passé, la date, la version de la question et ses références.
6. Les questions signalées comme douteuses sont retirées du pool actif jusqu'à revue.
7. Les prochaines sessions privilégient les thèmes erronés ou anciens, sans répéter aveuglément toutes les erreurs à chaque session.
8. Une interface web locale permet de répondre depuis le PC ou l'iPhone sur le même réseau, avec appairage explicite par QR code.
9. Le moteur de quiz fonctionne toujours sans IA : il choisit les questions dans un pool approuvé avec les filtres explicites, tags, alias, historique, récence et contraintes de diversité.
10. En mode assisté, l'IA peut interpréter une intention moins facile à exprimer en filtres exacts (ex. « mélange les notions qui relient la régularisation, le surapprentissage et la validation »), proposer des thèmes associés et composer un parcours transversal. Elle ne peut sélectionner que des questions et sources appartenant au périmètre autorisé.
11. Si le pool ne contient pas de question adaptée, l'IA peut proposer de nouvelles questions à partir des digests et preuves. Elles restent en brouillon, sont revues et approuvées avant d'entrer dans le pool actif.
12. L'IA peut aider à sélectionner et équilibrer les questions, mais elle ne corrige jamais la réponse donnée par l'utilisateur : la correction vient de la version de question approuvée.

### 4.10 Vue quotidienne et recherche

- `nemo today` affiche les cours actifs, dernières séances, jobs non terminés, ressources non traitées, révisions dues et tâches académiques proches.
- `nemo find "régularisation L2"` recherche dans les transcriptions, notes et textes extraits.
- `nemo stats` donne les résultats par cours/thème, les erreurs fréquentes et les tendances.
- `nemo stats --ai` peut produire un commentaire explicatif ou des questions ciblées, mais le calcul des statistiques reste local et déterministe.
- `nemo note attach <file> --session <ref>` rattache une photo ou un scan de notes manuscrites sans promettre leur OCR.
- `nemo open <ref>` ouvre la ressource ou la note avec l'application système ; `nemo open <ref> --editor code|zed` peut ouvrir les artefacts texte avec un éditeur configuré. Les commandes externes sont des exécutables autorisés configurés, jamais une chaîne shell arbitraire.
- Le vault et les Markdown doivent rester autonomes : l'ouverture dans VS Code, Zed, Obsidian ou un lecteur PDF est un confort, pas une dépendance.

### 4.11 Sauvegarder et restaurer

1. `nemo backup` vérifie les jobs actifs, les fichiers incomplets et l'espace disponible.
2. Il crée par défaut une sauvegarde complète cohérente de SQLite via l'API de backup SQLite et copie les ressources originales (audio, PDF, images), les dérivations utiles et les artefacts. `--exclude-media` est une option explicite de sauvegarde légère, jamais le défaut.
3. Il peut créer un commit Git des contenus textuels versionnés, mais Git ne doit pas être la seule copie des audios et de la base.
4. `nemo restore` restaure dans un dossier cible, vérifie les empreintes, applique les migrations nécessaires et reconstruit les index.
5. Une restauration doit être testée, pas simplement considérée réussie parce qu'une copie s'est terminée.

## 5. Interface CLI proposée

Le CLI est la première interface fonctionnelle et la source de vérité des opérations.

```text
nemo init [--vault PATH]
nemo doctor [--full]
nemo config show|set|provider|models
nemo models list|install|remove|test

nemo year list|new|use|show
nemo course list|new|show|rename|archive
nemo session list|new|show|rename|archive
nemo context use <course-or-session-ref>
nemo ls [--course REF] [--status STATUS]
nemo today [--ai]
nemo context show [--course REF]

nemo ingest add <PATH> --source <SOURCE_KIND> [--session REF]
nemo ingest record --session REF [--device DEVICE]
nemo doc add <PATH> --course REF [--source SOURCE_KIND]
nemo doc link <RESOURCE_REF> <SESSION_REF>...
nemo doc show|list|unlink <REF>
nemo note attach <PATH> --session REF
nemo open <REF> [--editor code|zed]

nemo transcribe <RESOURCE_OR_SESSION> [--model MODEL] [--language LANG]
nemo process <SESSION_REF> [--through extract|digest]
nemo extract <RESOURCE_OR_SESSION> [--ocr]
nemo jobs list|show|cancel|retry

nemo digest prepare <SESSION_REF>
nemo digest run <SESSION_REF> [--provider PROVIDER] [--model MODEL]
nemo review <RUN_REF>
nemo runs list|show|diff|use <RUN_REF>
nemo topics list|merge|rename|suggest|review
nemo questions list|new|review|archive
nemo collections list|new|add|remove|show

nemo quiz [--scope session|course|year|vault] [--course REF] [--topic TOPIC] [--goal TEXT] [--mode deterministic|assisted] [--count N]
nemo quiz compose --goal TEXT [--scope COURSE|YEAR|VAULT] [--mode deterministic|assisted]
nemo quiz web [--lan] [--ttl MINUTES]
nemo question report <QUESTION_REF>
nemo stats [--course REF] [--topic TOPIC] [--ai]
nemo today
nemo find <QUERY>

nemo task add|list|done|edit <...>       # phase académique ultérieure
nemo build <SESSION_REF> --format md|pdf|anki-tsv|obsidian
nemo build <SESSION_REF> --format pdf [--profile essential|understanding|practice|exam|complete]
  [--include KIND,KIND,... | --exclude KIND,KIND,...] [--detail-level compact|standard|detailed] [--theme THEME]
nemo config pdf theme list|init|validate <THEME>
nemo config pdf theme demo [THEME] [--output PATH] [--open]
nemo history status|log|diff|checkpoint|sync|restore
nemo history -- <GIT_ARGUMENTS...>
nemo backup [--exclude-media] [--verify]
nemo backup list
nemo backup verify <BACKUP_REF>
nemo restore <BACKUP_PATH> [--dry-run]
```

### 5.1 Commandes de facilitation et parcours interactif

Le CLI doit être agréable à utiliser sans obliger l'utilisateur à mémoriser tous les identifiants :

- `nemo today` ou `nemo context show` donne immédiatement la vue d'ensemble et le contexte courant.
- `nemo context use last`, `nemo context use @2`, un préfixe d'ID ou un nom unique accélère le ciblage.
- Lors d'un import interactif, Nemo propose la séance courante, les dernières séances du cours, la création d'une séance ou l'import dans la bibliothèque sans liaison immédiate.
- Les questions de confirmation sont groupées au début de l'opération, pas répétées à chaque fichier d'un lot.
- `nemo process <session>` peut exécuter les étapes déterministes disponibles (inspection, extraction native, transcription si moteur installé, OCR si demandé) puis s'arrêter avant le digest. `--through digest` demande explicitement le provider IA et déclenche le digest.
- `nemo jobs` affiche les travaux en attente/en cours/échoués ; `retry` reprend une étape sans dupliquer les artefacts valides.
- `--quiet`, `--json`, `--no-interactive` et `--yes` sont disponibles de manière cohérente pour les scripts, avec garde-fous sur les opérations destructrices.
- L'export PDF sépare la sélection pédagogique (`--profile`, `--include` ou `--exclude`), le niveau de détail (`--detail-level`) et la présentation (`--theme`). `--include` et `--exclude` sont mutuellement exclusifs ; la liste des types disponibles est calculée depuis le digest approuvé.
- `nemo history -- <arguments>` transmet directement les arguments restants à Git, depuis la racine du vault, sans interprétation par Nemo ni passage par un shell. Les commandes simplifiées Nemo restent disponibles.
- Chaque commande affiche clairement son mode (`déterministe`, `assisté IA`, `génération IA`) et la portée des éléments consultés ou envoyés.

### 5.2 Résolution de la sélection courante

- `nemo context use <ref>` met à jour le cours et/ou la séance courante dans la base locale.
- Références de confort : `last`, `@2`, préfixe d'ID, ou fragment de nom uniquement s'il est unique.
- `--course` et `--session` explicites prévalent toujours sur la sélection implicite.
- Si aucune sélection n'existe, Nemo doit demander une cible ou afficher la liste récente. Il ne choisit jamais une séance arbitraire.
- Les opérations longues indiquent toujours la cible et le nombre de sources avant de commencer.
- Les commandes destructrices (`rm`, unlink définitif, restauration qui écrase) exigent une confirmation ou une option `--yes` explicite.

## 6. Architecture logicielle cible

### 6.1 Style architectural

**RETENU :** workspace Rust multi-crates, modulaire mais sans microservices. Un binaire CLI principal et, lorsque nécessaire, un serveur HTTP local lancé à la demande. Les contrats du domaine ne dépendent pas des bibliothèques d'infrastructure.

Proposition de workspace (les noms peuvent être ajustés lors du premier `cargo new`) :

| Crate | Responsabilité | Dépend de |
|---|---|---|
| `nemo-app` | Composition de l'application, cas d'usage et orchestration | core + adaptateurs |
| `nemo-cli` | Parsing des commandes, rendu terminal, confirmations | app |
| `nemo-domain` | Entités, états, règles métier, identifiants, erreurs | aucune infrastructure |
| `nemo-core` | Ports/traits et contrats de services | domain |
| `nemo-store` | SQLite, migrations, repositories, FTS5 | core/domain |
| `nemo-vault` | Chemins, fichiers, manifests, empreintes, import/export de fichiers | core/domain |
| `nemo-media` | Capture, inspection, normalisation et découpage audio | core/domain |
| `nemo-asr` | Adaptateur Whisper/ASR, segments et timestamps | core/domain + whisper-rs optionnel |
| `nemo-denoise` | Adaptateur de réduction du bruit | core/domain + moteur optionnel |
| `nemo-docs` | Extraction PDF/texte, OCR, extraction pages/blocs | core/domain + outils optionnels |
| `nemo-llm` | Abstraction fournisseurs, prompts, schémas et validation | core/domain + reqwest/serde |
| `nemo-quiz` | Sélection, correction, planification de révision | core/domain |
| `nemo-export` | Modèle documentaire normalisé, Markdown, Typst/PDF et formats d'échange ; kit de composants de template | nemo-llm (types de digest), sans accès au stockage |
| `nemo-web` | Serveur local et API de quiz/revue | app + axum |

Le modèle documentaire est construit uniquement à partir des éléments explicitement approuvés par la dernière révision de revue. Le catalogue dynamique ne montre que les catégories présentes et approuvées. Les profils `essential`, `understanding`, `practice`, `exam` et `complete` sélectionnent des catégories ; `--include` remplace le profil et `--exclude` retire des catégories du profil. Ces filtres sont mutuellement exclusifs. `--detail-level compact|standard|detailed` choisit une représentation facultative sans supprimer le contenu canonique. Le modèle normalisé conserve toujours la provenance. Voir [docs/pdf-export.md](../pdf-export.md).

Ne pas créer tous les crates le premier jour. Créer d'abord `domain`, `core`, `store`, `vault`, `app`, `cli`. Les adaptateurs spécialisés arrivent quand leur contrat est clair. Le but est de permettre le remplacement d'un moteur sans propager ses types dans le domaine.

### 6.2 Ports recommandés

```rust
trait TranscriptionEngine {
    fn id(&self) -> EngineId;
    fn capabilities(&self) -> TranscriptionCapabilities;
    async fn transcribe(&self, input: AudioInput, options: TranscriptionOptions)
        -> Result<TranscriptionOutput>;
}

trait NoiseReducer {
    fn id(&self) -> EngineId;
    async fn enhance(&self, input: AudioInput, options: DenoiseOptions)
        -> Result<EnhancedAudio>;
}

trait DocumentExtractor {
    async fn extract(&self, input: SourceFile, options: ExtractionOptions)
        -> Result<ExtractionOutput>;
}

trait LlmProvider {
    fn id(&self) -> ProviderId;
    async fn generate_structured(&self, request: StructuredRequest)
        -> Result<StructuredResponse>;
}
```

Ces signatures sont illustratives : la forme finale doit tenir compte de la durée de vie des buffers, des appels bloquants du moteur natif et de la compatibilité `Send`/`Sync`. Une bibliothèque CPU synchrone ne doit pas bloquer l'exécuteur Tokio. Les traitements natifs longs seront exécutés dans un worker dédié ou via `spawn_blocking`.

### 6.2.1 Ports pour l'assistance IA facultative

En plus du port de génération, garder les contrats séparés :

```rust
trait EmbeddingModel {
    fn id(&self) -> ModelId;
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

trait SemanticAssistant {
    async fn plan_quiz(&self, request: QuizIntent, candidates: CandidateSet)
        -> Result<QuizPlanProposal>;
    async fn suggest_topics(&self, context: TopicContext)
        -> Result<Vec<TopicSuggestion>>;
    async fn classify(&self, request: ClassificationRequest)
        -> Result<ClassificationProposal>;
}
```

Ces ports sont optionnels et ne sont pas des dépendances du domaine. Le plan renvoyé par une assistance doit référencer les identifiants de candidats fournis ; le validateur rejette tout identifiant inconnu ou hors périmètre. Une suggestion de nouvelle question est un brouillon distinct d'une question approuvée.

### 6.3 Composants et flux de données

```text
CLI / Web local
      |
Use cases (nemo-app)
      |
Domain + Ports (nemo-domain / nemo-core)
      |
+-----+-----------+------------+-------------+
| SQLite/FTS5    | Vault      | Media/ASR   | LLM/Docs   |
| jobs, quiz     | fichiers   | Whisper     | OCR/API    |
+----------------+------------+-------------+------------+
      |
Artifacts versionnés + événements utilisateur + sauvegarde
```

Le serveur web ne doit pas posséder une logique parallèle de quiz : il appelle les mêmes cas d'usage que le CLI.

## 7. Modèle de données initial

Tables proposées, à confirmer par migration et tests d'intégrité :

- `academic_years(id, label, start_date, end_date, timezone, is_active)`
- `courses(id, academic_year_id, name, slug, status, created_at, updated_at)`
- `sessions(id, course_id, session_date, title, status, summary, created_at, updated_at)`
- `materials(id, course_id, source_kind, media_kind, original_name, stored_path, sha256, size_bytes, metadata_json, created_at)`
- `session_materials(session_id, material_id, role, linked_at)` — clé unique composite
- `processing_jobs(id, target_type, target_id, job_type, state, progress, stage, started_at, finished_at, error_code, error_message)`
- `processing_runs(id, job_id, engine, engine_version, model_id, options_json, prompt_version, input_manifest_path, output_path, schema_version, validation_state, created_at)`
- `transcript_segments(id, run_id, start_ms, end_ms, text, speaker_label, confidence)`
- `extracted_blocks(id, run_id, page_number, block_index, block_kind, text, confidence, bbox_json)`
- `topics(id, course_id, name, slug, parent_id, aliases_json, description, review_state)`
- `topic_relations(id, source_topic_id, target_topic_id, relation_kind, origin, confidence, approved_at)` — relations manuelles ou proposées puis approuvées.
- `session_topics(session_id, topic_id, origin, confidence)`
- `material_topics(material_id, topic_id, origin, confidence)`
- `tag_suggestions(id, target_type, target_id, suggested_label, canonical_topic_id, model_run_id, confidence, state)`
- `digest_items(id, run_id, item_type, content_json, review_state)`
- `evidence_refs(id, digest_item_id, material_id, page_number, start_ms, end_ms, quote_or_excerpt)`
- `quiz_questions(id, course_id, question_type, active_version_id, active_state, created_at)`
- `question_versions(id, question_id, version_no, payload_json, state, created_at, approved_at)` — contenu et options immuables par version.
- `quiz_options(id, question_version_id, option_key, text, is_correct)`
- `question_topics(question_id, topic_id)`
- `question_evidence(question_id, material_id, page_number, start_ms, end_ms)`
- `quiz_plans(id, scope_json, intent_text, strategy, model_run_id, plan_json, state, created_at)` — conserve la composition d'une révision transversale.
- `quiz_plan_questions(quiz_plan_id, question_id, question_version_id, position, selection_reason)`
- `assistance_runs(id, purpose, provider, model, input_manifest_path, output_path, validation_state, created_at)` — historise les enrichissements facultatifs.
- `quiz_sessions(id, course_id, selected_topics_json, question_count, started_at, finished_at)`
- `quiz_answers(id, quiz_session_id, question_id, question_version, selected_options_json, is_correct, elapsed_ms, answered_at)`
- `question_reports(id, question_id, reason, details, state, created_at)`
- `tasks(...)`, `assessments(...)`, `grades(...)` — phase ultérieure
- `embeddings(model_id, target_type, target_id, text_hash, dimensions, vector_path, created_at)` — index secondaire reconstructible, jamais source de vérité ni fichier Git obligatoire.

### 7.1 États de traitement

Un job est indépendant du statut global de la séance. Une séance peut recevoir de nouvelles ressources après un digest.

États de job : `queued`, `running`, `succeeded`, `failed`, `cancelled`, `interrupted`. Étapes possibles : `inspect`, `normalize`, `denoise`, `vad`, `transcribe`, `extract`, `prepare`, `generate`, `validate`, `review`, `export`.

Le statut de séance est un résumé calculé ou une valeur contrôlée, pas une machine à états rigide qui empêcherait d'ajouter une ressource. Exemple de statut lisible : `new`, `sources_added`, `processing`, `needs_review`, `ready_for_revision`, `archived`.

### 7.2 Runs immuables

Un run doit enregistrer :

- identifiant et date d'exécution ;
- ressources et empreintes utilisées ;
- versions moteur, modèle, options et langue ;
- provider et modèle LLM si concernés ;
- version du prompt et du JSON Schema ;
- chemin vers la sortie brute et la sortie validée ;
- rapport de validation et temps de traitement.

Ne jamais écraser un run antérieur. Toute nouvelle génération crée une nouvelle version, avec possibilité de comparaison et de sélection d'une version approuvée.

### 7.3 Recherche

SQLite FTS5 est le moteur de recherche plein texte initial. Indexer les textes extraits, les transcriptions, les notes et les descriptions de digests. Utiliser une configuration Unicode adaptée aux textes français ; le tokenizer `unicode61` traite les caractères Unicode et retire par défaut certains diacritiques latins, ce qui aide la recherche accent-insensible. FTS5 fournit aussi classement et requêtes de proximité. Voir [R10].

La recherche sémantique/embeddings n'est pas obligatoire en v1. Elle pourra être ajoutée comme index secondaire si la recherche lexicalement exacte ne suffit pas. L'index sémantique ne remplace jamais FTS5 ; il enrichit les candidats puis un sélecteur déterministe classe les résultats.

## 8. Dépendances et briques externes

Cette section distingue les briques proposées des dépendances à installer immédiatement. Les versions exactes seront verrouillées dans `Cargo.lock` et documentées au moment de l'implémentation. Ne pas imposer une dépendance simplement parce qu'elle existe.

### 8.1 Audio : capture et décodage

| Brique | Rôle | Décision | Notes / risque |
|---|---|---|---|
| `cpal` | Capture audio native Rust | RETENU pour `ingest record` | Callback temps réel très court ; écrire via file/worker, jamais écrire sur disque dans le callback. [R1] |
| `hound` | Écriture/lecture WAV | Candidat MVP | Simple et suffisant pour fichier temporaire PCM ; FLAC pourra venir ensuite. |
| `FFmpeg` / `ffprobe` | Décodage M4A/AAC, resampling, inspection, conversion | RETENU et requis pour les fonctions audio qui les utilisent (`Required` dans `nemo-deps`) | Fiable pour formats variés ; `nemo doctor` vérifie leur présence et `nemo deps tools install --needed` résout les sources et prérequis disponibles. Les filtres `aresample` et `loudnorm` sont documentés. [R2] |
| `Symphonia` | Décodage audio pure Rust | Alternative/option | Support ISO-MP4 et AAC-LC avec features adaptées, mais vérifier les combinaisons de codecs utilisées par les M4A réels. [R3] |
| `lofty` | Métadonnées audio | Optionnel | Lecture des tags MP4/iTunes possible ; `ffprobe` peut suffire au début. [R4] |

**Choix v1 :** `cpal` pour enregistrer, FFmpeg pour inspecter/décoder et fournir l'entrée attendue par Whisper. WAV PCM mono à 16 kHz est le format d'interopérabilité de départ pour le POC Whisper, sous réserve de vérifier le prétraitement recommandé par la version du moteur. Conserver l'original M4A/WAV sans conversion destructive. La fréquence d'échantillonnage et les canaux sont inscrits dans le manifeste du run.

**Stratégie d'intégration prudente :** commencer par compiler et tester `whisper.cpp` avec `whisper-cli` comme moteur externe isolé. Cela valide les modèles, l'architecture CPU, les options VAD et les performances sans introduire immédiatement les risques FFI dans le workspace Rust. Après benchmark, intégrer `whisper-rs` si sa compilation stable et son coût de maintenance sont satisfaisants ; garder l'adaptateur CLI comme solution de diagnostic/fallback. Ne pas écrire toute l'application autour des types spécifiques de Whisper.

### 8.2 Reconnaissance vocale / transcription

| Brique | Rôle | Décision | Notes / risque |
|---|---|---|---|
| `whisper.cpp` | Runtime C/C++ local du modèle Whisper | RETENU | CPU-only, AVX, quantification, GPU selon compilation, VAD disponible. [R5] |
| `whisper-rs` | Binding Rust de whisper.cpp | Candidat prioritaire | Version consultée 0.16.0, publiée en mars 2026 ; expose segments et réglages de threads. Vérifier compilation native et fonctionnalités activées sur Ubuntu 24.04. [R6] |
| Silero VAD | Détection des zones de parole | Option de mesure | Le binding `silero-vad-rust` consulté est CPU/ONNX et inclut des modèles ; ne l'ajouter que si le VAD du moteur Whisper ne suffit pas. [R7] |

**Stratégie des modèles Whisper :**

- `base` : premier modèle de référence pour vitesse.
- `small` quantifié (par exemple Q5 si disponible dans le format choisi) : candidat de qualité par défaut après benchmark.
- `medium` : option qualité pour un traitement hors ligne ponctuel, pas le choix par défaut avant mesure.
- `large` : non retenu pour la machine de référence en v1.

Le README upstream donne, à titre indicatif, des empreintes mémoire approximatives de 388 MB pour `base`, 852 MB pour `small`, 2.1 GB pour `medium` et 3.9 GB pour `large`. Ces chiffres ne prédisent pas la vitesse du i5-8250U ; la quantification change aussi l'empreinte. [R5]

**Mesure obligatoire avant de fixer le défaut :** utiliser 3 à 5 extraits représentatifs (français clair, vocabulaire technique, bruit de salle), créer une petite transcription de référence, comparer `base` et `small` (et `medium` si acceptable), mesurer temps de calcul, mémoire, erreurs de noms propres/formules et taux d'erreur de mots. Calculer le facteur temps réel `RTF = temps_de_traitement / durée_audio`. Ne pas publier un temps estimé avant ces tests.

**Limites v1 :** Whisper fournit des segments et timestamps ; ne pas promettre l'identification des locuteurs. La diarisation et le suivi de plusieurs intervenants sont reportés.

### 8.3 Réduction du bruit et amélioration audio

| Brique | Usage | Décision | Risque / limite |
|---|---|---|---|
| DeepFilterNet / DeepFilterNet3 | Nettoyage hors ligne de voix bruitées | Candidat prioritaire à benchmark | Le projet propose un binaire `deep-filter`, des modèles pré-entraînés, une base Rust `libDF` et un plugin audio. Le CLI documenté prend en charge des WAV à 48 kHz ; le chemin d'entrée doit donc être converti proprement. [R8] |
| `deep-filter-rt` | Traitement temps réel CPU en Rust fondé sur DeepFilterNet3 | Candidat exploratoire | Le crate documente un traitement par frames 10 ms à 48 kHz et un délai fixe annoncé de 30 ms ; vérifier licence, API et robustesse avant adoption. [R26] |
| RNNoise | Réduction de bruit en temps réel | Alternative légère pour capture directe | Bibliothèque RNN C, licence BSD-3-Clause ; plus pertinente pour flux micro faible latence que pour post-traitement avancé d'un cours déjà enregistré. [R9] |
| FFmpeg filtres | Filtrage simple / resampling / normalisation | Utilitaire de base | Normalisation de volume n'est pas une suppression de bruit. Éviter d'enchaîner des filtres sans A/B. [R2] |
| Silero VAD / VAD Whisper | Détecter parole et silences | Option utile | Peut réduire les segments de silence ; ne remplace pas un débruitage et peut couper les paroles faibles si seuil mal réglé. [R5][R7] |

**Règles audio :**

1. Toujours conserver l'original.
2. `denoise` est optionnel et versionné, jamais destructif.
3. Comparer transcription sur original et audio amélioré. Une version nettoyée qui sonne mieux mais donne une transcription moins fidèle n'est pas retenue.
4. Ne pas supprimer les silences à l'enregistrement. Le VAD peut être utilisé au traitement et doit préserver les timestamps d'origine.
5. Le pipeline doit garder le lien entre chaque timestamp transcrit et le temps de l'audio original.

**Décision à mesurer :** DeepFilterNet est le premier candidat de post-traitement hors ligne. `deep-filter-rt` peut être testé si un filtrage temps réel intégré devient nécessaire. RNNoise reste une alternative légère pour une capture en direct ; sa forme de démonstration utilise un flux PCM brut mono 48 kHz et nécessite un adaptateur propre. Il est possible que le meilleur réglage soit « pas de débruitage ».

Le benchmark audio doit noter séparément : intelligibilité humaine, artefacts audibles, erreurs ASR et durée. Un traitement ne sera jamais appliqué automatiquement aux originaux, et l'option par défaut restera désactivée tant que le gain n'est pas démontré sur les audios de cours.

### 8.4 PDF, documents et OCR

| Brique | Rôle | Décision | Notes |
|---|---|---|---|
| `pdftotext` / Poppler | Extraction de texte natif | RETENU | Premier passage sur les PDF numériques. |
| Tesseract | OCR des images/pages ciblées | RETENU comme moteur système initial | Prend en charge les langues installées et des sorties TSV/hOCR avec coordonnées et confiances par mot ; installer au minimum les données `fra` et `eng`, `por` si nécessaire. [R27] |
| OCRmyPDF | Création d'une dérivation PDF avec couche OCR | Outil d'appoint, pas source de vérité | `--mode skip` saute les pages qui contiennent déjà du texte ; `--mode redo` peut traiter des éléments image/texte visibles dans des pages mixtes, mais le résultat doit être fusionné et contrôlé avec l'extraction native. [R11] |
| PaddleOCR | OCR multilingue, détection et compréhension de structure | Option de phase 2 | Le dépôt consulté annonce PP-OCRv6 avec 50 langues et des optimisations CPU ; licence Apache-2.0 du projet. L'intégration ajoute un runtime/modèles plus lourds, donc ne pas en faire une dépendance Rust native v1. [R12] |
| `lopdf` | Lecture/manipulation PDF en Rust | À évaluer | Bibliothèque Rust active, mais l'extraction fidèle de mise en page/tableaux demande des tests sur de vrais documents. [R13] |
| `quick-xml` + ZIP / Pandoc | Extraction DOCX/PPTX | Phase ultérieure | Extraction du texte et des images, en gardant les fichiers originaux. |

**Ordre requis :**

1. Extraire d'abord le texte natif de chaque page (par exemple `pdftotext` avec sélection de pages/layout ou un extracteur équivalent) et conserver cette sortie comme couche `native`.
2. Évaluer chaque page : texte absent, texte très faible, ou présence d'images susceptibles de contenir du texte. Le seul fait qu'une page ait un peu de texte ne prouve pas que tous ses contenus sont exploitables.
3. OCRiser uniquement les pages scannées/vides et, pour les pages mixtes, les zones images pertinentes ou une dérivation de page contrôlée.
4. Fusionner en conservant `native` et `ocr` comme origines distinctes ; dédoublonner uniquement quand le chevauchement est suffisamment sûr. En cas de doute, garder les deux blocs et signaler l'incertitude plutôt que supprimer une information.
5. Conserver page, coordonnées, langue, confiance, hash de page et version des outils.

Ne pas lancer une OCR forcée sur tout le PDF par défaut : le rendu intégral peut dégrader la précision des caractères, tableaux, liens et formules. L'OCR sert à compléter les contenus non extractibles, pas à remplacer le texte déjà présent. Le manuscrit n'est pas une promesse fonctionnelle v1. Les scans manuscrits peuvent cependant être joints à une séance et ouverts depuis le CLI, sans OCR obligatoire.

PaddleOCR est une piste intéressante si Tesseract échoue sur les supports réels, mais son écosystème de runtime et modèles est plus lourd que le simple couple Poppler/Tesseract. Le test comparatif doit utiliser les mêmes documents français/anglais et mesurer qualité et durée sur le PC.

### 8.5 LLM : génération, catégorisation et décisions

**Architecture RETENUE :** interface `LlmProvider` interne, avec adaptateurs séparés pour :

1. API Anthropic/Claude ;
2. API Google/Gemini ;
3. API compatible OpenAI ;
4. runtime local Ollama ou `llama-server`.

Un fournisseur n'est pas considéré compatible simplement parce qu'il accepte du texte. Les paramètres, le streaming, les schémas JSON et les fonctions disponibles doivent être inspectés par adapter.

**Runtime local :**

- Ollama est le chemin de démarrage le plus simple pour gérer les modèles et exposer une API locale. Son API prend en charge une sortie contrainte par JSON Schema via le paramètre `format`. [R14]
- `llama.cpp`/`llama-server` est une alternative plus configurable, avec serveur HTTP compatible avec des API courantes et sorties JSON contraintes par schéma. [R15]
- Ne pas faire tourner deux runtimes locaux simultanément par défaut : cela consomme inutilement la mémoire.

**Distinguer trois familles de modèles :**

- **LLM génératif** : produit le digest, propose des questions, interprète les intentions en langage naturel et structure les informations.
- **Modèle d'embeddings** : transforme des passages en vecteurs pour rapprocher des notions, retrouver des extraits voisins ou grouper des sujets. Il ne génère pas de réponse et ne décide pas de la vérité.
- **Classifieur léger** : attribue une catégorie à des données déjà étiquetées. Il n'est envisagé qu'après constitution d'exemples validés ; il doit pouvoir répondre `unknown`.

**Modèle local candidat génératif : Gemma 4 E2B.** La fiche officielle décrit E2B comme 2,3 milliards de paramètres effectifs (5,1 milliards avec embeddings), et E4B comme 4,5 milliards effectifs (8 milliards avec embeddings). La taille des poids sur disque dépend de la quantification, du format et du runtime ; il faut la relever pour la variante réellement installée plutôt que reprendre un chiffre générique. Cette famille a des poids ouverts et un usage multimodal, mais ces chiffres ne garantissent pas une bonne vitesse sur le CPU i5-8250U. Même si les plus petits modèles acceptent certaines entrées audio, ils ne remplacent pas un moteur ASR spécialisé pour transcrire de longues séances : Whisper reste le moteur de transcription dédié. La taille sur disque dépend de la quantification et du runtime ; elle doit être contrôlée par `nemo models test`. [R31][R17]

**Autre candidat de référence :** gpt-oss-20b est un modèle à poids ouverts, mais la fiche officielle indique environ 16 Go de mémoire pour le modèle. Ce n'est pas un choix pertinent comme composant léger ou fréquent sur cette machine CPU ; il peut servir de point de comparaison sur une machine plus puissante. [R18]

**Statut des poids :** Gemma 4 est une famille de modèles à poids ouverts distribués sous Apache 2.0 selon sa fiche de modèle ; cela ne signifie pas que toutes les données et étapes d'entraînement sont ouvertes au sens strict. Gemma n'est pas « Gemini open source », mais une famille distincte de modèles de Google DeepMind. [R16]

**Correspondance du besoin en modèle léger :** le candidat retenu pour l’étude est Gemma, famille de modèles à poids ouverts distincte de Gemini. Si un autre modèle léger est finalement préféré, le port `LlmProvider` permettra de le substituer sans modifier le domaine ni les cas d’usage.

#### 8.5.1 Modèle local d'embeddings pour les rapprochements sémantiques

Un petit modèle d'embeddings est une option distincte d'un LLM et peut être plus adaptée aux tâches de similarité répétées. Candidat à évaluer : `intfloat/multilingual-e5-small`, environ 0,1 milliard de paramètres, vecteurs de 384 dimensions, prise en charge annoncée d'une centaine de langues. La fiche recommande des préfixes `query:` et `passage:` selon l'usage et indique une limite de 512 tokens ; les langues peu représentées peuvent être moins performantes. [R28]

Usages envisagés :

- rapprocher des questions et des notions sémantiquement voisines même si leurs mots diffèrent ;
- proposer des thèmes liés pour une séance de révision transversale ;
- retrouver un passage pertinent à partir d'une intention formulée naturellement ;
- détecter des doublons conceptuels ou suggérer des alias.

L'embedding reste un signal de classement, jamais une preuve. Les candidats sont ensuite filtrés par les règles déterministes de périmètre, approbation, disponibilité et provenance. L'index est versionné par identifiant du modèle et hash du texte, et peut être entièrement reconstruit. Pour la v1, FTS5 et les tags explicites doivent être livrés avant les embeddings.

**Candidat de génération :** Gemma 4 E2B quantifié via Ollama ou llama.cpp, uniquement après benchmark de vitesse et de qualité en français sur le CPU de référence. Commencer avec un contexte limité (par exemple 8k à 16k tokens) et un seul modèle local chargé à la fois ; la mémoire réelle inclut poids, cache KV, runtime et autres processus. Ne pas extrapoler la vitesse depuis un téléphone ou un PC récent. Gemma E4B peut être comparé ensuite si E2B ne suffit pas.

#### 8.5.2 Ne pas appeler un LLM pour tous les choix binaires

| Type de décision | Mécanisme requis |
|---|---|
| Choisir le cours/séance cible | Sélection déterministe par ID et confirmation utilisateur |
| Déterminer l'état d'un job | Machine à états métier |
| Corriger un QCM | Comparaison exacte avec la clé approuvée |
| Déterminer si un fichier est PDF/audio | Détection MIME/signature + parseur |
| Choisir une ressource à traiter | Règles et filtres explicites |
| Classer un extrait dans un thème connu | Tags/alias/règles d'abord ; embeddings ou IA en suggestion facultative | 
| Enrichir les tags | Tags manuels et dictionnaire déterministes ; suggestions IA facultatives et approuvables |
| Composer une révision transversale | Pool déterministe prioritaire ; embeddings/LLM optionnels pour rapprocher et équilibrer les notions |
| Générer une nouvelle question | IA facultative ou saisie manuelle ; brouillon à approuver avant activation |
| Produire le digest structuré | IA obligatoire ; aucun faux fallback déterministe présenté comme un digest |
| Décider qu'une affirmation est vraie | Sources et revue ; ne pas déléguer la vérité au modèle |

Un classifieur binaire ou multi-classes léger peut être utile plus tard pour proposer un `source_kind`, détecter une catégorie ou router une tâche. Il doit retourner une classe, un score calibré et la possibilité `unknown/abstain`. En dessous d'un seuil mesuré, Nemo demande à l'utilisateur. Un score de modèle ne remplace pas une règle métier ou une confirmation.

Ne pas entraîner un classifieur maison avant d'avoir des exemples corrigés en quantité suffisante. En v1, l'ordre est : règles/alias → FTS5 et correspondance exacte → embeddings facultatifs → LLM facultatif → classifieur entraîné seulement si des données étiquetées justifient son coût. Pour un choix binaire déterministe (oui/non, actif/inactif, bonne/mauvaise réponse), aucun modèle n'est requis.

#### 8.5.3 Sorties structurées et contrôle des hallucinations

- Définir des schémas versionnés (`digest.schema.json`, `question.schema.json`, `flashcard.schema.json`).
- Exiger une sortie structurée ; utiliser la contrainte JSON du fournisseur lorsqu'elle existe, puis valider localement.
- Refuser les références de sources inexistantes.
- Marquer les éléments qui n'ont pas de référence probante comme `needs_review` ou `unsupported`.
- Ne pas autoriser un run à écraser des notes approuvées.
- Conserver le prompt versionné, le modèle, les paramètres, le fournisseur, les sources et le résultat brut.

### 8.6 Recherche, stockage et base

- **SQLite** : base locale embarquée pour cours, séances, jobs, liens, QCM, réponses, préférences et index.
- **FTS5** : recherche plein texte et accent-insensible dans les contenus textuels [R10].
- **rusqlite** est une bonne option pour un programme local mono-utilisateur ; les appels DB synchrones devront être isolés des handlers async via un worker ou `spawn_blocking`. SQLx est une alternative si le projet adopte une stratégie async DB cohérente. Ne pas utiliser deux abstractions DB pour la même base.
- Activer les transactions, clés étrangères, `WAL` selon tests, migrations versionnées et sauvegarde en ligne.
- La base est une donnée structurée critique ; ne pas la copier naïvement avec `cp` pendant qu'elle est ouverte en écriture. Utiliser l'API de sauvegarde SQLite. [R19]

### 8.7 Web local, QR code et interface mobile

- `axum` + Tokio pour le serveur HTTP local, démarré uniquement à la demande. [R20]
- Application web responsive statique (Svelte + Vite ou TypeScript simple), servie par Axum ; pas de logique de correction dupliquée dans le frontend.
- QR code généré côté Rust (par exemple crate `qrcode`/`qrcode-rs`). [R21]
- En mode PC uniquement : écouter sur `127.0.0.1`.
- Pour l'iPhone : commande explicite `--lan`, adresse LAN détectée et code de session aléatoire avec expiration.
- Le quiz web doit avoir un token court de durée, un périmètre de session, pas d'accès aux fichiers arbitraires ni aux routes d'administration, et être arrêté à la fin.
- Ne pas exposer Nemo sur Internet ni créer de tunnel distant en v1.

### 8.8 Export

| Format | Moteur | Usage |
|---|---|---|
| Markdown | Générateur interne | Format éditable canonique des notes approuvées et export Obsidian |
| PDF | Typst CLI | Rapport propre, fiches et supports de cours ; Typst exporte en PDF via `compile`. [R22] |
| Anki | TSV/CSV d'abord | Import simple dans Anki ; générateur `.apkg` ultérieur si la valeur justifie le coût |
| Obsidian | Markdown + YAML frontmatter | Export facultatif ; aucune dépendance sur Obsidian |

Les exports sont dérivés des objets approuvés. Le Markdown est plus facile à versionner et à modifier que le PDF.

### 8.9 Dépendances transversales recommandées

| Domaine | Candidat | Notes |
|---|---|---|
| CLI | `clap` | Commandes, options et aide |
| Async / HTTP | `tokio`, `axum` | À ajouter quand web/jobs asynchrones arrivent |
| Sérialisation | `serde`, `serde_json`, `toml` | Données versionnées, schémas et config |
| Schémas | JSON Schema validator compatible Draft choisi | Verrouiller la version du draft et tester |
| HTTP LLM | `reqwest` | Timeouts, retries bornés, redaction logs |
| Identifiants | `uuid` v7 ou ULID | IDs stables et tri chronologique |
| Hashing | SHA-256 | Déduplication, intégrité et manifestes |
| Logging | `tracing` | Logs structurés, pas de contenu sensible par défaut |
| Terminal avancé | `ratatui` + `crossterm` | Enregistrement interactif si nécessaire ; optionnel au début |
| Secrets | `keyring` / Secret Service Linux | Les tokens API restent dans le coffre système lorsqu'il existe ; fallback env var. [R23] |
| Git | CLI `git` système | Éviter une couche libgit2 tant que les commandes système suffisent |
| PDF | Typst exécutable | Dépendance `Optional` du catalogue ; `nemo doctor` vérifie sa disponibilité et `nemo deps tools install --all` propose son installation lorsqu'une source est prise en charge |

## 9. Organisation des fichiers et Git

### 9.1 Séparer l'application, la configuration et le vault

Trois emplacements logiques indépendants :

- binaire et cache des modèles ;
- configuration privée de l'utilisateur (fournisseurs, chemins, préférences) ;
- vault académique (sources, séances, transcriptions, digests, exports et données à sauvegarder).

Le vault doit pouvoir être déplacé sur un autre disque sans réinstaller Nemo. Les chemins doivent être relatifs au vault autant que possible.

### 9.2 Arborescence cible

```text
nemo-vault/
├── nemo-vault.toml
├── .gitignore
├── .gitattributes
├── academic-years/
│   └── 2026-2027/
│       ├── year.json
│       └── courses/
│           └── <course-id>_<slug>/
│               ├── course.json
│               ├── materials/
│               │   └── <material-id>/
│               │       ├── metadata.json
│               │       ├── original.ext
│               │       └── extracted/
│               └── sessions/
│                   └── 2026-11-06_<short-id>/
│                       ├── session.json
│                       ├── transcripts/
│                       │   └── run-<id>.json
│                       ├── digests/
│                       │   └── run-<id>/
│                       │       ├── digest.json
│                       │       └── review.json
│                       ├── notes/
│                       │   └── approved.md
│                       └── exports/
├── prompts/
├── schemas/
├── glossary/
└── backups-manifests/
```

La base SQLite active peut résider dans `<vault>/.nemo/state.sqlite3` afin de rendre le vault portable, mais `.nemo/` est exclu de Git. Les sauvegardes la copient avec l'API Backup SQLite. Les index FTS5 et embeddings sont reconstructibles ; l'historique des tentatives, des jobs et des relations doit en revanche être présent dans le backup de base.

### 9.3 Politique Git recommandée

**RETENU : une branche principale et des dossiers isolés par cours/séance.**

Nemo doit fournir une historisation facile à utiliser, et pas seulement supposer que l'utilisateur connaît Git. Les points de contrôle automatiques sont configurables : après création d'une structure, adoption d'un digest, validation de notes, modification d'un ensemble de QCM ou ajout d'un jalon. La fréquence peut être `manual`, `milestones` ou `each-approved-change`. Les imports volumineux ne doivent pas provoquer un commit Git de plusieurs gigaoctets.

Git suit :

- configuration non secrète et modèles de métadonnées ;
- prompts, schémas, notes approuvées, transcriptions si l'utilisateur le souhaite, digests JSON et Markdown ;
- manifests, listes de ressources et documentation.

Git ignore par défaut :

- tokens et secrets ;
- cache de modèles et poids IA ;
- base SQLite active, WAL et fichiers temporaires ;
- dérivations facilement reproductibles si l'utilisateur le choisit.

Les gros audios et PDF sont sauvegardés par un mécanisme de fichiers dédié. Git LFS peut être activé si l'hébergement et les quotas du dépôt le permettent ; Git LFS garde des pointeurs dans Git et les blobs sur un serveur LFS, donc il ne supprime pas les contraintes de stockage/quota. [R24]

Commandes d'historique à fournir :

- `nemo history checkpoint [--message TEXT]` : crée un commit lisible des changements versionnables ;
- `nemo history log` : liste les jalons et les séances concernées ;
- `nemo history diff [REF]` : affiche ce qui a changé ;
- `nemo history sync` : pousse vers le remote configuré après présentation de la destination et des changements ;
- `nemo history restore <REF>` : restaure un artefact/version sans écraser automatiquement la base ou les sources ; les opérations de restauration complètes passent par `nemo restore`.
- `nemo history -- <GIT_ARGUMENTS...>` : transmet directement tout ce qui suit le séparateur `--` au binaire Git, sans parser les sous-commandes ni les options avec Nemo et sans passer par un shell. Le processus est exécuté depuis la racine du vault ; stdout, stderr et le code de sortie sont relayés.

La création automatique de commit doit être paramétrable, documentée et désactivée pour toute opération risquant d'inclure des secrets ou des binaires non prévus. Les branches par cours/séance ne sont pas nécessaires pour l'historisation normale. L'utilisateur peut toujours créer ses branches Git manuellement pour un travail de conception séparé.

**Pourquoi pas une branche par séance ?** Les séances peuvent être traitées en parallèle, mais une base SQLite commune n'est pas fusionnable comme un fichier texte. Plusieurs branches qui modifient une DB donnent une fausse impression de sécurité. Les dossiers par séance isolent déjà les artefacts. `git worktree` pourra servir plus tard pour des tâches de développement ou de travail réellement concurrentes, mais pas comme stratégie de stockage de la base.

### 9.4 Sauvegarde complète

Git et la sauvegarde complète sont deux opérations différentes :

- Git versionne l'historique textuel et les changements lisibles.
- SQLite Backup API crée une image cohérente de la base. [R19]
- Le backup fichier copie toujours par défaut les audios et supports originaux avec empreintes ; l'exclusion doit être explicitement demandée et clairement affichée.
- Un outil comme Restic/Borg ou un disque externe peut stocker des sauvegardes chiffrées ; le choix exact sera fixé après définition de la destination et du niveau de chiffrement.

Un plan de restauration doit inclure : binaire/config, vault, base restaurée, ressources vérifiées, modèles retéléchargeables, index FTS5 reconstruit, et vérification d'un quiz/historique réel.

## 10. Quiz, progression et répétition espacée

### 10.1 Types de question

- `single_choice` : exactement une bonne réponse.
- `multi_select` : plusieurs bonnes réponses, règle de notation définie.
- `true_false` : binaire, réservé aux faits réellement binaires et bien formulés.

Chaque question doit avoir une explication, un thème, un état de revue et au moins une référence de preuve. Les questions générées restent en `draft` tant que l'utilisateur ne les a pas revues ou qu'un mode d'approbation automatique très strict n'a pas été validé.

### 10.2 Sélection du pool

Priorités possibles (v1) :

1. questions liées au cours/thème demandé ;
2. questions jamais vues ou vues depuis longtemps ;
3. questions précédemment ratées ;
4. questions arrivant à échéance selon un scheduler ;
5. diversité des notions pour ne pas poser dix variantes de la même définition.

Cette sélection est déterministe et testée. Les règles ne doivent pas faire tourner des questions indéfiniment juste parce qu'elles sont marquées « difficiles » : il n'y a pas de catégorie difficulté v1.

### 10.3 Répétition espacée

Commencer avec un historique fiable et des règles simples. FSRS est une piste crédible pour une phase d'amélioration : une implémentation Rust du scheduler existe, mais elle doit être intégrée uniquement après validation du modèle d'événements et de notation. [R25]

Le système doit garder toutes les tentatives et ne pas réécrire l'historique quand un algorithme de planification change.

### 10.4 Qualité des QCM

- Une seule interprétation correcte de la question.
- Les distracteurs sont plausibles mais pas ambigus.
- La réponse correcte est soutenue par une ou plusieurs sources identifiables.
- Les options ne contiennent pas d'indice grammatical évident.
- Les calculs/formules sont vérifiés autant que possible par des tests ou une solution déterministe.
- Les questions douteuses sont désactivées jusqu'à revue.
- Le feedback indique pourquoi la réponse est correcte et renvoie au support pertinent.

## 11. Gestion académique — phase ultérieure

Une fois le flux cours/révision stable, ajouter un sous-domaine indépendant :

- tâches/TP/projets avec date de création, échéance, statut, cours et pièces jointes ;
- examens et évaluations ;
- notes et résultats avec barème/source ;
- échéances récurrentes et tableau de bord `today` ;
- documents administratifs académiques.

Les notifications système, le suivi du temps et le calendrier synchronisé ne sont pas des prérequis du MVP. Ne pas développer une intégration calendrier avant que le modèle `Task` soit stable.

## 12. Sécurité, confidentialité et robustesse

- Vault local par défaut ; pas de télémétrie ni d'envoi réseau implicite.
- Secret API stocké via coffre système (GNOME Keyring/Secret Service si disponible) ou variable d'environnement, jamais dans Git.
- Le mode distant affiche le fournisseur, le modèle et la liste des sources envoyées avant la première utilisation.
- Les logs masquent clés, prompts complets et données privées par défaut. Un mode debug explicite peut enregistrer plus de détail dans un dossier protégé.
- Les fichiers importés sont validés, noms nettoyés et chemins protégés contre traversal/symlink inattendu.
- Hash SHA-256 et taille sont stockés pour vérifier intégrité et détecter doublons.
- Les opérations d'écriture utilisent fichier temporaire + rename atomique lorsque possible.
- Les jobs ont des timeouts, retries bornés, annulation coopérative et erreurs structurées.
- Une interruption ne doit pas marquer une transcription comme réussie.
- Le serveur LAN est fermé par défaut, lancé seulement avec une option explicite, token éphémère, TTL, scope limité au quiz et arrêt facile.
- Les restaurations et suppressions sont confirmées et journalisées.

## 13. Commande `doctor` et diagnostic du poste

### Contrat effectivement livré

`nemo doctor` combine deux responsabilités sans imposer l'initialisation préalable
d'un vault : la frontière CLI exécute toujours les contrôles des outils externes
produits depuis `DEPENDENCY_CATALOG` dans `nemo-deps` ; `nemo-app` ajoute les
contrôles du vault et de la persistance uniquement lorsqu'un vault existe et peut
être ouvert. Un vault absent est un état `not_configured` non bloquant qui recommande
`nemo setup` ou `nemo init`. Un vault existant mais invalide est signalé comme
erreur, sans interrompre les contrôles système.

Les contrôles applicatifs actuels couvrent :

- version de Nemo et chemin du vault ;
- possibilité d'écrire dans le répertoire de données du vault ;
- espace libre sur le volume du vault ;
- intégrité SQLite, violations de clés étrangères, disponibilité FTS5 et version
  des migrations.

Les contrôles externes ne sont pas une liste autonome de Doctor :

- les entrées `Required` et `Optional` du catalogue sont les racines de la détection ;
- les entrées `Conditional` (gestionnaires, téléchargeurs et outils de build) sont
  examinées lorsqu'elles sont atteignables depuis les prérequis du candidat de
  résolution pertinent pour la plateforme courante ;
- les stratégies déclarées contrôlent les exécutables, les groupes d'exécutables,
  les toolchains, les chemins Whisper et le SHA-256 du modèle ;
- une dépendance obligatoire absente est signalée comme avertissement ; une
  dépendance optionnelle absente reste non bloquante.

Le diagnostic est en lecture seule : il n'installe aucun paquet, ne compile pas
whisper.cpp, ne télécharge pas le modèle et ne crée jamais un vault. Les contrôles
système restent disponibles avant le premier `nemo setup` ou `nemo init`. `nemo deps list` expose l'état et
les possibilités de résolution ; `nemo deps tools install --needed` traite les
entrées requises et leurs prérequis, tandis que `--all` inclut aussi les entrées
optionnelles. Le plan est présenté avant confirmation.

L'option `--full` ajoute actuellement uniquement une entrée informative qui
confirme qu'aucun benchmark ni traitement lourd n'est déclenché implicitement.
Elle ne lance pas de contrôle spécialisé supplémentaire, de connexion réseau,
de vérification de fournisseur IA ni de benchmark.

### Contrôles non inclus dans le diagnostic actuel

Les idées suivantes ne doivent pas être présentées comme des contrôles déjà
fournis par `nemo doctor` : état Git/remotes du vault, connectivité des
fournisseurs LLM, téléchargement ou réponse réelle d'un modèle local, liste des
périphériques audio, disponibilité réseau/QR, vérification du dernier backup
ou test de restauration. Elles nécessitent un contrat séparé, des choix de
confidentialité et/ou une action explicite de l'utilisateur avant d'être
ajoutées.

## 14. Tests et critères d'acceptation

### 14.1 Tests unitaires du domaine

- IDs stables et références courtes non ambiguës.
- Résolution `last`, `@2`, préfixes et priorité des options explicites.
- États des jobs et transitions autorisées.
- Liens ressource/séance many-to-many et déduplication par empreinte.
- Calcul déterministe des résultats QCM mono et multi-sélection.
- Sélection de questions diverse, stable et explicable.
- Protection des corrections utilisateur lors d'un nouveau run.

### 14.2 Tests d'intégration

- Import d'un M4A de l'iPhone, métadonnées et empreinte.
- Import d'un WAV et capture micro courte avec arrêt normal.
- Récupération d'un `.partial` après interruption simulée.
- Transcription d'un extrait français avec timestamps.
- A/B original / normalisé / DeepFilterNet et comparaison de transcription.
- PDF natif : extraction sans OCR.
- PDF mixte : extraction texte + OCR des pages scannées uniquement.
- Sortie LLM valide, sortie JSON invalide, JSON valide mais référence source inexistante.
- Fournisseur local indisponible, délai dépassé, limitation de débit, retry.
- Export Markdown puis Typst/PDF.
- Quiz CLI et quiz web utilisant le même cas d'usage.
- Backup SQLite en présence d'écritures puis restauration testée.

### 14.3 Critères d'acceptation MVP

Le MVP est utilisable lorsque :

1. un utilisateur peut initialiser un vault, créer une année/cours/séance et les retrouver ;
2. une ressource peut être importée, hashée, rattachée à plusieurs séances sans duplication ;
3. un audio M4A peut être converti et transcrit localement avec segments et timestamps ;
4. un PDF natif et un PDF scanné produisent un texte avec références de page, avec OCR seulement si nécessaire ;
5. un digest structuré peut être généré via au moins un fournisseur choisi et validé par schéma ;
6. les éléments générés sont révisables, sourcés et approuvables ;
7. un quiz peut être répondu, corrigé et enregistré dans le terminal ;
8. `today`, `find`, `stats` et `doctor` fournissent une vue cohérente ;
9. le vault et la DB peuvent être sauvegardés puis restaurés sur un dossier vierge ;
10. Git peut versionner les artefacts textuels sans enregistrer secrets, modèles ou DB active.
11. Les parcours de navigation, import, quiz, correction, statistiques et sauvegarde fonctionnent sans fournisseur IA connecté.
12. Le mode assisté peut proposer un plan de quiz transversal limité aux IDs autorisés, tout en conservant le mode déterministe.
13. Le digest est explicitement bloqué si aucun LLM n'est disponible ; aucun digest déterministe de substitution n'est produit.
14. Sur un PDF mixte, le texte natif est conservé et l'OCR ne sert qu'à récupérer les zones/pages non extraites ; le test vérifie l'absence de perte et de doublons grossiers.

Le quiz iPhone via QR peut être une version MVP+ après le quiz CLI. Les tâches/notes académiques ne font pas partie des critères de sortie du MVP cours.

## 15. Plan d'implémentation par incréments

### Phase 0 — Contrat et squelette (base technique)

- Vérifier disponibilité du nom/commande `nemo` et noms de crates ; conserver `NNemo` comme fallback de packaging si conflit.
- Créer workspace Cargo et conventions de lint/test.
- Créer `domain`, `core`, `store`, `vault`, `app`, `cli`.
- Définir IDs, erreurs, config, modèle Year/Course/Session/Material.
- Implémenter SQLite + migrations + FTS5 + `doctor` initial.
- Tests migrations, relations et sélection courante.

**Sortie :** un CLI qui sait organiser l'année, les cours, les séances et les ressources, sans IA.

### Phase 1 — Ingestion et stockage robustes

- Définir le layout du vault et manifest JSON.
- Import fichiers avec détection, hash, copie atomique et liens many-to-many.
- Commandes `ls`, `show`, `use`, `ingest add`, `doc link`, `find`.
- Politique de déduplication et de sécurité des chemins.

**Sortie :** supports organisés et retrouvables.

### Phase 2 — Audio et transcription

- POC CPAL et enregistrement crash-safe.
- FFmpeg/ffprobe pour convertir/inspecter M4A.
- POC whisper.cpp et `whisper-rs`; comparer build et mode CLI.
- Benchmarks base/small quantifié/medium sur vrais extraits.
- Sortie JSON segmentée, édition/correction et lexique.
- POC DeepFilterNet et comparaison A/B ; pas de débruitage automatique par défaut avant preuve.

**Sortie :** audio local transcrit et révisable.

### Phase 3 — Extraction de documents et OCR

- Extraction PDF native.
- OCR conditionnel par page via OCRmyPDF/Tesseract.
- Images de pages et références précises.
- Test PaddleOCR uniquement si la qualité est insuffisante.

**Sortie :** ressources PDF/images consultables et exploitables.

### Phase 4 — LLM et digest vérifiable

- Interface fournisseurs et secrets.
- Provider local OpenAI-compatible/Ollama ou llama-server, puis fournisseurs distants nécessaires.
- Prompts et schémas versionnés.
- Préparation paquet de contexte, génération, validation, provenance, revue humaine et diff des runs.
- Tests de coût/latence, erreurs API et confidentialité.

**Sortie :** digest approuvé, sourcé, reproductible et exportable.

### Phase 5 — Quiz et statistiques

- Génération/édition de questions et contrôle de qualité.
- Moteur de sélection déterministe et correction.
- Historique des tentatives, thèmes faibles, statistiques.
- Export TSV pour Anki.

**Sortie :** révision autonome depuis le terminal.

### Phase 6 — Web local et iPhone

- Serveur Axum déclenché par commande.
- UI responsive statique.
- QR + token avec TTL et mode LAN explicite.
- Test réseau local iPhone, arrêt, expiration et sécurité.

**Sortie :** quiz mobile sur réseau local.

### Phase 7 — Sauvegarde, export documentaire et historique

- SQLite Backup API, sauvegarde complète des médias, catalogue, vérification et restauration testée.
- Digest v2 : finalités pédagogiques, importance sourcée et variantes de détail facultatives, avec lecture rétrocompatible des digests v1.
- Génération Markdown/Typst/PDF depuis les seuls digests approuvés, profils pédagogiques, filtres include/exclude, niveau de détail indépendant et provenance conservée.
- Kit de templates Typst déclaratif avec données normalisées, composants documentaires stables et thèmes TOML ; templates avancés personnalisables par l'utilisateur.
- Historisation Git avec checkpoints simples, synchronisation explicite et passthrough direct `nemo history -- <git-args>`.
- Renforcement transversal : stockage de secrets système, contrôle d'espace disque, tests réels et validation des parcours locaux.
- FSRS uniquement si l'historique réel et le modèle de notation le justifient.

**Sortie :** vault portable, sauvegardé, versionné et capable de produire des supports documentaires personnalisés.

### Phase ultérieure — Gestion académique (explicitement reportée)

La gestion de tâches, devoirs, TP, projets, échéances, examens, notes, évaluations et tableau de bord académique constitue une branche fonctionnelle distincte. Elle ne bloque pas l'achèvement de la phase 7 et ne doit pas être anticipée dans les incréments d'export et d'historique.

## 16. Risques et mesures de réduction

| Risque | Impact | Mesure |
|---|---|---|
| Transcription CPU trop lente | Élevé | Benchmark avant choix modèle ; VAD ; traitement par job ; possibilité de provider externe uniquement si configuré |
| Débruitage qui détruit des phonèmes | Élevé | Original immuable, A/B, aucune transformation automatique non validée |
| Hallucination LLM dans les notes/QCM | Élevé | Schéma, provenance, audit de couverture, revue humaine, question désactivable |
| OCR faible sur formules/tableaux | Moyen/élevé | Garder les pages originales et citations de page ; conserver natif + OCR séparés ; signaler le besoin de revue ; moteur spécialisé optionnel |
| Assistant IA choisit des questions hors sujet ou invente des références | Élevé | Pool candidat déterministe, validation stricte des IDs, questions approuvées seulement, revue des nouveautés |
| Embeddings rapprochent des notions incorrectes | Moyen | Embeddings comme signal facultatif, seuil mesuré, règles de périmètre et explication des candidats |
| Git devient un faux backup des fichiers lourds | Élevé | Séparer versionnement, sauvegarde DB et sauvegarde média ; test de restauration |
| Trop de dépendances externes | Élevé | `doctor`, adapters, features optionnelles, fallback documenté |
| Branches et SQLite incohérentes | Élevé | Une DB active, un vault, commits textuels ; pas de branche par séance |
| Exposition du quiz sur le LAN | Moyen/élevé | Bind local par défaut, token court, TTL, scope limité, serveur éphémère |
| Générations répétées écrasent le travail humain | Élevé | Runs immuables, approbation et diff, édition prioritaire |

## 17. Décisions encore ouvertes et méthode de résolution

Ces points ne bloquent pas la conception initiale ; ils doivent être tranchés par tests ou choix d'usage avant la phase correspondante.

1. **Nom de commande et package :** vérifier `nemo` dans l'écosystème crates/paquets et les conflits de marque avant publication. Le produit peut garder Nemo même si le nom de binaire doit être qualifié.
2. **Modèle Whisper par défaut :** comparer base et small quantifié sur des audios réels. Ne pas prendre une décision uniquement sur les tailles mémoire du README.
3. **DeepFilterNet ou aucun filtre :** comparer la transcription brute et traitée avant d'activer une option par défaut.
4. **OCR de mise en page :** commencer par Poppler + OCRmyPDF/Tesseract, ne passer à PaddleOCR que si les tests l'imposent.
5. **Runtime LLM local :** démarrer avec Ollama pour simplicité ; conserver adapter compatible llama.cpp. Benchmark Gemma E2B sur CPU avant de décider quel rôle lui confier.
6. **Premiers fournisseurs distants :** implémenter le fournisseur requis en premier, tout en gardant le contrat multi-provider. Aucun fournisseur ne doit être codé en dur dans les objets du domaine.
7. **Frontend du quiz :** Svelte/Vite ou TypeScript simple ; choisir le plus petit outil permettant un écran accessible et responsive.
8. **Sauvegarde externe :** choisir la destination, le chiffrement et la rétention au moment où `backup` est développé.
9. **Année académique :** rendre date de début/fin et timezone configurables ; ne pas supposer une date de rentrée universelle.

## 18. Politique IA/déterministe et orchestration intelligente

Cette section fait foi en cas d'ambiguïté avec les autres parties du document.

### 18.1 Matrice des modes

| Fonction | Mode déterministe requis | Mode IA facultatif | Mode IA obligatoire |
|---|---|---|---|
| Création, sélection et navigation des cours/séances | Oui | Non | Non |
| Import, déduplication, source_kind, hash, état | Oui | Suggestion facultative | Non |
| Transcription | Moteur ASR, pas LLM | Post-traitement lexical/segmentation possible | Non |
| Extraction PDF native et OCR | Oui, moteurs spécialisés | Relecture/structuration facultative | Non |
| Tags et thèmes | Saisie, alias et taxonomie | Enrichissement et rapprochement | Non |
| Recherche textuelle | FTS5 | Reranking sémantique | Non |
| Création de notes structurées du cours (digest) | Pas de faux digest déterministe | — | **Oui** |
| Création d'un quiz à partir d'un pool existant | Oui | Compréhension du but et mashup transversal | Non |
| Génération de nouvelles questions | Saisie manuelle | Proposition IA | Non |
| Correction de réponse et calcul des statistiques | Oui | Commentaire explicatif possible | Non |
| Tâches, deadlines et tableau de bord | Oui | Résumé/priorisation suggérés | Non |
| Historique, sauvegarde, Git | Oui | Non | Non |

### 18.2 Pipeline d'assistance facultative

Toute assistance facultative suit le schéma :

1. construire un ensemble de candidats en mode déterministe ;
2. préparer un manifeste des identifiants et du contenu autorisé ;
3. demander au modèle une proposition structurée, avec possibilité de s'abstenir ;
4. valider schéma, identifiants, périmètre et provenance ;
5. présenter la proposition à l'utilisateur ou la convertir en plan non destructif ;
6. enregistrer le run et la décision d'acceptation/rejet ;
7. laisser le moteur déterministe exécuter la sélection/correction finale.

L'IA ne doit pas avoir accès à un outil générique d'écriture dans la base. Elle produit des propositions qui passent par les cas d'usage de l'application.

### 18.3 Assemblage transversal des QCM

Le besoin visé n'est pas uniquement « 10 questions taggées apprentissage automatique ». Il comprend des intentions telles que « révise les notions qui font le lien entre les modèles, l'évaluation et la régularisation » ou « mélange les concepts déjà vus dans plusieurs séances qui se répondent ».

Le flux recommandé :

- Le moteur déterministe construit d'abord un pool autorisé : questions approuvées, scope demandé, cours/séances accessibles, thèmes explicites, exclusions, questions signalées, historique et limites de répétition.
- FTS5 et les alias fournissent un premier rapprochement sans IA.
- Si le mode assisté est choisi, les embeddings rapprochent les notions et l'IA peut interpréter le but, proposer des groupes de concepts et composer une séquence équilibrée. L'assistance reçoit les candidats autorisés, pas toute la base sans filtre.
- Le plan (`QuizPlan`) conserve l'intention, le scope, les thèmes associés, les IDs de questions, la justification de sélection et les contraintes de couverture/diversité.
- Le moteur de quiz vérifie à nouveau l'état approuvé des questions et leurs versions avant de servir les questions.
- Si aucune question n'existe pour couvrir un concept, le système propose éventuellement un brouillon à générer et réviser ; il ne comble pas le trou avec une question inventée en direct.

**Mode sans IA :** l'utilisateur peut définir des collections de thèmes, choisir plusieurs tags, inclure des alias et utiliser des requêtes FTS5. Le sélecteur déterministe applique les mêmes règles de diversité et de performance. Ce mode doit être de qualité suffisante pour un usage quotidien, même s'il comprend moins bien les intentions implicites.

### 18.4 Enrichissement des tags

Les tags ont une taxonomie canonique par cours, avec alias, hiérarchie et relations. Les tags manuels approuvés sont conservés. L'IA peut suggérer :

- un tag existant à rattacher ;
- un nouvel alias ou une fusion possible ;
- une relation entre deux notions ;
- le rattachement d'une séance, d'un support, d'un bloc ou d'une question à un thème.

Toute suggestion garde sa provenance, son niveau de confiance et son état (`pending`, `accepted`, `rejected`). Une suggestion ne modifie pas automatiquement la taxonomie. En mode déterministe, l'utilisateur peut ajouter les tags manuellement, utiliser les alias exacts ou appliquer des règles basées sur le glossaire.

### 18.5 Choix léger et binaire/multi-classes

Ne pas déployer un petit LLM pour chaque décision binaire. Priorité : conditions métier, dictionnaires, FTS5, scores déterministes. Un classifieur peut être utile lorsque Nemo aura accumulé assez de corrections validées pour apprendre une catégorie récurrente. Il doit exposer `unknown`, expliquer les features ou au moins les signaux retenus, être mesuré sur un jeu de validation, et ne jamais contrôler une action destructive ni la correction d'un QCM.

### 18.6 Digest : responsabilité exclusive de l'IA

Le digest ne doit pas être confondu avec l'assemblage de fichiers ou l'extraction de texte. Ces opérations sont déterministes. Le digest est la synthèse sémantique structurée qui relie les explications, les supports, les exercices et les références en une représentation de cours cohérente ; il nécessite un LLM (local ou distant). Sans modèle, Nemo affiche les sources préparées et l'état `digest_not_generated`, jamais un résumé automatique simpliste présenté comme le digest officiel.

### 18.7 Déterminisme, reproductibilité et audit

Les opérations déterministes doivent produire le même résultat à entrée et version identiques. Les opérations IA enregistrent modèle, révision, paramètres, prompt, schéma, manifeste d'entrée, horodatage et sortie brute. Les sorties IA peuvent varier d'un run à l'autre ; c'est pourquoi elles sont versionnées, comparables et soumises à validation.

## 19. Références techniques consultées

Les versions, modèles et capacités évoluent. Vérifier à nouveau les pages officielles au moment d'ajouter chaque dépendance et consigner les versions exactes dans `docs/dependencies.md` et `Cargo.lock`.

- **[R1] CPAL — Rust audio I/O:** https://docs.rs/cpal/latest/cpal/
- **[R2] FFmpeg documentation and filters:** https://www.ffmpeg.org/documentation.html ; https://www.ffmpeg.org/ffmpeg-filters.html
- **[R3] Symphonia — Rust audio decoding:** https://docs.rs/symphonia/latest/symphonia/
- **[R4] Lofty — audio metadata:** https://docs.rs/lofty/latest/lofty/
- **[R5] whisper.cpp — CPU, quantization, VAD, model memory:** https://github.com/ggml-org/whisper.cpp
- **[R6] whisper-rs 0.16.0 — Rust bindings:** https://docs.rs/whisper-rs/latest/whisper_rs/
- **[R7] Silero VAD Rust binding:** https://docs.rs/silero-vad-rust/latest/silero_vad_rust/
- **[R8] DeepFilterNet — real-time and offline speech enhancement:** https://github.com/Rikorose/DeepFilterNet
- **[R9] RNNoise — recurrent neural network noise suppression:** https://github.com/xiph/rnnoise
- **[R10] SQLite FTS5:** https://www.sqlite.org/fts5.html
- **[R11] OCRmyPDF — OCR modes and skipping pages with text:** https://ocrmypdf.readthedocs.io/ ; https://github.com/ocrmypdf/OCRmyPDF/blob/main/docs/advanced.md
- **[R12] PaddleOCR — PP-OCRv6, languages, license and CPU support:** https://github.com/PaddlePaddle/PaddleOCR
- **[R13] lopdf — Rust PDF library:** https://docs.rs/lopdf/latest/lopdf/
- **[R14] Ollama API — structured outputs:** https://docs.ollama.com/capabilities/structured-outputs
- **[R15] llama.cpp server — constrained JSON and HTTP APIs:** https://github.com/ggml-org/llama.cpp/tree/master/tools/server
- **[R16] Google Gemma 4 model card:** https://ai.google.dev/gemma/docs/core/model_card_4
- **[R17] Ollama Gemma 4 model variants and sizes:** https://ollama.com/library/gemma4
- **[R18] OpenAI gpt-oss open-weight model information:** https://help.openai.com/en/articles/11870455-openai-open-weight-models-gpt-oss
- **[R19] SQLite Online Backup API:** https://www.sqlite.org/backup.html
- **[R20] Axum:** https://github.com/tokio-rs/axum
- **[R21] Rust QR code crate:** https://docs.rs/qrcode/latest/qrcode/
- **[R22] Typst PDF export:** https://typst.app/docs/reference/pdf/
- **[R23] Rust keyring and Linux Secret Service:** https://docs.rs/keyring/latest/keyring/ ; https://docs.rs/secret-service/latest/secret_service/
- **[R24] Git LFS documentation:** https://github.com/git-lfs/git-lfs/blob/main/docs/man/git-lfs.adoc
- **[R25] FSRS Rust scheduler:** https://docs.rs/fsrs/latest/fsrs/
- **[R26] deep-filter-rt — DeepFilterNet3 temps réel pur Rust/CPU:** https://docs.rs/deep-filter-rt/latest/deep_filter_rt/
- **[R27] Tesseract OCR — sorties TSV/hOCR, langues et coordonnées:** https://tesseract-ocr.github.io/ ; https://github.com/tesseract-ocr/tesseract/blob/main/doc/tesseract.1.asc
- **[R28] multilingual-e5-small — modèle multilingue d'embeddings (100 langues annoncées, 384 dimensions):** https://huggingface.co/intfloat/multilingual-e5-small
- **[R29] whisper.cpp — capacités CPU, quantification, VAD et modèles:** https://github.com/ggml-org/whisper.cpp
- **[R30] whisper-rs 0.16.0 — bindings Rust:** https://docs.rs/whisper-rs/latest/whisper_rs/
- **[R31] Gemma 4 — fiche officielle modèle et licence Apache 2.0:** https://gemma.ai/models/gemma-4/model-card/
- **[R32] Ollama API — sorties structurées JSON Schema:** https://docs.ollama.com/capabilities/structured-outputs
- **[R33] OCRmyPDF — mode skip/redo et pages contenant déjà du texte:** https://ocrmypdf.readthedocs.io/en/latest/advanced.html
- **[R34] DeepFilterNet — CLI WAV 48 kHz, modèles et libDF Rust:** https://github.com/Rikorose/DeepFilterNet

---

## Annexe A — Premier scénario de démonstration de bout en bout

Données de test : un cours « Apprentissage automatique », une séance, un audio M4A de 10 à 20 minutes, un PDF de support contenant du texte natif et quelques pages scannées.

```bash
nemo init --vault ~/Documents/NemoVault
nemo doctor
nemo year new 2026-2027
nemo year use 2026-2027
nemo course new "Apprentissage automatique"  # noter le course-ref retourné
nemo session new --course <course-ref> --date 2026-11-06
# noter le session-ref retourné
nemo ingest add ~/Downloads/cours.m4a --source professor_lecture --session <session-ref>
# noter le audio-ref retourné
nemo doc add ~/Downloads/support.pdf --course <course-ref> --source professor_material
# noter le material-ref retourné
nemo doc link <material-ref> <session-ref>
nemo transcribe <audio-ref> --model small
nemo extract <material-ref> --ocr
nemo digest prepare <session-ref>
nemo digest run <session-ref> --provider local
nemo review <run-ref>
nemo quiz --course <course-ref> --count 5
nemo today
nemo backup
```

La démonstration est réussie si tous les artefacts restent reliés à leurs sources, la sortie IA peut être corrigée, le quiz est noté sans appel LLM et la sauvegarde peut être restaurée dans un nouveau dossier.

## Annexe B — Contrats de sortie minimaux

Les noms exacts des champs seront matérialisés dans des fichiers JSON Schema versionnés sous `schemas/`. Cette annexe fixe les invariants, pas une contrainte de sérialisation prématurée.

### Digest

Chaque entrée de contenu doit comporter : `id`, `kind`, `content`, `review_state`, `topic_ids[]`, `evidence[]`. Une preuve contient `resource_id`, éventuellement `session_id`, et une référence de page ou un intervalle de temps. Les formules utilisent une chaîne LaTeX plus un texte explicatif. Les éléments non sourcés sont autorisés seulement avec un état explicite `needs_review`/`unsupported`.

Types minimaux : `course_outline`, `section`, `summary`, `definition`, `formula`, `example`, `exercise`, `professor_emphasis`, `uncertainty`, `glossary_entry`, `flashcard_draft`, `question_draft`.

### QCM

Chaque version approuvable comporte : `question_type`, `prompt`, `options[]`, `correct_option_ids[]`, `explanation`, `topic_ids[]`, `evidence[]`, `review_state`. Pour `single_choice`, exactement une option est correcte ; pour `multi_select`, une ou plusieurs options. La règle de notation multi-sélection est définie et testée par le domaine, pas improvisée par le LLM.

### Proposition d'assemblage de quiz

Le plan contient : `intent`, `scope`, `candidate_question_ids[]`, `ordered_question_ids[]`, `topic_coverage[]`, `selection_rationale[]`, `excluded_reasons[]`, `model_run_id?`. Le validateur rejette tout ID qui ne figure pas dans le pool candidat initial.

### Suggestion de tag

Elle contient : `target_id`, `suggested_topic_id?`, `suggested_label?`, `relation_kind?`, `confidence?`, `evidence[]`, `reason`, `state`. L'acceptation est un événement explicite.

## Annexe C — Commandes de référence et exemples d'usage

```bash
# Initialisation et diagnostic
nemo init --vault ~/Documents/NemoVault
nemo doctor
nemo year new 2026-2027
nemo year use 2026-2027

# Matière et séance
nemo course new "Apprentissage automatique"
nemo session new --course <course-ref> --date 2026-11-06
nemo context use <session-ref>
nemo today

# Import interactif ou non interactif
nemo ingest add ~/Downloads/cours.m4a
nemo ingest add ~/Downloads/cours.m4a --source professor_lecture --session <session-ref> --no-interactive
nemo doc add ~/Downloads/support.pdf --course <course-ref> --source professor_material --session <session-ref>
nemo note attach ~/Pictures/notes.jpg --session <session-ref>

# Préparation locale des sources
nemo transcribe <audio-ref> --model small
nemo extract <document-ref>   # natif d'abord, OCR complémentaire si nécessaire
nemo process <session-ref>
nemo jobs list
nemo find "régularisation L2"

# Digest : IA obligatoire
nemo digest prepare <session-ref>
nemo digest run <session-ref> --provider local --model gemma4:e2b
nemo review <run-ref>
nemo runs diff <run-ref>

# Révision déterministe ou assistée
nemo quiz --course <course-ref> --topic regularisation --count 5 --mode deterministic
nemo quiz compose --goal "relier régularisation, surapprentissage et validation" --scope <course-ref> --mode assisted
nemo question report <question-ref>
nemo stats --course <course-ref>
nemo quiz web --lan --ttl 30

# Historique et sauvegarde
nemo history checkpoint --message "Digest validé de la séance"
nemo history log
nemo backup --verify
nemo backup list
nemo backup verify <backup-ref>
nemo restore <backup-path> --dry-run
```

## Annexe D — Règles d'implémentation à suivre dans les futures sessions

1. Avant d'ajouter une dépendance, vérifier sa licence, sa maintenance, son support de la cible Linux et son coût de compilation/exécution.
2. Tout adaptateur natif ou externe doit être derrière un port du domaine.
3. Aucun type Whisper, FFmpeg, PaddleOCR, Ollama ou Anthropic ne doit apparaître dans les entités du domaine.
4. Ajouter une migration et des tests d'intégrité à chaque changement du modèle de données.
5. Chaque traitement crée un job et un run traçable ; ne jamais considérer une sortie partielle comme complète.
6. Toute ressource importée reçoit une empreinte et une provenance.
7. Toute sortie IA exploitable passe le schéma, les contrôles de références et la revue définie.
8. Les commandes doivent être idempotentes autant que possible ; un retry ne doit pas dupliquer une ressource ou une tentative.
9. Les fonctionnalités web/mobile réutilisent les mêmes cas d'usage que le CLI ; aucune fonctionnalité ne rejoint le MVP sans réussir ses tests d'acceptation et son scénario de démonstration.
