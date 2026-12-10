---
title: "Nemo — Gestionnaire unifié des ressources"
subtitle: "Dossier de conception, d’implémentation et de passation"
date: "8 décembre 2026"
lang: fr-FR
---

**Document de référence pour reprise par un agent IA ou une équipe d’ingénierie**  
**Version :** 1.0  
**Projet :** Nemo — workspace Rust  
**Crate pivot visée :** `nemo-deps`  
**État du dépôt de référence inspecté :** archive `nemo-code-docs_20261206_093657.tar.gz` (6 décembre 2026)

> **Statut important :** ce document constitue la référence de conception. Aucun patch de gestionnaire de ressources décrit dans les échanges précédents n’a été appliqué par l’utilisateur. Le patch exploratoire « Phase 1 — Catalog Graph » doit être considéré comme non appliqué et non canonique. L’agent qui reprend le chantier doit repartir de l’état réel du dépôt au moment de son intervention.


# Sommaire

- **1.** Résumé exécutif
- **2.** Mandat donné à l’agent qui reprend le chantier
- **3.** Contexte fonctionnel et motivation
- **4.** Photographie technique du dépôt de référence
- **5.** Décisions d’architecture validées
- **6.** Architecture cible de `nemo-deps`
- **7.** Modèle déclaratif attendu
- **8.** Gestion des gestionnaires de paquets et de leurs propres prérequis
- **9.** Résolution du graphe et plan d’installation
- **10.** Exécution générique, téléchargements et bundles
- **11.** Installation depuis les sources : cas whisper.cpp
- **12.** Intégration du téléchargement des modèles ASR
- **13.** Stockage et cycle de vie des ressources gérées
- **14.** Sécurité, fiabilité et erreurs
- **15.** Interface utilisateur et intégration des commandes Nemo
- **16.** Migration et scripts existants
- **17.** Plan d’implémentation complet
- **18.** Stratégie de tests et critères d’acceptation globaux
- **19.** Points à vérifier ou à trancher pendant l’audit
- **20.** Livrables attendus de l’agent
- **21.** Prompt de reprise prêt à transmettre à un autre agent IA
- **22.** Fichiers de référence à inspecter en priorité
- **23.** Conclusion

---

# 1. Résumé exécutif

Nemo possède déjà une crate Rust appelée `nemo-deps`. Elle constitue le début d’un catalogue déclaratif des dépendances externes, mais elle n’est pas encore un moteur autonome complet. Une partie importante de la détection et de l’installation est toujours réalisée dans `nemo-cli`, les stratégies d’installation ne couvrent pas suffisamment les variantes de plateformes et d’archives, les dépendances transitives ne représentent pas encore tous les prérequis réels, et l’installation ne sait pas essayer proprement plusieurs candidats.

L’objectif est de faire évoluer **la crate existante `nemo-deps` en moteur générique et autonome de gestion des ressources de Nemo**. Elle doit offrir une infrastructure commune pour :

- les outils système et exécutables externes (FFmpeg, FFprobe, Poppler, Tesseract, Typst, etc.) ;
- les gestionnaires de paquets qui sont eux-mêmes des prérequis (APT, DNF, Pacman, Homebrew, WinGet) ;
- les programmes distribués par GitHub Releases ;
- les programmes distribués sous forme de binaire simple ou de bundle complet ;
- les runtimes et workers, notamment `nemo-faster-whisper-worker` ;
- les logiciels compilés depuis leurs sources, notamment `whisper.cpp` ;
- les fichiers et répertoires téléchargeables, dont les artefacts de modèles IA.

Le principe central est le suivant : **une seule infrastructure d’exécution, plusieurs catalogues métier déclaratifs**.

`nemo-deps` ne doit pas connaître les règles propres à l’ASR, à Typst, à FFmpeg ou à une fonctionnalité de Nemo. Il doit connaître les opérations génériques permettant de résoudre, télécharger, vérifier, extraire, installer, publier et contrôler une ressource. Les crates spécialisées décrivent leurs ressources et leurs exigences, puis utilisent cette infrastructure.

L’architecture cible est donc :

**Flux d’utilisation recommandé :**

- `nemo-cli` reçoit la commande, gère la confirmation et présente les événements de progression.
- `nemo-app` décide quelles ressources sont nécessaires au cas d’usage, puis demande leur résolution et leur exécution.
- `nemo-deps` réalise les opérations génériques : catalogue, graphe, processus, réseau, archives, stockage et vérification.
- `nemo-asr` conserve le catalogue et les validations métier des modèles ASR, mais utilise les primitives d’artefacts de `nemo-deps`.

Les dépendances exactes entre crates seront adaptées à l’architecture réelle de Nemo. La contrainte essentielle est que `nemo-deps` ne dépende d’aucune crate métier de Nemo.

Cette répartition décrit les responsabilités logiques ; elle n’impose pas de déplacer toutes les commandes dans `nemo-app` dès la première phase. La règle non négociable est que le moteur, les téléchargements, les archives et les processus d’installation ne doivent plus être codés dans le CLI.

Le chantier doit être réalisé progressivement, sans refonte générale de Nemo, sans multiplication inutile de crates, et sans supprimer les garanties déjà apportées par le téléchargeur de modèles ASR.

---

# 2. Mandat donné à l’agent qui reprend le chantier

## 2.1 Mission

Concevoir, implémenter, tester et intégrer un moteur unifié de gestion des ressources dans la crate existante `nemo-deps`, puis migrer les consommateurs de Nemo vers ce moteur.

Le résultat attendu n’est pas seulement une commande `nemo deps install` plus complète. C’est une infrastructure réutilisable, avec des contrats Rust propres, à partir de laquelle Nemo peut gérer les dépendances logicielles et les artefacts téléchargeables sans réimplémenter les mêmes mécanismes dans chaque crate.

## 2.2 Première action obligatoire : vérifier le dépôt réel

L’archive du 6 décembre 2026 sert de photographie technique de référence, mais elle peut être dépassée par le dépôt local ou la branche distante actuelle. Avant toute modification :

1. Inspecter `git status`, la branche, `HEAD` et les modifications locales.
2. Lire les `Cargo.toml` du workspace et des crates concernées.
3. Refaire l’inventaire de `nemo-deps`, `nemo-cli`, `nemo-app` et `nemo-asr`.
4. Vérifier les références aux scripts d’installation dans le CLI, les scripts de bootstrap, les workflows CI et les workflows de release.
5. Comparer l’état réel aux constats de ce document et signaler les écarts.
6. Ne jamais supposer qu’un fichier ou une fonction décrits ici est encore inchangé.

**Ne pas appliquer le patch exploratoire de phase 1 généré avant ce document.** Il n’a pas été appliqué par l’utilisateur et ne constitue pas la conception définitive. Ses idées doivent être réévaluées et réimplémentées proprement sur l’état courant du dépôt.

## 2.3 Méthode de travail attendue

- Avancer par phases courtes, cohérentes et vérifiables.
- Préserver le comportement existant tant que le remplacement n’est pas complet.
- Produire des patchs autonomes et applicables, plutôt que modifier le dépôt distant.
- Inclure les tests avec chaque changement de contrat.
- Vérifier l’application du patch avec `git apply --check` sur une copie ou un arbre propre correspondant au dépôt réel.
- Ne pas présenter comme « testé » un changement qui n’a pas été compilé ou exécuté.
- Ne pas lancer de formatage global pendant le développement : le projet reporte volontairement cette étape.
- Ne jamais proposer `cargo fmt --all` dans les commandes de travail. Pour la vérification habituelle, respecter le mécanisme du projet : `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh`.
- Les patchs destinés à l’utilisateur sont habituellement déposés dans `~/Téléchargements` et appliqués avec :

```bash
cd ~/dev/projets_rust/nemo
PATCH=~/Téléchargements/NOM_DU_PATCH.patch
git apply --check "$PATCH" && git apply "$PATCH"
```

- Ne pas effectuer de tar/untar de dépôt comme intermédiaire si un patch direct suffit.

## 2.4 Ce qui n’est pas demandé

- Créer une seconde crate générique de ressources alors que `nemo-deps` existe déjà, sauf nécessité technique démontrée (cycle Cargo réel ou séparation de responsabilité impossible autrement).
- Construire un système de plugins arbitraire ou un framework d’installation surabstrait.
- Réécrire en même temps l’architecture générale de `nemo-app`, `nemo-cli` ou `nemo-asr`.
- Remplacer les catalogues métier spécialisés par une description universelle opaque.
- Télécharger automatiquement tous les modèles lors de l’installation générale des dépendances.
- Désinstaller ou supprimer silencieusement des paquets gérés par le système.
- Exécuter des scripts d’installation externes modifiables comme mécanisme d’installation des dépendances à l’exécution de Nemo.

---

# 3. Contexte fonctionnel et motivation

## 3.1 Problème général

Une application comme Nemo dépend de nombreux composants qui ne sont pas tous du même type :

- des commandes système déjà disponibles sur la machine ;
- des paquets installables par le gestionnaire natif ;
- des binaires publiés en release ;
- des bundles contenant un exécutable, un runtime, des bibliothèques et des fichiers auxiliaires ;
- des outils qu’il faut compiler ;
- des fichiers de modèles volumineux avec une identité, une révision et des empreintes ;
- des gestionnaires ou outils qui sont eux-mêmes des prérequis d’autres installations.

Aujourd’hui, le catalogue indique déjà certaines informations, mais la logique opérationnelle est dispersée. Ajouter une nouvelle ressource peut donc impliquer de modifier le catalogue, le CLI, un script shell, un script PowerShell, la logique de release, des chemins d’installation et des tests distincts.

Cela crée plusieurs problèmes : duplication, incohérences Linux/macOS/Windows, installation incomplète des bundles, difficulté à garantir l’intégrité, mécanisme de fallback absent, dépendances transitives partielles et maintenance de scripts installés sur la machine de l’utilisateur.

## 3.2 Résultat fonctionnel recherché

Une nouvelle ressource doit pouvoir être ajoutée principalement par une déclaration décrivant :

- son identité et sa fonctionnalité ;
- son niveau de nécessité (requise, optionnelle, conditionnelle) ;
- les plateformes, architectures et ABI compatibles ;
- ses méthodes d’installation possibles et leur ordre de préférence ;
- les identifiants de paquets selon le gestionnaire ;
- le dépôt GitHub et les assets compatibles, le cas échéant ;
- le format d’archive et la structure à installer ;
- les prérequis de chaque méthode ;
- la politique de version ;
- les contrôles permettant de vérifier le résultat ;
- les indications manuelles lorsqu’une automatisation sûre n’est pas possible.

Le moteur doit ensuite effectuer les opérations génériques. Une nouvelle dépendance ne devrait pas demander de nouvelle fonction Rust dédiée à cette dépendance, sauf si elle introduit réellement un nouveau type de vérification ou une opération métier qui ne peut pas être exprimée par les contrats existants.

## 3.3 Pourquoi une crate autonome

Le moteur est une capacité technique transversale. Il ne doit pas dépendre des types métier d’une fonctionnalité Nemo. Une crate autonome permet :

- de centraliser les modèles de données et les erreurs ;
- de tester les opérations sans démarrer un vault ou le CLI ;
- d’empêcher les dépendances circulaires entre crates ;
- de fournir les mêmes primitives à `nemo-asr`, `nemo-app` et `nemo-cli` ;
- d’éviter que chaque fonctionnalité réimplémente HTTP, hashes, staging, extraction et publication.

La crate existante `nemo-deps` est le point de départ privilégié. Son nom peut rester en place pour éviter une migration purement cosmétique. Le terme « ressources » décrit le périmètre fonctionnel élargi, mais il n’oblige pas à renommer immédiatement la crate.

---

# 4. Photographie technique du dépôt de référence

## 4.1 Source inspectée et limites

Les constats de cette section proviennent de l’archive fournie :

`nemo-code-docs_20261206_093657.tar.gz` — archive de code et de documentation du 6 décembre 2026.

L’archive contient le workspace Rust et les fichiers de scripts, mais ne constitue pas une garantie de l’état du dépôt local au moment où l’agent interviendra. Le dossier `.git` et l’état des changements locaux ne doivent pas être déduits de cette archive.

Workspace observé : Rust edition 2024, `rust-version = 1.85`, crates `nemo-config`, `nemo-deps`, `nemo-domain`, `nemo-quiz`, `nemo-web`, `nemo-core`, `nemo-store`, `nemo-vault`, `nemo-media`, `nemo-asr`, `nemo-docs`, `nemo-llm`, `nemo-export`, `nemo-app` et `nemo-cli`.

## 4.2 État de `nemo-deps`

Dans l’archive :

- `crates/nemo-deps/Cargo.toml` dépend de `nemo-core`, `serde` et `thiserror`.
- Dans les manifests inspectés, `nemo-app` et `nemo-asr` ne dépendent pas encore de `nemo-deps` ; le CLI est son principal consommateur. Les intégrer au moteur sera une migration explicite.
- `src/lib.rs` décrit les plateformes Linux/macOS/Windows et les architectures x86_64/AArch64/Unsupported.
- `DependencyId` contient notamment Git, CMake, Make, compilateur C++, curl, tar, xz, Homebrew, WinGet, FFmpeg, FFprobe, Poppler, whisper-cli, worker faster-whisper Nemo, Tesseract, Typst, Ollama et llama.cpp.
- `DependencySpec` déclare une fonctionnalité, une importance, des candidats et un contrat de vérification.
- `InstallSource` comprend `Package`, `GithubRelease`, `Build`, `ModelDownload` et `UserProvided`.
- `GithubReleaseSource` décrit essentiellement un dépôt, un tag, une plateforme, un nom d’asset, un chemin de binaire dans l’archive et un nom de binaire final.
- `BuildSource` décrit le dépôt, le tag et une cible de build, mais délègue l’installation à des scripts externes dans le chemin CLI actuel.
- `ModelDownloadSource` existe dans le modèle, mais le téléchargement réel des modèles ASR est géré par `nemo-asr`, pas par une entrée opérationnelle de ce catalogue.
- `ResolutionContext` contient la plateforme, l’architecture et le gestionnaire de paquets détecté.
- `resolve_plan` détecte les cycles et ordonne des prérequis, mais sélectionne le premier candidat compatible avec `.find()` ; il ne construit pas un ensemble de candidats alternatifs à exécuter l’un après l’autre.

La crate contient aussi `asr_context.rs` : le contexte et la politique de nécessité de certains moteurs sont liés à `nemo-core` et au type de moteur ASR. Ce couplage doit disparaître du moteur générique. La politique indiquant si le worker faster-whisper ou `whisper-cli` est requis dépend du moteur ASR choisi par Nemo ; elle doit être décidée par le consommateur applicatif, puis transmise comme sélection de ressources racines au moteur.

## 4.3 État de l’installation dans `nemo-cli`

Dans l’archive, `crates/nemo-cli/src/cli/dependency_commands.rs` réalise une partie importante du travail :

- diagnostic des dépendances ;
- sélection du gestionnaire de paquets ;
- installation des paquets ;
- installation d’un binaire de release GitHub ;
- déclenchement de la compilation de whisper.cpp ;
- vérification de la disponibilité des exécutables et du worker.

Le fichier contient notamment `run_package_install`, `install_github_release_binary`, `install_whisper`, `support_script`, ainsi que des fonctions de détection et de vérification des outils.

L’installation des paquets est exécutée par des processus directs, ce qui est une bonne base à conserver : il ne faut pas remplacer cela par `sh -c` ou une interpolation de commande shell.

En revanche, les mécanismes d’installation GitHub et de compilation utilisent aujourd’hui des scripts de support. `support_script` recherche ceux-ci dans le répertoire de données Nemo (`dependency-scripts`) ou dans le dépôt source. Cette architecture donne à des scripts installés une influence directe sur le comportement d’installation de l’application.

`nemo-cli/Cargo.toml` porte par ailleurs des dépendances `reqwest`, `semver`, `sha2` et `hex` liées notamment à l’orchestration actuelle. Ces responsabilités devront être réévaluées et, lorsque le moteur générique les prend en charge, déplacées vers `nemo-deps`.

## 4.4 Problème de dépendances transitives des gestionnaires

Le catalogue sait déjà déclarer des prérequis pour certains candidats. Les constantes observées incluent des prérequis Homebrew et WinGet.

Cependant, `PackageManager::dependency_id()` retourne une identité pour Homebrew et WinGet, mais pas pour APT, DNF ou Pacman. Les candidats de paquets Linux ne modélisent donc pas systématiquement leur gestionnaire comme ressource préalable.

C’est un point explicitement identifié par l’utilisateur et une exigence du nouveau système : **un candidat utilisant un gestionnaire de paquets doit toujours déclarer le gestionnaire comme prérequis, quel que soit le système concerné.**

Exemple : si FFmpeg est installé via APT, le graphe de ce candidat doit d’abord vérifier APT. Si APT n’est pas disponible, Nemo ne lance pas une installation de FFmpeg via une commande inexistante. Il peut alors choisir une autre méthode compatible si elle est déclarée, ou présenter une résolution manuelle.

Nuance importante : APT n’est un prérequis que pour l’installation par APT. Si FFmpeg est déjà présent et validé, l’absence d’APT ne doit pas empêcher Nemo d’utiliser FFmpeg.

## 4.5 Résolution et fallback actuels

`resolve_plan` effectue une résolution récursive et détecte un cycle. Il sélectionne un seul candidat par dépendance. L’exécuteur CLI n’a donc pas de séquence générique « tenter ce candidat, réessayer, puis essayer le suivant ».

Le futur plan doit conserver l’ordre des candidats, leurs prérequis propres, leur compatibilité de cible et les raisons pour lesquelles un candidat peut être ignoré ou abandonné.

## 4.6 État des méthodes et limites actuelles

| Méthode actuelle | État observé | Limite à traiter |
|---|---|---|
| Gestionnaire de paquets | Paquets APT, DNF, Pacman, Homebrew et WinGet déclarés | Gestionnaire pas toujours modélisé comme prérequis transitif ; exécution dans le CLI |
| GitHub Release | Un candidat Typst Linux x86_64 est déclaré | Modèle limité à un asset et un binaire ; pas de layout Bundle complet, sélection OS/architecture/ABI ou hash assez riche |
| Build depuis les sources | Whisper.cpp déclaré avec prérequis | Exécution via scripts shell/PowerShell externes |
| Modèles | Téléchargement robuste dans `nemo-asr` | Mécanisme distinct ; primitives HTTP/hash/staging potentiellement réutilisables |
| Installation manuelle | `UserProvided` / guidage | Doit rester un candidat de dernier recours avec un message exploitable |

## 4.7 Commandes et comportement existants à préserver

La documentation actuelle expose notamment :

```bash
nemo doctor
nemo deps list
nemo deps install --needed
nemo deps install --all
```

Le comportement fonctionnel à préserver :

- `nemo doctor` est en lecture seule ; il ne répare rien et ne télécharge pas de modèle.
- `nemo deps install --needed` sélectionne les ressources Required et leurs prérequis.
- `nemo deps install --all` ajoute les Optional, sans transformer tous les prérequis conditionnels en installations indépendantes.
- Les prérequis conditionnels ne sont affichés que s’ils sont nécessaires à un candidat retenu.
- Le plan est présenté avant confirmation.
- En non-interactif ou en mode JSON, la confirmation explicite est nécessaire selon les règles documentées, notamment `--yes`.
- Les paquets installés par les gestionnaires système restent sous la responsabilité de ces gestionnaires et ne sont pas désinstallés par Nemo.

## 4.8 État du téléchargement des modèles ASR

`nemo-asr/src/model_catalog.rs` et `nemo-asr/src/model_download.rs` constituent déjà un système spécialisé relativement robuste :

- modèles logiques distincts des formats propres à faster-whisper et whisper.cpp ;
- révisions Hugging Face immuables ;
- manifestes de fichiers requis ;
- résolution des tailles et empreintes ;
- SHA-256 pour les objets LFS/Xet et SHA-1 Git pour les blobs ordinaires ;
- fichiers `.partial` reprenables ;
- vérification de l’intégrité avant publication ;
- staging et renommage atomique du répertoire final ;
- reçu de manifeste et commande de vérification.

Il ne faut pas jeter ni affaiblir ce système. L’objectif est de mutualiser ses primitives techniques avec le moteur de ressources, sans déplacer la connaissance métier de l’ASR dans `nemo-deps`.

## 4.9 Le worker faster-whisper

Dans le contexte de la conversation, l’utilisateur a publié le dépôt du worker `Dasero197/nemo_faster_whisper_worker` et sa release `v0.1.0`.

À la photographie inspectée, le catalogue Nemo déclarait toujours le worker avec une source `UserProvided` plutôt qu’un candidat `GithubRelease`. C’est pourquoi publier une release ne suffisait pas à rendre le worker installable par `nemo deps install`.

Le worker est un bon cas d’essai du nouveau moteur car il peut être distribué sous forme de bundle contenant plus qu’un exécutable unique : runtime Python, paquetages, bibliothèques, données ou autres fichiers nécessaires. Le futur moteur doit pouvoir sélectionner un asset correspondant à la plateforme et à l’architecture, vérifier l’archive et installer l’arborescence complète sans aplatir le bundle.

Ne pas inventer les noms d’assets ni leur matrice de plateformes : l’agent doit inspecter les releases et workflows réels du dépôt worker avant de remplir le catalogue.

## 4.10 Chantier de transcription ASR en cours — séparé du gestionnaire de ressources

Un chantier distinct de résilience ASR a déjà fait l’objet de plusieurs patchs successifs : récupération des sorties, quarantaine de segments anormaux, édition/validation explicite des transcriptions, réconciliation, intégration et télémétrie de progression faster-whisper.

L’erreur de départ était : `position audio supérieure à la durée`, dans le protocole du worker faster-whisper. Le dernier correctif de télémétrie a passé les vérifications locales selon le retour utilisateur, mais le test de transcription réel n’est pas encore entièrement confirmé. La commande d’essai indiquée était :

```bash
nemo transcribe 01a20e2dec84ad12 --language fr --enhance lecture-room
```

L’utilisateur a indiqué que la transcription prenait du temps et qu’il n’avait pas encore terminé tous les tests.

Ce point doit être gardé en contexte, mais **ne doit pas être confondu avec le chantier du gestionnaire de ressources**. Ne pas considérer l’absence d’un retour final de transcription comme une autorisation de réécrire le protocole ASR. Ne pas affaiblir la validation des vrais timestamps de segments pour corriger une anomalie de télémétrie de progression.

---

# 5. Décisions d’architecture validées

Les points ci-dessous sont les décisions de conception retenues dans les échanges avec l’utilisateur.

## 5.1 Un seul moteur commun dans la crate existante

Faire évoluer `nemo-deps` en crate autonome qui regroupe les structures, le catalogue générique, la résolution, les exécuteurs et les mécanismes de stockage nécessaires.

Ne pas créer par défaut une nouvelle crate `nemo-resources`, `nemo-installer` ou équivalente. Une séparation supplémentaire n’est acceptable que si l’audit démontre une raison concrète de dépendance ou de compilation.

## 5.2 Un moteur, plusieurs descriptions spécialisées

Le moteur prend en charge les opérations communes, mais les domaines conservent leurs propres règles :

- le catalogue des outils système appartient au domaine des dépendances externes ;
- le catalogue des modèles ASR appartient à `nemo-asr` ;
- un futur catalogue d’autres modèles peut appartenir à la crate de fonctionnalité concernée.

Un consommateur doit pouvoir exprimer un artefact à télécharger et le transmettre au moteur générique. Le moteur ne doit pas savoir qu’il s’agit d’un modèle ASR, d’un poids de réseau neuronal, d’un runtime ou d’un worker.

## 5.3 Le gestionnaire de paquets est une ressource à part entière

Chaque gestionnaire de paquets doit avoir :

- une identité catalogue ;
- une méthode de détection ;
- une méthode de vérification de disponibilité et, éventuellement, de version ;
- une politique d’installation (automatique, guidée ou non prise en charge) ;
- les prérequis éventuels de sa propre installation.

Un candidat qui utilise un gestionnaire ajoute ce gestionnaire comme prérequis transitif. Cela s’applique à APT, DNF, Pacman, Homebrew et WinGet.

## 5.4 Installation automatique seulement lorsqu’elle est maîtrisée

Certains gestionnaires ou composants peuvent être installés automatiquement dans des conditions précises. D’autres doivent être signalés à l’utilisateur, avec des instructions claires.

Cette politique doit être déclarative et liée au gestionnaire, à la plateforme et au contexte. Ne jamais supposer qu’il est possible ou sûr d’installer automatiquement n’importe quel package manager.

Valeurs de politique proposées :

- `AlreadyInstalledRequired` : le gestionnaire doit déjà exister ; sinon ce candidat est bloqué.
- `Guided` : expliquer comment l’installer, sans lancer de bootstrap.
- `Automatic` : le moteur possède une recette explicite, vérifiée et adaptée à la cible ; cette opération doit être clairement présentée et confirmée.
- `Unsupported` : aucune installation automatique fiable n’est déclarée.

Pour les premières phases, APT, DNF et Pacman doivent être détectés selon la distribution, puis guidés si absents. Homebrew et WinGet doivent également disposer d’un mode guidé sûr par défaut. L’automatisation de leur bootstrap pourra être ajoutée uniquement après qualification de chaque procédure et de ses implications.

## 5.5 Les dépendances sont des graphes, pas des listes plates

Une ressource peut dépendre d’autres ressources, qui peuvent à leur tour en dépendre.

Exemples :

- FFmpeg installé par APT → APT doit être disponible.
- Typst installé par une archive `.tar.xz` → l’archiveur ou les primitives d’extraction nécessaires doivent être disponibles ; idéalement l’extraction est intégrée à Nemo et ne nécessite plus `tar`/`xz` externes.
- whisper.cpp compilé depuis les sources → Git, CMake et une toolchain C++ compatible sont requis.
- un worker en bundle peut avoir des exigences de runtime ou de bibliothèques spécifiques, déclarées dans son descripteur et contrôlées après installation.

La résolution doit :

- explorer récursivement les prérequis du candidat retenu ;
- dédupliquer les ressources communes ;
- produire un ordre topologique stable ;
- détecter les cycles et indiquer leur chemin ;
- ne résoudre que les prérequis du candidat effectivement envisagé ;
- ne pas rendre globalement obligatoire une dépendance utilisée uniquement pour une installation particulière.

## 5.6 Retry, puis fallback

La politique retenue est : **réessayer la méthode actuelle lorsqu’une erreur récupérable le justifie, puis passer au candidat compatible suivant lorsque les tentatives sont épuisées.**

Le fallback ne doit pas contourner un refus de sécurité, une erreur d’intégrité ou une annulation explicite.

Catégories de comportement :

| Catégorie d’erreur | Retry sur le même candidat | Fallback vers le candidat suivant |
|---|---:|---:|
| Timeout réseau, connexion interrompue, HTTP 5xx | Oui, avec temporisation | Oui après épuisement |
| HTTP 429 avec `Retry-After` | Oui, selon l’indication du serveur et une limite maximale | Oui si la limite est atteinte et que l’erreur reste récupérable |
| Asset ou paquet indisponible pour cette cible | Non ou tentative minimale si l’erreur est ambiguë | Oui, candidat suivant compatible |
| Gestionnaire absent ou prérequis non satisfaisable | Pas d’exécution de la méthode | Oui, si un autre candidat n’exige pas ce prérequis |
| Refus d’autorisation / élévation refusée | Non | Non par défaut ; rapporter la cause |
| Annulation par l’utilisateur | Non | Non |
| SHA-256 invalide, archive malformée ou signature invalide | Non | Non ; arrêt de sécurité |
| Chemin d’extraction dangereux ou contenu incohérent | Non | Non ; arrêt de sécurité |
| Erreur transitoire du gestionnaire (verrou temporaire, dépôt indisponible) | Oui, selon classification | Oui après épuisement si la classification l’autorise |

Valeur initiale proposée : deux tentatives au total pour une erreur temporaire (une première tentative et un retry), avec backoff et plafond configurables. Ce nombre est une valeur par défaut d’implémentation, pas un contrat rigide : il doit être centralisé et couvert par tests.

Chaque tentative doit être enregistrée dans le rapport. Les fichiers temporaires créés par un candidat abandonné doivent être nettoyés ou conservés uniquement selon une règle explicite de reprise. Une installation déjà validée ne doit jamais être supprimée arbitrairement pour tenter le candidat suivant. Les prérequis système éventuellement installés ne sont pas désinstallés lors d’un fallback.

---

# 6. Architecture cible de `nemo-deps`

## 6.1 Responsabilités de la crate

`nemo-deps` doit être responsable de :

1. Types génériques de ressources, cibles et politiques.
2. Catalogue déclaratif des ressources génériques Nemo.
3. Détection de l’environnement utile à la résolution.
4. Résolution des candidats et du graphe de prérequis.
5. Construction d’un plan explicable avant exécution.
6. Exécuteurs de méthodes d’installation génériques.
7. Processus externes, téléchargements HTTP et gestion des archives.
8. Vérification d’intégrité et de version.
9. Staging, publication atomique et reçus d’installation.
10. Verrouillage, progression, erreurs structurées et rapports.
11. Primitives partageables de transfert d’artefacts pour les autres crates.

## 6.2 Ce qui ne doit pas entrer dans `nemo-deps`

La crate ne doit pas dépendre de :

- `nemo-core` ;
- `nemo-asr` ;
- `nemo-app` ;
- `nemo-cli` ;
- concepts de vault, session, cours ou métier Nemo.

Elle ne doit pas connaître `AsrEngineId`, `AsrModelId`, la sélection du moteur ASR ou le profil audio. Elle ne doit pas contenir de décision comme « le worker faster-whisper est requis si le moteur ASR est faster-whisper ». Cette décision est prise par l’application ou la fonctionnalité concernée, qui demande ensuite l’installation de la bonne ressource racine.

## 6.3 Consommateurs

| Consommateur | Responsabilité cible |
|---|---|
| `nemo-deps` | Mécanismes génériques et catalogue de ressources système |
| `nemo-asr` | Catalogue des modèles ASR, manifestes, validations sémantiques et protocoles ASR ; utilise les primitives de téléchargement et de publication partagées |
| `nemo-app` | Politique fonctionnelle, choix des ressources nécessaires, orchestration des cas d’usage et intégration au cycle applicatif |
| `nemo-cli` | Arguments CLI, confirmations, affichage du plan, progression et rapports ; aucun moteur d’installation spécifique |
| `nemo-doctor` / diagnostics applicatifs | Lecture des états remontés par le moteur, sans réparation implicite |

La migration exacte des fonctions CLI vers `nemo-app` dépendra de l’architecture réelle présente à l’audit. Il faut éviter une refonte prématurée. La règle de séparation demeure : l’exécution technique générique appartient à `nemo-deps`, la politique métier à l’application, l’interface au CLI.

## 6.4 Organisation interne possible

Une organisation indicative, à adapter aux conventions existantes :

```text
crates/nemo-deps/src/
  lib.rs
  catalog/
    mod.rs
    dependencies.rs
    package_managers.rs
  model/
    resource.rs
    target.rs
    candidate.rs
    version.rs
    verification.rs
  detect/
    mod.rs
    platform.rs
    package_manager.rs
    executable.rs
  resolve/
    mod.rs
    graph.rs
    candidates.rs
    plan.rs
  execute/
    mod.rs
    engine.rs
    retry.rs
    package_manager.rs
    github_release.rs
    direct_download.rs
    source_build.rs
    manual.rs
  transfer/
    mod.rs
    http.rs
    progress.rs
    integrity.rs
    resume.rs
  archive/
    mod.rs
    format.rs
    extract.rs
    safety.rs
  store/
    mod.rs
    paths.rs
    staging.rs
    registry.rs
    lock.rs
  report/
    mod.rs
    errors.rs
    events.rs
    result.rs
```

Ne pas créer mécaniquement chaque fichier si le volume réel ne le justifie pas. La séparation fonctionnelle importe davantage que le nombre de modules.

---

# 7. Modèle déclaratif attendu

Cette section décrit les informations que le catalogue doit pouvoir représenter. Les noms ci-dessous sont conceptuels ; ils peuvent être adaptés aux conventions Rust existantes. Il ne faut pas recopier aveuglément ces signatures sans examiner l’état réel du code.

## 7.1 Identité et niveau d’importance

Une ressource doit posséder un identifiant stable, un nom lisible et les informations nécessaires au diagnostic :

- ID stable ;
- fonctionnalité associée ;
- importance : `Required`, `Optional` ou `Conditional` ;
- description courte ;
- vérification déclarée ;
- candidats d’installation ordonnés ;
- licence et attribution, lorsque pertinent ;
- éventuellement une version installée ou un reçu.

Conserver le modèle actuel `DependencyId` autant que possible et l’étendre plutôt que de créer une hiérarchie d’abstractions sans bénéfice réel.

## 7.2 Cibles

Une simple plateforme OS n’est pas suffisante pour sélectionner des assets fiables.

La cible doit pouvoir exprimer au minimum :

- OS : Linux, macOS, Windows ;
- architecture : x86_64, AArch64 ;
- ABI ou environnement binaire pertinent : GNU/glibc, musl, ABI Windows, macOS ;
- éventuellement la version minimale de l’OS ou une contrainte de runtime.

Les triples Rust peuvent être utilisés lorsqu’ils représentent correctement la compatibilité, mais ils ne remplacent pas les informations d’ABI lorsqu’un asset est distribué en variantes musl/glibc ou équivalentes.

Ne pas élargir la matrice officiellement prise en charge sans tests. Dans la photographie du 6 décembre, les cibles de release Nemo déclarées étaient Linux x86_64, macOS x86_64 et AArch64, Windows x86_64. La prise en charge future d’autres cibles doit être déclarée explicitement.

## 7.3 Candidats d’installation

Une ressource peut avoir plusieurs méthodes possibles. Chaque candidat doit porter :

- son ordre/priorité explicite ;
- son type de source ;
- ses contraintes OS/architecture/ABI ;
- sa politique de version ;
- ses prérequis ;
- sa capacité : automatisable, guidée ou manuelle ;
- ses exigences d’intégrité ;
- la méthode de vérification après installation ;
- sa politique de retry et son comportement de fallback, ou un profil par défaut.

Exemple de chaîne possible, **non universelle** : gestionnaire de paquets → release GitHub → build depuis les sources → installation guidée. L’ordre effectif doit être défini dans le catalogue pour chaque ressource. Une source GitHub qualifiée peut être préférable à un paquet obsolète ; pour une autre ressource, le gestionnaire natif peut être préférable.

## 7.4 Méthodes minimales à prendre en charge

### A. Gestionnaire de paquets natif

Décrire :

- gestionnaire ;
- OS/distribution/architecture ;
- identifiant exact du paquet ;
- version minimale, épinglée ou dernière version ;
- options d’installation ;
- éventuelles étapes préalables (par exemple mise à jour de l’index de paquets) ;
- manière de détecter le gestionnaire ;
- droits nécessaires ;
- prérequis déclarés.

Les invocations doivent rester des appels directs de programme avec arguments séparés. Ne pas construire une ligne shell à partir d’une chaîne déclarative.

### B. GitHub Releases

Le modèle doit dépasser le cas actuel d’un unique binaire Linux `.tar.xz`.

Décrire au minimum :

- dépôt GitHub propriétaire/nom ;
- politique de tag ou version ;
- ensemble ou table d’assets compatibles avec chaque cible ;
- nom exact de l’asset ou sélecteur déterministe ;
- format : binaire brut, ZIP, TAR, TAR.GZ, TAR.XZ, etc. ;
- hash SHA-256 attendu ou digest publié ;
- taille attendue lorsqu’elle est connue ;
- chemin racine à extraire ou structure à conserver ;
- layout d’installation ;
- point d’entrée exécutable ;
- probe de version/santé ;
- exigences de licences et de notices.

Une release peut être composée de plusieurs assets. Le modèle doit donc pouvoir décrire plusieurs fichiers et un bundle complet, pas seulement un chemin de binaire à extraire.

### C. Téléchargement direct d’un artefact

Cette méthode est utile pour un fichier ou une arborescence publiée hors GitHub Releases. Elle doit rester aussi déclarative : URL ou mécanisme de résolution autorisé, version/revision immuable, hash, taille, format, layout et destination.

Les URL arbitraires injectées dynamiquement par une entrée non fiable ne doivent pas être autorisées. Utiliser HTTPS, limiter les redirections et contrôler les hôtes attendus.

### D. Build depuis les sources

Une recette de build doit pouvoir décrire :

- dépôt et révision épinglée ;
- submodules requis, si nécessaire ;
- répertoire de travail ;
- étapes de préparation ;
- exécutable et arguments de chaque processus ;
- variables d’environnement explicites ;
- cible de compilation ;
- options CMake/features ;
- emplacement des outputs ;
- vérification après compilation ;
- prérequis de build.

Les étapes doivent être représentées par des commandes structurées (programme + tableau d’arguments + environnement contrôlé), pas par des scripts shell/PowerShell externes, ni par un texte arbitraire passé à `sh -c`.

### E. Installation guidée

Si aucune méthode automatisée ne peut être garantie, le catalogue doit fournir :

- un message précis sur la raison de l’absence d’installation automatique ;
- un lien vers la source officielle ;
- des instructions propres à l’OS ;
- le nom ou chemin de l’exécutable attendu ;
- la commande de vérification ;
- les prochaines actions pour que Nemo détecte la ressource après installation.

Ne pas prétendre que la ressource a été installée lorsqu’une action manuelle reste nécessaire.

## 7.5 Layouts d’installation

Au minimum :

| Layout | Utilisation |
|---|---|
| `RawExecutable` | Un fichier exécutable directement téléchargé |
| `SingleExecutableArchive` | Un exécutable extrait d’une archive |
| `Bundle` | Une arborescence complète conservée, avec un point d’entrée relatif |
| `DirectoryArtifact` | Répertoire de données sans exécutable principal |
| `SystemPackage` | Installation gérée par un gestionnaire du système |
| `SourceBuildOutput` | Artefacts produits par une compilation locale |

Le worker faster-whisper est un cas de test pour `Bundle`. Il ne faut pas extraire uniquement son binaire si des bibliothèques, un runtime ou des données sont nécessaires à l’exécution.

## 7.6 Formats d’archives

Le moteur doit ajouter le support en fonction des usages réels, et non tenter de prendre en charge tous les formats de la planète dès la première version.

Base proposée :

- binaire brut ;
- ZIP ;
- TAR non compressé ;
- TAR.GZ ;
- TAR.XZ.

D’autres formats (par exemple Zstandard ou 7z) ne sont à ajouter qu’en présence d’un asset qui le justifie.

La manipulation des archives doit être intégrée au moteur Rust. Un utilisateur ne devrait pas être obligé d’installer `tar`, `xz` ou un outil tiers uniquement pour qu’une release Nemo puisse extraire une archive.

## 7.7 Vérification

Les probes existantes (`--version`, exécutable unique, plusieurs exécutables, compilateur, worker) doivent être conservées et généralisées sans les réduire à une hypothèse universelle.

Exemples de vérification :

- commande `--version` ;
- version conforme à une contrainte semver ;
- plusieurs exécutables tous présents ;
- manifeste du worker valide ;
- version et protocole du worker compatibles ;
- fichiers obligatoires d’un bundle présents ;
- checksum de tous les artefacts ;
- probe de santé propre à un runtime.

Une ressource installée mais dont la vérification échoue ne doit pas être publiée comme installation saine.

---

# 8. Gestion des gestionnaires de paquets et de leurs propres prérequis

## 8.1 Gestionnaires concernés

Le système actuel connaît :

| Gestionnaire | Environnements typiques | Détection existante à conserver ou réévaluer |
|---|---|---|
| APT (`apt-get`) | Debian, Ubuntu et dérivées | `/etc/os-release` (`ID`, `ID_LIKE`) et disponibilité réelle de la commande |
| DNF (`dnf`) | Fedora, RHEL, CentOS, Rocky, AlmaLinux, Oracle Linux, Amazon Linux | `/etc/os-release` et disponibilité de la commande |
| Pacman (`pacman`) | Arch, Manjaro, EndeavourOS, Artix | `/etc/os-release` et disponibilité de la commande |
| Homebrew (`brew`) | macOS, éventuellement Linux si ce support est retenu | commande et contexte d’installation |
| WinGet (`winget`) | Windows | présence et capacité d’exécution de WinGet |

La table doit être vérifiée sur le dépôt courant. Elle n’implique pas que toutes les distributions dérivées sont officiellement prises en charge par Nemo.

## 8.2 Modéliser le gestionnaire comme ressource

Chaque gestionnaire devient un nœud de ressource. Il peut avoir un statut :

- présent et utilisable ;
- présent mais version/capacité insuffisante ;
- absent ;
- détecté mais non exploitable dans le contexte courant ;
- installation guidée requise ;
- installation automatique possible si une recette qualifiée existe.

Un candidat `PackageSource { manager: Apt, package_id: "ffmpeg" }` doit avoir APT dans ses prérequis. Même principe pour tous les autres gestionnaires.

## 8.3 Précondition avant commande

Avant d’exécuter `apt-get install`, `dnf install`, `pacman -S`, `brew install` ou `winget install`, le moteur confirme :

1. le gestionnaire déclaré correspond à la cible et à la distribution ;
2. le programme existe et peut être lancé ;
3. les droits requis sont disponibles ou peuvent être demandés proprement ;
4. les prérequis de bootstrap du gestionnaire sont satisfaits ;
5. l’utilisateur a accepté le plan si une confirmation est requise.

## 8.4 Installation automatique ou guidée

Le fait qu’un gestionnaire soit représenté dans le graphe ne signifie pas que Nemo doit systématiquement essayer de l’installer lui-même.

Une politique explicite contrôle cette décision. En l’absence de recette de bootstrap fiable, l’étape est guidée et bloque uniquement le candidat qui en dépend. Le moteur peut alors examiner un autre candidat de la même ressource, si celui-ci est indépendant du gestionnaire manquant.

Ne pas utiliser un script distant non épinglé pour installer un gestionnaire. Toute future méthode de bootstrap automatique doit respecter les mêmes règles de pinning, intégrité, transparence, confirmation et vérification que les autres ressources.

---

# 9. Résolution du graphe et plan d’installation

## 9.1 Séparer détection, planification et exécution

Le moteur doit distinguer trois opérations :

1. **Inspecter** : observer l’état réel des ressources sans modification.
2. **Planifier** : sélectionner les candidats compatibles, résoudre leurs prérequis, ordonner les opérations et expliquer les choix.
3. **Exécuter** : lancer le plan après approbation.

Cette séparation permet à `nemo doctor` d’être strictement en lecture seule et au CLI de présenter un plan compréhensible avant l’installation.

## 9.2 Résolution des candidats

Pour chaque ressource racine :

1. Vérifier si elle est déjà installée et saine. Si oui, aucun prérequis d’installation n’est requis.
2. Obtenir la liste ordonnée de candidats du catalogue.
3. Filtrer ceux qui ne correspondent pas à l’OS, l’architecture, l’ABI, à la version ou aux contraintes déclarées.
4. Pour chaque candidat restant, résoudre ses prérequis.
5. Si les prérequis sont impossibles à satisfaire ou uniquement guidés, marquer ce candidat bloqué et évaluer le suivant.
6. Dédupliquer les nœuds partagés.
7. Détecter les cycles.
8. Construire un plan avec la stratégie retenue et les alternatives disponibles.
9. Afficher la raison du choix et les limites avant exécution.

La résolution ne doit pas « sélectionner le premier candidat » sans garder trace des alternatives. Le résultat doit inclure les candidats de repli et les raisons de leur disponibilité ou de leur rejet.

## 9.3 Dépendances conditionnelles

Les outils nécessaires uniquement à une méthode particulière restent conditionnels. Par exemple :

- Git, CMake et compilateur C++ sont nécessaires si le candidat whisper.cpp choisi est un build source ;
- ils ne sont pas requis si whisper.cpp est déjà installé ou qu’un candidat binaire est choisi ;
- APT n’est requis que si une méthode d’installation utilise APT ;
- `tar`/`xz` ne devraient plus être requis après intégration des extracteurs dans Nemo.

Le graphe décrit les prérequis de la méthode, pas les dépendances runtime universelles de la fonctionnalité.

## 9.4 Résultat du plan

Le plan devrait présenter, pour chaque étape :

- la ressource ;
- son état actuel ;
- l’action envisagée ;
- la source/candidat sélectionné ;
- ses prérequis ;
- les versions et cibles ;
- l’élévation de privilèges éventuelle ;
- l’espace disque approximatif si disponible ;
- les vérifications prévues ;
- les candidats de repli ;
- les actions qui nécessitent une intervention humaine.

Le moteur peut fournir un format structuré sérialisable (JSON) pour les interfaces et les diagnostics.

---

# 10. Exécution générique, téléchargements et bundles

## 10.1 Exécuteur de processus

Un exécuteur commun doit :

- lancer directement un programme avec un tableau d’arguments ;
- contrôler le répertoire courant et les variables d’environnement ;
- récupérer le code de retour et les sorties utiles ;
- supporter le streaming de progression/logs ;
- propager l’annulation ;
- distinguer les erreurs de permission, d’environnement, de programme absent et de code retour ;
- éviter toute interprétation shell des arguments.

Une abstraction de runner injectable peut servir aux tests, mais elle doit rester légère. Il n’est pas nécessaire de bâtir un framework de processus complexe.

## 10.2 Client HTTP commun

Le moteur doit fournir un mécanisme de transfert partagé :

- HTTPS obligatoire par défaut ;
- politique de redirection bornée et contrôlée ;
- timeouts de connexion et de lecture ;
- téléchargement en flux, pas de chargement complet de gros fichiers en mémoire ;
- suivi des octets et progression ;
- reprise si le protocole et les métadonnées le permettent ;
- fichiers temporaires `.partial` ;
- contrôle de taille ;
- vérification hash ;
- synchronisation disque avant publication ;
- erreurs structurées et temporisation retry.

Le moteur doit éviter que chaque crate crée sa propre implémentation HTTP légèrement différente.

## 10.3 Intégrité cryptographique

Pour les ressources téléchargées, déclarer les attentes d’intégrité :

- algorithme (SHA-256 au minimum ; SHA-1 Git uniquement lorsque nécessaire pour vérifier la convention d’un dépôt) ;
- digest attendu ;
- taille attendue quand disponible ;
- identité de la révision source ;
- origine des métadonnées de digest.

Une erreur de hash est une erreur de sécurité non récupérable par fallback automatique. L’utilisateur doit être averti ; les fichiers téléchargés ne doivent pas être publiés.

Pour les releases GitHub, préférer un digest publié par la release ou un checksum épinglé et vérifié dans le catalogue. Si un asset ne fournit aucun moyen d’intégrité suffisant, le catalogue doit déclarer explicitement la politique, et l’installation automatique ne doit pas prétendre offrir une validation qu’elle ne fait pas.

## 10.4 Téléchargements repris

Le moteur peut reprendre un `.partial` uniquement si les métadonnées de transfert permettent de démontrer que le contenu partiel correspond toujours à la même ressource, version et asset. Sinon, il recommence proprement.

Les fichiers partiels doivent être des fichiers réguliers, contrôlés sans suivre les liens symboliques. Un répertoire de staging ne doit jamais être partagé entre deux ressources sans isolation.

## 10.5 Extraction sécurisée

L’extraction est faite par le moteur Rust, sans invoquer `tar`, `unzip` ou `xz` externes.

Mesures obligatoires :

- refuser les chemins absolus ;
- refuser les segments `..` ;
- empêcher les sorties de la racine de staging ;
- traiter correctement les séparateurs Windows et les préfixes de lecteurs ;
- contrôler les liens symboliques et liens physiques ;
- refuser les liens qui sortent de l’arborescence ;
- éviter les écrasements non déclarés ;
- limiter le nombre de fichiers et la taille décompressée lorsque possible ;
- empêcher les attaques de type archive bomb ;
- appliquer les permissions attendues sans rendre exécutables tous les fichiers ;
- ne publier le bundle que lorsque l’extraction et les validations sont terminées.

Par défaut, les liens symboliques d’archives peuvent être refusés, sauf besoin explicite qualifié et test de confinement.

## 10.6 Bundle complet

Un bundle doit pouvoir déclarer :

- un répertoire racine ;
- plusieurs fichiers ou assets ;
- un point d’entrée relatif ;
- les bibliothèques ou données obligatoires ;
- les variables d’environnement nécessaires ;
- les probes après installation ;
- les contraintes OS/architecture/ABI ;
- la politique de mise à jour et de remplacement.

Il ne faut pas aplatir un bundle en copiant seulement son exécutable principal.

---

# 11. Installation depuis les sources : cas whisper.cpp

Le cas whisper.cpp est le modèle de validation de la stratégie `BuildFromSource`.

La photographie actuelle décrit un dépôt `ggml-org/whisper.cpp`, un tag épinglé (`v1.9.5` dans la documentation inspectée), des submodules et la compilation de la cible `whisper-cli`.

Le moteur doit pouvoir déclarer un plan semblable à :

1. vérifier Git ;
2. vérifier CMake ;
3. vérifier le compilateur C++ adapté ;
4. vérifier l’outil de build natif (Make/Ninja/MSBuild selon cible) ;
5. récupérer exactement le tag ou commit demandé ;
6. initialiser les submodules déclarés ;
7. configurer la compilation avec les options exactes ;
8. lancer le build via des processus directs ;
9. collecter l’artefact `whisper-cli` ;
10. le placer dans le stockage Nemo ;
11. effectuer la probe de version et de santé ;
12. publier le reçu d’installation.

Les commandes et arguments peuvent varier entre Linux, macOS et Windows, mais leur description doit être déclarative. Les chemins de sortie et les variables d’environnement doivent être contrôlés.

Le build ne doit jamais exécuter un script de support externe à l’application comme mécanisme de décision ou d’installation. Les scripts de développement du dépôt peuvent rester utilisés pour les tests et la préparation de release ; ils ne sont pas un mécanisme runtime.

---

# 12. Intégration du téléchargement des modèles ASR

## 12.1 Conserver le catalogue ASR

`nemo-asr` conserve :

- l’ID logique du modèle ;
- l’association modèle / moteur ;
- le format de l’artefact (répertoire CTranslate2 ou fichier GGML) ;
- les fichiers obligatoires ;
- les révisions immuables Hugging Face ;
- la compatibilité et les validations spécifiques ;
- le contrôle du reçu de modèle et la vérification en ligne.

Ces informations n’ont pas leur place dans le catalogue global de dépendances.

## 12.2 Mutualiser les primitives

Les opérations suivantes peuvent être réutilisées depuis `nemo-deps` :

- client HTTP en flux ;
- reprise des téléchargements ;
- calcul des empreintes ;
- validation de taille ;
- progression ;
- gestion du `.partial` ;
- staging ;
- publication atomique ;
- verrouillage ;
- vérification de l’intégrité des fichiers.

Le moteur peut offrir un contrat générique d’artefact (`ArtifactRequest`, manifeste de fichiers, destination temporaire, politique d’intégrité, publication) consommé par `nemo-asr`.

## 12.3 Ne pas mutualiser la logique métier

Ne pas faire dépendre `nemo-deps` de Hugging Face, des IDs de modèles ASR ou des formats Whisper. `nemo-asr` transforme son manifeste métier en demande générique de transfert et garde le contrôle de la validation finale.

La migration doit préserver :

- révisions épinglées ;
- SHA-256 pour les blobs LFS/Xet ;
- SHA-1 Git pour les petits blobs ordinaires si le dépôt l’exige ;
- reprise sûre ;
- absence d’écrasement d’un modèle déjà installé ;
- publication atomique ;
- commandes existantes `nemo config asr model list|show|verify|download|remove`.

Ne pas modifier la structure de cache des modèles simplement pour uniformiser les chemins du nouveau gestionnaire. Une migration de cache, si elle devient utile, doit être un chantier distinct avec compatibilité ascendante et stratégie de rollback.

---

# 13. Stockage et cycle de vie des ressources gérées

## 13.1 Emplacements réservés

Les ressources installées par Nemo doivent avoir des emplacements dédiés, indépendants des paquets système. Utiliser les répertoires de données et de cache fournis par la bibliothèque de répertoires déjà utilisée dans le projet, après inspection de la configuration réelle.

Structure logique proposée :

```text
<NEMO_DATA_DIR>/
  resources/
    <resource-id>/
      <version>/
        <target>/
          ... fichiers binaires ou bundle ...
          install-receipt.json
  resource-registry/
    <resource-id>.json
  staging/
    ... installation temporaire isolée ...

<NEMO_CACHE_DIR>/
  downloads/
    ... fichiers partiels et assets en transfert ...
```

Les répertoires exacts ne doivent pas être codés en dur avant de vérifier les règles `ProjectDirs` et les conventions actuelles sur Linux, macOS et Windows.

## 13.2 Publication atomique

Les étapes d’installation se font dans un staging situé sur le même système de fichiers que la destination finale, afin de permettre un renommage atomique lorsque le système le permet.

La séquence recommandée :

1. acquérir un verrou par ressource ;
2. vérifier la destination et l’absence de collision ;
3. créer le staging isolé ;
4. télécharger/extrait/build ;
5. valider hashes, structure et probe ;
6. écrire un reçu complet ;
7. synchroniser les fichiers importants ;
8. publier par renommage atomique ;
9. mettre à jour le registre ;
10. libérer le verrou.

Une ressource partiellement téléchargée ou non vérifiée ne doit jamais être considérée comme installée.

## 13.3 Reçu et registre

Un reçu devrait enregistrer :

- ID de ressource ;
- version installée ;
- cible ;
- méthode et candidat ;
- URL/source et tag/revision ;
- digest et politique d’intégrité ;
- date d’installation ;
- fichiers et point d’entrée ;
- résultats des probes ;
- licence/attribution lorsque connue ;
- version du schéma du reçu.

Le registre ne doit pas devenir l’unique preuve de santé : les probes doivent pouvoir vérifier l’état réel et détecter un binaire supprimé ou remplacé.

## 13.4 Résolution des exécutables

Les exécutables Nemo-managed doivent pouvoir être résolus par un chemin absolu contrôlé à partir du registre, sans imposer systématiquement un ajout global au `PATH` utilisateur.

Conserver la compatibilité avec :

- les exécutables déjà installés par le système ;
- les chemins explicitement configurés par l’utilisateur ;
- les chemins de binaires voisins de Nemo si le contrat existant le prévoit ;
- les overrides tels que `NEMO_FASTER_WHISPER_WORKER_BIN` ou `NEMO_WHISPER_CLI_BIN`.

La priorité de résolution doit être définie et testée, sans qu’un binaire Nemo-managed rende invisible un override explicite de l’utilisateur.

## 13.5 Désinstallation

- Ne jamais supprimer le vault, les documents ou les données utilisateur lors de la suppression des ressources.
- Ne jamais désinstaller les paquets APT/DNF/Pacman/Homebrew/WinGet par défaut : ils peuvent être partagés avec d’autres logiciels.
- Supprimer uniquement les ressources réellement gérées par Nemo et dont le reçu confirme la propriété, avec confirmation et aperçu.
- Préserver les modèles ASR tant que leur politique de suppression n’est pas explicitement demandée. La suppression des modèles reste exposée par les commandes ASR spécialisées.
- Ne jamais supprimer un fichier inconnu ou modifié par l’utilisateur sur la base d’un chemin approximatif.

---

# 14. Sécurité, fiabilité et erreurs

## 14.1 Processus

- Pas de `sh -c`, `bash -c` ou `powershell -Command` généré à partir de chaînes catalogue.
- Arguments structurés et séparés.
- Répertoires de travail explicites.
- Variables d’environnement minimales et déclarées.
- Ne pas inclure de secrets dans les rapports ou logs.
- Gérer les processus annulés et les enfants sans laisser d’installation orpheline.

## 14.2 Système de fichiers

- Ne pas suivre des liens symboliques lors des contrôles de sécurité.
- Protéger les racines de ressources et de staging contre la sortie de répertoire.
- Refuser les chemins d’archive dangereux.
- Utiliser des créations exclusives ou des noms temporaires uniques.
- Vérifier le type de fichier avant toute suppression.
- Limiter les permissions aux exigences minimales.
- Gérer correctement les chemins Unicode, les espaces, les préfixes Windows, la casse et les séparateurs.

## 14.3 Réseau

- HTTPS obligatoire sauf exception très spécifique documentée et confirmée.
- Redirections limitées et contrôlées.
- Timeouts et tailles limites.
- Respect de `Retry-After` dans une borne définie.
- Traitement des limites GitHub API.
- Un HTTP 404 d’asset ne doit pas être transformé en timeout générique.
- Vérifier l’asset obtenu et son digest avant extraction.

## 14.4 Erreurs structurées

Le moteur doit distinguer au minimum :

- plateforme ou ABI non prise en charge ;
- aucun candidat compatible ;
- prérequis absent ;
- installation guidée nécessaire ;
- permission insuffisante ;
- annulation ;
- erreur réseau transitoire ;
- source ou asset indisponible ;
- hash invalide ;
- archive invalide ou dangereuse ;
- processus externe introuvable ;
- processus externe terminé en erreur ;
- probe post-installation invalide ;
- conflit de version ou d’installation ;
- cycle dans les prérequis.

La catégorie d’erreur détermine la politique de retry et de fallback. Elle ne doit pas être reconstituée à partir de messages de log localisés.

---

# 15. Interface utilisateur et intégration des commandes Nemo

## 15.1 Conserver les commandes publiques quand c’est possible

Le changement du moteur ne doit pas imposer de modifier les commandes que l’utilisateur connaît déjà.

Commandes à préserver :

```bash
nemo doctor
nemo deps list
nemo deps install --needed
nemo deps install --all
nemo config asr model list
nemo config asr model show
nemo config asr model verify
nemo config asr model download
nemo config asr model remove
```

Les options JSON, non-interactive et confirmation doivent conserver une sémantique cohérente.

## 15.2 Afficher un plan compréhensible

Avant installation, le CLI devrait expliquer :

- quelles ressources sont déjà satisfaites ;
- quelles ressources seront installées ;
- le candidat et la source choisis ;
- les gestionnaires utilisés ;
- les dépendances transitives ;
- les builds éventuels ;
- les téléchargements et bundles attendus ;
- les opérations qui requièrent des droits administrateur ;
- les étapes manuelles impossibles à automatiser ;
- les candidats alternatifs connus.

Pendant l’exécution, le CLI doit consommer les événements génériques (étape, progression, activité, avertissement, échec, succès). Il ne doit pas calculer lui-même la progression du transfert ou de l’extraction.

## 15.3 Doctor en lecture seule

`nemo doctor` inspecte :

- les ressources racines pertinentes pour les fonctionnalités actives ;
- l’état des exécutables et de leurs probes ;
- le gestionnaire uniquement si une méthode d’installation ou un contrôle l’exige ;
- les prérequis conditionnels seulement lorsqu’ils ont un lien avec le plan ou l’usage analysé.

`doctor` n’installe pas, ne supprime pas et ne télécharge rien.

---

# 16. Migration et scripts existants

## 16.1 Scripts runtime à retirer progressivement

L’archive du 6 décembre montre les scripts suivants intégrés au package Nemo ou appelés depuis le code d’installation :

- `scripts/install-whisper.cpp.sh` ;
- `scripts/install-whisper.ps1` ;
- `scripts/install-github-release-binary.sh` ;
- `scripts/download-whisper-model.sh` ;
- `scripts/download-whisper-model.ps1`.

Leur rôle doit disparaître au profit du moteur Rust, mais uniquement après migration et validation des fonctionnalités correspondantes.

## 16.2 Scripts à conserver

- `scripts/install.sh` et `scripts/install.ps1` restent les scripts bootstrap d’installation de Nemo lui-même, tant qu’ils restent nécessaires à ce rôle.
- Les scripts de développement, vérification, archivage, préparation de release et tests peuvent rester dans le dépôt.
- Les scripts `dependency-lab-*` sont des outils de laboratoire/test, pas des installateurs runtime de production. Leur statut doit être revu séparément.

## 16.3 Packaging et workflows

Après migration, mettre à jour de manière coordonnée :

- `.github/workflows/release.yml` ;
- `scripts/prepare-release.sh` ;
- `scripts/install.sh` et `scripts/install.ps1` pour ne plus copier les scripts runtime obsolètes ;
- `scripts/test-release-installers.sh` ;
- `scripts/test-dependency-lab.sh` et les laboratoires concernés ;
- `docs/dependencies.md` ;
- tests CI Linux, macOS et Windows.

Ne retirer un script de l’archive publiée que lorsque plus aucun chemin d’exécution ne le référence et qu’un test prouve le remplacement.

---

# 17. Plan d’implémentation complet

Le plan est séquentiel, mais certaines phases peuvent être préparées en parallèle après stabilisation des contrats. Chaque phase doit produire des tests et un état vérifiable.

## Phase 0 — Audit du dépôt réel et cadrage technique

**Objectif :** confirmer la photographie réelle avant de modifier.

Travaux :

1. Capturer branche, `HEAD`, `git status` et les modifications non commitées.
2. Lire les manifests et dépendances Cargo des crates concernées.
3. Réinspecter les types du catalogue, le résolveur et tous les consommateurs.
4. Lister les appels directs aux scripts runtime.
5. Inspecter le contenu actuel des releases GitHub du worker et des workflows de build.
6. Lister les plateformes/architectures vraiment produites par les releases.
7. Relever les tests actuels, les commandes de vérification et le comportement documenté.
8. Rédiger une courte matrice « constat / cible / fichier / migration ».

**Livrable :** rapport d’audit bref et plan ajusté au dépôt réel.  
**Critère de sortie :** aucun changement de code tant que les points d’intégration et les scripts runtime n’ont pas été identifiés.

## Phase 1 — Découplage de `nemo-deps` et contrat déclaratif

**Objectif :** transformer la crate en moteur indépendant des domaines Nemo.

Travaux :

1. Retirer la dépendance `nemo-core` de `nemo-deps`.
2. Retirer `DependencyContext` et les références à `AsrEngineId` du moteur générique.
3. Déplacer la sélection des ressources racines ASR dans le consommateur applicatif.
4. Faire recevoir au moteur une liste de ressources racines et leur importance/rôle, ou une requête de résolution neutre.
5. Conserver les types de catalogue existants lorsqu’ils restent adaptés.
6. Enrichir le contrat des candidats pour décrire les alternatives, la cible, le layout et les prérequis.
7. Ajouter APT, DNF et Pacman comme ressources/identités résolubles au même titre que Homebrew et WinGet.
8. Déclarer les cinq gestionnaires comme prérequis de tout candidat qui les utilise.
9. Rendre explicite la politique de bootstrap : déjà installé requis, guidé, automatique ou non pris en charge.
10. Couvrir les erreurs de cycle, de prérequis et d’absence de candidat.

**Tests :**

- `nemo-deps` ne dépend plus d’aucune crate `nemo-*` ;
- la sélection d’un moteur ASR reste correcte dans la couche applicative ;
- FFmpeg via APT entraîne le nœud APT avant FFmpeg ;
- FFmpeg déjà présent n’exige pas APT ;
- Homebrew, WinGet, DNF et Pacman sont aussi des prérequis explicites ;
- gestionnaire absent : candidat bloqué ou guidé, aucune commande d’installation de paquet lancée ;
- graphe transitif ordonné, dédupliqué et détection de cycle.

**Critère de sortie :** la crate est indépendante et le graphe exprime les gestionnaires de paquets comme ressources réelles.

## Phase 2 — Cibles, candidats ordonnés et plan d’installation

**Objectif :** résoudre plus d’un candidat et produire un plan complet avant l’exécution.

Travaux :

1. Étendre la cible à OS, architecture et ABI nécessaires.
2. Déclarer les candidats par cible et ordre de préférence.
3. Décrire les contraintes de version et les capacités d’installation.
4. Construire une structure `ResolutionPlan` qui conserve les alternatives.
5. Distinguer candidat incompatible, candidat guidé, candidat bloqué par prérequis et candidat installable.
6. Résoudre les prérequis propres à chaque candidat.
7. Préparer les transitions de fallback sans exécuter de code.
8. Fournir un rapport explicable et sérialisable.

**Tests :** matrice OS/architecture/ABI, ordre des candidats, fallback candidat non disponible, prérequis conditionnels, ressources déjà installées, déduplication et cycles.

**Critère de sortie :** le plan représente au moins deux méthodes alternatives possibles pour une ressource et explique le choix.

## Phase 3 — Infrastructure commune de transfert et de stockage

**Objectif :** centraliser les opérations partagées par dépendances et modèles.

Travaux :

1. Introduire un client HTTP de transfert partagé.
2. Ajouter téléchargement en flux et progression.
3. Gérer timeout, redirections et reprise contrôlée.
4. Centraliser hash, taille et validation d’intégrité.
5. Introduire les fichiers `.partial` et les règles de reprise.
6. Définir les répertoires de staging et de cache via les chemins Nemo.
7. Ajouter verrouillage par ressource.
8. Ajouter publication atomique et reçu d’installation versionné.
9. Introduire les rapports d’événements et erreurs typées.
10. Garder le moteur synchrone au départ, comme les API actuelles, sauf justification claire pour une autre architecture.

**Tests :** serveur HTTP local de test, interruption puis reprise, mauvais hash, mauvaise taille, redirect interdit, timeout, concurrence, collision, publication atomique, nettoyage de staging.

**Critère de sortie :** une ressource de test peut être transférée et publiée via les primitives de `nemo-deps`, sans logique réseau dupliquée dans le CLI.

## Phase 4 — Exécuteur de gestionnaires de paquets

**Objectif :** déplacer toute l’exécution des paquets vers `nemo-deps`.

Travaux :

1. Encapsuler les commandes APT, DNF, Pacman, Homebrew et WinGet.
2. Centraliser les arguments par gestionnaire.
3. Gérer les étapes préalables déclarées, comme la mise à jour d’index si elle est nécessaire et autorisée.
4. Gérer les privilèges sans shell et sans élévation silencieuse.
5. Distinguer les erreurs temporaires des erreurs de permission, de paquet absent ou de plateforme.
6. Fournir un mécanisme de test de processus injectable ou équivalent, sans surabstraction.
7. Générer un rapport d’installation par paquet et par gestionnaire.

**Tests :** commandes exactes par gestionnaire, distribution, arguments contenant espaces, refus d’élévation, code de retour, simulation de verrou temporaire, gestionnaire absent.

**Critère de sortie :** aucun code d’exécution package-manager ne reste dans le CLI ; les commandes installent les paquets par la même API générique.

## Phase 5 — Exécuteur GitHub Releases, formats et bundles

**Objectif :** remplacer le script GitHub de support par un exécuteur Rust complet.

Travaux :

1. Résoudre une release par dépôt et tag/politique de version.
2. Sélectionner un asset selon OS, architecture et ABI.
3. Gérer les assets multiples et les bundles.
4. Télécharger l’asset et vérifier son digest.
5. Ajouter les extracteurs ZIP, TAR, TAR.GZ et TAR.XZ nécessaires.
6. Ajouter une validation anti-path traversal et anti-symlink escape.
7. Installer `RawExecutable`, `SingleExecutableArchive` ou `Bundle`.
8. Publier dans le stockage Nemo et créer un reçu.
9. Exécuter la probe post-installation.
10. Déclarer Typst avec ses cibles réelles et le worker faster-whisper en fonction des vrais assets publiés.

**Tests :** assets Linux/macOS/Windows factices, archives valides et malicieuses, digest correct/incorrect, archive sans fichier attendu, bundle multi-fichiers, chemin de point d’entrée, rollback du staging.

**Critère de sortie :** le worker faster-whisper peut être installé par le moteur si un asset qualifié existe pour la cible, sans appel au script `install-github-release-binary.sh`.

## Phase 6 — Exécuteur de build depuis les sources

**Objectif :** supprimer la dépendance runtime aux scripts whisper.cpp.

Travaux :

1. Déclarer une recette de build whisper.cpp.
2. Gérer repository/tag/commit et submodules.
3. Vérifier les prérequis par OS.
4. Exécuter Git, CMake, compiler et outil de build avec arguments structurés.
5. Collecter la sortie et installer dans le stockage Nemo.
6. Effectuer les probes et enregistrer le reçu.
7. Implémenter les variantes Windows/macOS/Linux réellement supportées.

**Tests :** plan de build sans exécution, faux runner pour les commandes, ordre des prérequis, échec de configure, échec de build, output manquant, probe incorrecte, chemins contenant espaces.

**Critère de sortie :** whisper.cpp est installable par `nemo deps` sans `install-whisper.cpp.sh` ni `install-whisper.ps1`.

## Phase 7 — Migration des modèles ASR vers les primitives partagées

**Objectif :** mutualiser sans perdre la robustesse actuelle.

Travaux :

1. Faire utiliser à `nemo-asr` les primitives HTTP/transfert/hash/staging/publication de `nemo-deps`.
2. Garder `MODEL_ARTIFACTS` et les descripteurs métier dans `nemo-asr`.
3. Garder la validation du manifeste et du format ASR dans `nemo-asr`.
4. Préserver les hashes SHA-256 et SHA-1 requis par la provenance des fichiers.
5. Conserver les révisions immuables, la reprise `.partial` et la publication atomique.
6. Ne pas migrer les modèles vers un nouveau chemin de cache dans cette phase, sauf nécessité démontrée.

**Tests :** reprendre la suite existante des tests modèles, tester l’intégrité, la reprise, l’absence d’écrasement et la vérification en ligne. Vérifier que les commandes ASR gardent le même comportement observable.

**Critère de sortie :** aucun mécanisme HTTP générique dupliqué, aucune régression des garanties de modèle.

## Phase 8 — Intégration application/CLI et rapports

**Objectif :** faire du CLI une interface mince du moteur.

Travaux :

1. Déplacer les décisions métier de sélection des racines vers la couche applicative appropriée.
2. Déplacer l’exécution technique restante du CLI vers `nemo-deps`.
3. Conserver `nemo deps list`, `install --needed`, `install --all` et `doctor`.
4. Afficher les prérequis transitifs et les candidats de repli.
5. Maintenir `doctor` en lecture seule.
6. Assurer les modes JSON/non-interactif et la confirmation explicite.
7. Harmoniser les événements de progression avec le renderer CLI existant.
8. Supprimer les dépendances Cargo du CLI qui ne sont plus nécessaires après migration.

**Tests :** commandes de bout en bout, mode JSON, sans TTY, confirmation, refus d’installation, doctor read-only, ressources conditionnelles et moteur ASR sélectionné.

**Critère de sortie :** le CLI ne possède plus de logique dédiée de téléchargement, d’extraction, d’installation de binaire ou de build.

## Phase 9 — Nettoyage du packaging, documentation et compatibilité

**Objectif :** retirer les anciens mécanismes et rendre le système maintenable.

Travaux :

1. Supprimer les scripts d’installation runtime des archives de release.
2. Supprimer leur copie dans `dependency-scripts`.
3. Garder les scripts bootstrap Nemo eux-mêmes.
4. Mettre à jour tests, scripts de préparation de release et laboratoires.
5. Mettre à jour `docs/dependencies.md` et la documentation utilisateur.
6. Ajouter la matrice des stratégies et des cibles supportées.
7. Documenter les ressources Nemo-managed, la conservation des paquets système et le comportement de désinstallation.
8. Vérifier les licences des ressources/bundles et les notices ; ne pas intégrer de ressources externes dans les archives Nemo sans validation licence.
9. Ajouter des scénarios CI Linux/macOS/Windows.

**Critère de sortie :** aucun script runtime ancien n’est requis par une installation normale, aucun artefact de release n’embarque inutilement ces scripts, et la documentation reflète le code.

---

# 18. Stratégie de tests et critères d’acceptation globaux

## 18.1 Tests unitaires du catalogue et du graphe

- Identifiants uniques ; chaque ressource possède un contrat de vérification valide.
- Tous les candidats ont des contraintes de cible cohérentes.
- Les gestionnaires de paquets sont des ressources explicites.
- Chaque candidat package-manager référence le bon gestionnaire comme prérequis.
- L’APT/DNF/Pacman/Homebrew/WinGet manquant bloque seulement la méthode qui le requiert.
- Une ressource déjà installée et saine ne demande pas le gestionnaire qui aurait servi à l’installer.
- Déduplication des prérequis communs.
- Ordre topologique stable.
- Détection de cycles avec diagnostic utile.
- Sélection des candidats par OS, architecture, ABI et version.
- Alternatives et causes de rejet conservées dans le plan.

## 18.2 Tests d’exécution

- Le même candidat est retenté après une erreur temporaire.
- Le fallback intervient après l’épuisement des tentatives.
- Aucun fallback sur hash invalide, archive dangereuse, annulation ou refus de permission.
- Les fichiers de staging sont nettoyés ou gérés par une politique documentée.
- Les prérequis déjà satisfaits ne sont pas réinstallés.
- Les prérequis partagés ne sont pas installés deux fois.
- Les processus sont appelés avec les arguments exacts, sans shell.
- Les erreurs système sont classées sans analyser des messages localisés.

## 18.3 Tests de téléchargement et d’archives

- Téléchargement normal, reprise, interruption, timeout et retry.
- Hash et taille corrects / incorrects.
- Redirection autorisée/refusée.
- HTTP 404, 429, 5xx et timeout distingables.
- Archive ZIP/TAR/TAR.GZ/TAR.XZ.
- Refus des chemins absolus, `..`, lecteurs Windows et symlinks sortants.
- Limitation des tailles et du nombre de fichiers lorsque disponible.
- Publication atomique et collision de destination.
- Bundle conservé intégralement.

## 18.4 Tests spécifiques aux ressources

- Typst : assets et architectures déclarés réellement disponibles.
- Worker faster-whisper : bundle, manifeste, version, protocole et architecture.
- whisper.cpp : build source cross-platform et vérification.
- FFmpeg : gestionnaire comme prérequis de chaque candidat package.
- Poppler : tous les exécutables requis.
- Modèles ASR : intégrité et compatibilité existantes sans régression.

## 18.5 CI et qualité

Tester les contrats du moteur sur Linux, macOS et Windows. Les tests dépendant d’un package manager réel doivent être simulés lorsque possible ; les tests d’intégration nécessitant Internet ou privilèges doivent être explicitement séparés et opt-in.

Exécuter les contrôles qualité du projet en respectant sa politique de formatage différé :

```bash
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Ne pas introduire de nouvelles commandes de formatage global pendant les phases de développement.

## 18.6 Définition de « terminé »

Le chantier est terminé lorsque :

1. `nemo-deps` n’a plus de dépendance vers une crate métier `nemo-*` ;
2. les cinq gestionnaires sont détectés et représentés dans les graphes ;
3. les prérequis transitifs sont complets et conditionnels ;
4. le résolveur garde et exécute les candidats de repli selon la politique ;
5. les méthodes Package, GitHub Release, Bundle, Direct Download, Build et Guided sont prises en charge selon les besoins déclarés ;
6. les opérations réseau, hash, extraction, staging et publication sont centralisées ;
7. le worker peut être installé comme bundle sur les cibles réellement publiées ;
8. whisper.cpp est installé sans script runtime ;
9. les modèles ASR réutilisent les primitives communes sans perdre leurs validations ;
10. le CLI n’exécute plus lui-même les mécanismes techniques d’installation ;
11. doctor reste en lecture seule ;
12. les scripts runtime obsolètes ne sont plus embarqués ;
13. les tests et la CI couvrent les chemins OS pris en charge ;
14. la documentation et les rapports reflètent le comportement réel.

---

# 19. Points à vérifier ou à trancher pendant l’audit

Ces points ne remettent pas en cause l’architecture générale. L’agent doit les vérifier et proposer une décision simple avec justification, sans bloquer tout le chantier pour une préférence cosmétique.

| Sujet | Décision par défaut recommandée | Pourquoi / condition de révision |
|---|---|---|
| Nom de la crate | Garder `nemo-deps` | Le code existe déjà ; ne pas renommer pour des raisons cosmétiques |
| Nouvelle crate générique | Ne pas en créer | Le moteur peut être autonome dans la crate existante |
| Format des catalogues | Types Rust déclaratifs au départ | Cohérent avec le catalogue actuel et compilation-time safety ; externaliser seulement si un besoin réel apparaît |
| Retry par défaut | Deux tentatives totales pour les erreurs transitoires | Simple, prévisible et configurable ; respecter `Retry-After` |
| Politique de checksum | Hash obligatoire pour les nouveaux assets automatisés lorsque la source le permet ; échec fermé si hash déclaré invalide | Empêcher la publication d’un contenu inattendu |
| Formats d’archive initiaux | Raw, ZIP, TAR, TAR.GZ, TAR.XZ | Couvre les usages identifiés ; ajouter les autres formats seulement à la demande |
| Extraction | Rust intégré, pas `tar`/`xz` externe | Évite des dépendances runtime supplémentaires et des différences OS |
| Gestionnaires absents | Guidage par défaut ; bootstrap automatique uniquement pour une procédure qualifiée | Ne pas installer silencieusement une infrastructure système critique |
| Homebrew / WinGet bootstrap | Guidé tant que la procédure automatique n’est pas spécifiquement qualifiée | Les conditions de distribution, droits et versions peuvent évoluer |
| HTTP | Réutiliser `reqwest` existant, garder un flux synchrone initialement | Limite l’ampleur du chantier ; ne pas introduire de réarchitecture async sans bénéfice mesurable |
| Stockage | Réutiliser les répertoires Nemo / `ProjectDirs` actuels, créer une racine `resources` | Éviter les chemins codés en dur et préserver les caches existants |
| Versions « latest » | Supporter le mode déclaré, préférer les versions épinglées pour bundles critiques | Reproductibilité et compatibilité |
| Modèles ASR | Catalogue conservé dans `nemo-asr`, primitives transférées | Séparation métier/technique et absence de régression |
| Cibles | Ne déclarer que les cibles réellement testées | Ne pas promettre une compatibilité d’architecture non vérifiée |

## 19.1 Question particulière : un gestionnaire peut-il s’installer lui-même ?

Le moteur doit prendre en charge ce cas, mais la décision est par gestionnaire et par plateforme. La première version peut rester guidée pour tous les gestionnaires absents. L’automatisation pourra être ajoutée ensuite sans changer le graphe ni le contrat des candidats.

## 19.2 Question particulière : ressources ou artefacts dans le même catalogue ?

Ne pas forcer les modèles dans le même catalogue métier que FFmpeg. Ce qui doit être commun est l’exécution du transfert et la publication. Les descripteurs de modèles et leurs validations restent propres à leur crate spécialisée.

---

# 20. Livrables attendus de l’agent

À la fin de chaque phase, l’agent doit fournir :

1. un résumé des changements et de la responsabilité déplacée ;
2. la liste des fichiers modifiés ;
3. les décisions de conception prises ;
4. les tests ajoutés ;
5. les commandes de test réellement exécutées et leurs résultats ;
6. les limites ou tests non exécutés ;
7. un patch propre et autonome, avec nom stable ;
8. le SHA-256 du patch ;
9. les instructions exactes pour vérifier puis appliquer le patch.

Ne jamais annoncer qu’un test est vert s’il n’a pas réellement été exécuté. Ne pas remplacer une vérification automatisée par une simple inspection du code sans le signaler.

---

# 21. Prompt de reprise prêt à transmettre à un autre agent IA

Le bloc ci-dessous peut être copié tel quel avec ce document et l’archive du dépôt disponible.

> Tu es chargé de reprendre le chantier décrit dans « Nemo — Dossier de conception et de passation : Gestionnaire unifié des dépendances, outils, runtimes et artefacts ».
>
> Ton objectif est de faire évoluer la crate Rust existante `nemo-deps` en moteur autonome de gestion des ressources de Nemo. Il doit centraliser catalogue déclaratif, résolution de graphes transitifs, gestionnaires de paquets en tant que prérequis, installation par gestionnaire natif, GitHub Releases, téléchargements directs, bundles, builds depuis les sources, vérification cryptographique, extraction sécurisée, stockage, publication atomique, retry et fallback.
>
> Une seule infrastructure doit servir les dépendances externes et les artefacts téléchargeables. Les crates spécialisées, notamment `nemo-asr`, conservent leur catalogue et leurs validations métier, mais réutilisent les primitives génériques de `nemo-deps`.
>
> Respecte toutes les décisions et contraintes de ce document. En particulier :
>
> - commence par inspecter l’état réel du dépôt, la branche, `HEAD`, `git status`, les manifests Cargo et les références aux scripts ;
> - ne considère pas le patch de phase 1 évoqué avant ce document comme appliqué ou canonique ;
> - ne crée pas une seconde crate générique sans justification démontrée ;
> - retire la dépendance de `nemo-deps` envers `nemo-core` et toute connaissance de l’ASR ;
> - représente APT, DNF, Pacman, Homebrew et WinGet comme ressources réelles et prérequis de leurs candidats ;
> - ne lance jamais une installation via un gestionnaire absent ; évalue un autre candidat ou guide l’utilisateur ;
> - implémente retry puis fallback uniquement pour les erreurs récupérables ; arrête-toi sur annulation, refus d’autorisation et erreurs d’intégrité/sécurité ;
> - garde les modèles ASR dans leur catalogue spécialisé et mutualise uniquement les mécanismes techniques ;
> - remplace progressivement les scripts runtime d’installation par du Rust intégré ; conserve les scripts bootstrap et outils de développement qui ont un autre rôle ;
> - utilise des processus directs et des arguments structurés, sans `sh -c` ni script externe comme moteur d’installation ;
> - préserve les commandes Nemo et le caractère strictement read-only de `nemo doctor` ;
> - respecte les garanties de stockage, intégrité, staging, publication atomique, compatibilité Windows/macOS/Linux et tests de sécurité.
>
> Travaille phase par phase. Avant chaque phase, annonce les fichiers concernés et le résultat recherché. Après chaque phase, exécute les tests disponibles, rapporte honnêtement ce qui a ou non été vérifié, et fournis un patch indépendant, vérifié par `git apply --check` contre l’état de base pertinent. Ne modifie pas le dépôt distant et ne prétends pas avoir exécuté des tests qui ne l’ont pas été.
>
> Pour le développement Nemo, ne lance pas `cargo fmt --all`. Respecte le formatage différé et utilise la vérification du projet avec `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh`.
>
> Commence par la Phase 0 (audit), puis propose le découpage précis des patchs de Phase 1. Ne commence pas par coder l’exécuteur GitHub ou le worker avant d’avoir stabilisé le modèle de ressources, les cibles et le graphe.

---

# 22. Fichiers de référence à inspecter en priorité

La liste ci-dessous correspond à la photographie du dépôt du 6 décembre 2026 ; l’agent doit confirmer leur existence et leur contenu dans l’arbre réel.

| Fichier | Intérêt |
|---|---|
| `Cargo.toml` | Workspace et dépendances partagées |
| `crates/nemo-deps/Cargo.toml` | Dépendances de la crate à découpler |
| `crates/nemo-deps/src/lib.rs` | Types, catalogue, résolution et candidats actuels |
| `crates/nemo-deps/src/asr_context.rs` | Couplage ASR à supprimer du moteur générique |
| `crates/nemo-cli/Cargo.toml` | Dépendances techniques à potentiellement déplacer |
| `crates/nemo-cli/src/cli/dependency_commands.rs` | Installation, probes, scripts et orchestration actuels |
| `crates/nemo-asr/Cargo.toml` | Dépendances du downloader ASR |
| `crates/nemo-asr/src/model_catalog.rs` | Descripteurs métier des artefacts ASR |
| `crates/nemo-asr/src/model_download.rs` | Implémentation actuelle du transfert et de la publication de modèles |
| `docs/dependencies.md` | Contrat documenté et comportement utilisateur existant |
| `.github/workflows/release.yml` | Scripts et fichiers embarqués dans les releases |
| `.github/workflows/ci.yml` | Validation des scripts et de la CI |
| `scripts/install.sh` / `scripts/install.ps1` | Bootstrap de Nemo et copie actuelle des scripts support |
| `scripts/prepare-release.sh` | Préparation des assets de release |
| `scripts/test-release-installers.sh` | Tests des anciens installateurs |
| `scripts/test-dependency-lab.sh` et `scripts/dependency-lab-*` | Environnement de laboratoire et tests |
| `scripts/uninstall.sh` | Politique actuelle de nettoyage et protection du vault |

---

# 23. Conclusion

Le but n’est pas de transformer Nemo en gestionnaire de paquets généraliste. Le but est de construire une infrastructure interne claire, sûre et réutilisable pour les ressources dont Nemo a besoin.

La crate `nemo-deps` doit devenir l’endroit unique où résident les mécanismes d’installation et de gestion : résolution des prérequis, détection, gestionnaires, processus, téléchargements, checksums, archives, bundles, builds, staging, stockage, vérification et rapports.

Les fonctionnalités Nemo restent responsables de décrire ce dont elles ont besoin et de vérifier que la ressource correspond à leur contrat métier. C’est cette frontière qui permet d’avoir un seul système sans créer un système monolithique qui connaît tous les domaines de Nemo.

La priorité est de stabiliser le modèle déclaratif et le graphe, puis de construire les exécuteurs génériques. Le worker faster-whisper, Typst, whisper.cpp et le téléchargeur de modèles ASR sont les cas concrets qui valideront progressivement l’architecture.

**Règle finale : une nouvelle ressource doit nécessiter principalement une déclaration, pas une nouvelle implémentation spécifique de son installateur.**
