# Nemo

> **Assistant académique local-first** : organise tes cours, transcrit tes
> enregistrements, extrait tes PDF, génère des résumés relus par toi, puis
> t'entraîne avec des quiz. Tes cours restent sur ta machine tant que
> tu n'actives pas de fonction distante : seules l'IA et la transcription à
> distance envoient du texte ou de l'audio à ton fournisseur.

![Dernière release](https://img.shields.io/github/v/release/Dasero197/nemo?style=for-the-badge&logo=github)
![GitHub Repo stars](https://img.shields.io/github/stars/Dasero197/nemo?style=for-the-badge&color=ffd700&logo=github)
![GitHub issues](https://img.shields.io/github/issues/Dasero197/nemo?style=for-the-badge&color=red&logo=github)
![GitHub last commit](https://img.shields.io/github/last-commit/Dasero197/nemo?style=for-the-badge&color=success&logo=github)

[![CI](https://github.com/Dasero197/nemo/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/Dasero197/nemo/actions/workflows/ci.yml)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPL%20v3-blue.svg)](https://www.gnu.org/licenses/agpl-3.0)

> **Version actuelle :** le workspace Nemo est en version `0.6.0`. Avant la
> `1.0`, commandes et formats peuvent encore évoluer ; chaque changement est
> noté dans le [changelog](./CHANGELOG.md).

## Pourquoi Nemo ?

Un cours, c'est des PDF, des enregistrements et des notes éparpillés. Nemo les
range par **année → cours → séance**, en tire du texte (transcription,
extraction PDF), en fait un **digest** que tu relis et approuves, puis des
**questions** pour réviser. Rien n'est écrasé : chaque traitement est un run
traçable, et tes fichiers d'origine ne bougent pas.

## Installer

```bash
# Linux / macOS
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash
```

```powershell
# Windows PowerShell
irm https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.ps1 | iex
```

Ouvre ensuite un nouveau terminal. Téléchargement manuel, compilation,
bibliothèques Linux requises, mise à jour (`nemo upgrade`) et désinstallation :
voir [Installation](./docs/installation.md). Les licences des polices intégrées
aux PDF (Inter, DejaVu) sont copiées dans le dossier `font-licenses`, à côté de
`defaults.json` (chemins dans [Installation](./docs/installation.md#licences-des-polices)).

## Les premières minutes

Au premier lancement, Nemo propose son accueil (`nemo onboarding`) : un guide
court, la configuration de chaque fonction, puis une seule commande qui fait les
téléchargements. Chaque commande affiche ensuite une « Étape suivante » : tu peux
simplement la suivre.

```bash
nemo onboarding                    # guide, configuration pas à pas, téléchargements
nemo guide                         # seulement le guide ; nemo guide aide : dans le doute
nemo setup                         # vault, IA, transcription, audio, documents, premier cours
nemo doctor                        # ce qui manque sur ta machine (aucun vault requis)
nemo deps tools install --needed   # installe les outils requis, après confirmation

nemo year new "2025-2026"      # chaque création devient le contexte courant…
nemo course new "Algorithmique"
nemo session new --title "Intro aux graphes"   # …donc plus besoin de références ensuite

nemo doc add cours.pdf --source professor_material
nemo doc add cours.pdf --source professor_material --pages 3-12   # ou seulement une portion
nemo doc add cours.m4a --source professor_lecture                 # ou : nemo ingest record
```

**Pourquoi ce contexte ?** Nemo retient l'année, le cours et la séance en cours
(`nemo context show`). Les commandes s'y appliquent par défaut, et cibler
explicitement un élément le sélectionne pour la suite.

Ensuite, selon ce que tu as :

| Tu veux… | Commandes | À savoir |
| --- | --- | --- |
| Transcrire un audio | `nemo transcribe <ref>` puis `nemo transcript validate <ref>` | Il faut un moteur : faster-whisper, whisper.cpp (locaux) ou un service distant (`--engine remote`). Voir [ASR](./docs/asr.md). |
| Résumer la séance | `nemo digest prepare` puis `nemo digest run` | Nécessite un fournisseur IA (`nemo config providers add`, voir [Fournisseurs IA](./docs/llm-providers.md)). |
| Relire le résumé | `nemo iter start digest --run <run>` | Seuls les éléments approuvés servent ensuite. |
| Réviser | `nemo questions generate --run <run>`, `nemo iter start questions`, `nemo quiz` | `nemo quiz web` affiche une adresse (et un QR code) à ouvrir dans le navigateur. |
| Un support PDF | `nemo build --profile understanding --open` | Requiert Typst (`nemo deps tools install typst`). |

Sans IA ni audio, Nemo reste utile : organisation, import, extraction PDF,
recherche (`nemo search`), questions écrites à la main et quiz.

## Au quotidien

```bash
nemo today                         # ce qui t'attend aujourd'hui
nemo session new --title "TD 3"    # une séance par cours suivi
nemo search "théorème de Bayes"    # retrouve un cours, un document ou un passage
nemo context use <ref>             # reprendre un autre cours ou une autre séance
nemo backup --verify               # sauvegarde vérifiée du vault
nemo storage                       # rapport local d'espace disque (lecture seule)
nemo clean                         # prévisualise les fichiers temporaires nettoyables
```

## Fin de semestre

```bash
nemo course end <cours>       # fige documents et séances ; quiz et lecture restent possibles
nemo course archive <cours>   # lecture seule (quiz exceptés) ; réversible avec `course reopen`
nemo export course <cours> -o ~/partage                  # package Nemo à importer ailleurs
nemo export course <cours> -o ~/docs.zip --format zip    # ou seulement les documents
```

Détails : [Import et export](./docs/import-export.md).

## Quand ça bloque

- `nemo doctor` : outils manquants et état du vault.
- `nemo <commande> --help` ou `nemo discover` : toutes les options.
- Les messages d'erreur indiquent la commande à lancer pour débloquer.

> **Confidentialité :** le vault est stocké en clair sur ta machine (Nemo ne le
> chiffre pas). Si tu choisis un fournisseur IA ou ASR distant, les contenus
> envoyés quittent ta machine. Un fournisseur local évite cet envoi.

## Aller plus loin

| Je veux… | Lire |
| --- | --- |
| Le parcours complet, étape par étape | [Guide de démarrage](./docs/getting-started.md) |
| Comprendre le contexte et les defaults | [Defaults et contexte](./docs/cli-defaults-and-context.md) |
| Configurer la transcription | [ASR](./docs/asr.md) |
| Configurer une IA | [Fournisseurs IA](./docs/llm-providers.md) |
| Relire digest, notions et questions | [Revue interactive](./docs/review-iterations.md) |
| Toutes les commandes | [Référence CLI](./docs/cli-reference.md) |
| Tout le reste | [Index de la documentation](./docs/README.md) |

## Un projet personnel

J'ai créé Nemo en reprenant mes études, pour organiser mes cours et suivre mon
évolution au même endroit. C'est un **projet personnel en développement**, pas
un service commercial : retours et contributions sont bienvenus, sans garantie
de calendrier. Origine et pistes : [vision du projet](./docs/project-vision.md).

## Contribuer

Voir **[CONTRIBUTING.md](./CONTRIBUTING.md)** et le
[guide du développeur](./docs/developer-guide.md) (architecture en crates,
règles de code, tests, processus de PR).

```bash
git clone https://github.com/Dasero197/nemo.git && cd nemo
./scripts/verify.sh check test
```

## Licence et usage commercial

Nemo est distribué sous **[GNU Affero General Public License v3.0, version 3 uniquement (AGPL-3.0-only)](./LICENSE)**.

L'AGPL autorise notamment l'usage personnel **et commercial**, la modification et la redistribution, sous réserve de respecter ses conditions.

### Partage du code

- La redistribution d'une version modifiée doit respecter les obligations de source de l'AGPL.
- Si un opérateur met à disposition à distance une version modifiée, l'AGPL prévoit aussi une offre de son code source aux utilisateurs de cette version.
- L'AGPL ne contraint pas à publier les travaux simplement produits avec Nemo (par exemple des notes ou des PDF), et ne garantit pas une part des revenus.

### Licence commerciale

Une licence commerciale distincte peut être demandée au titulaire des droits pour une exception aux obligations de l'AGPL, notamment pour distribuer une intégration propriétaire. Sa disponibilité et ses conditions doivent être convenues avec les titulaires des droits; elle ne constitue pas une redevance automatique sur les usages commerciaux conformes à l'AGPL. Contact : [assogbadayane197@gmail.com](mailto:assogbadayane197@gmail.com).

> Si le projet veut ultérieurement imposer une redevance à tout usage commercial ou interdire cet usage, il faudra changer de modèle et de licence : ces restrictions ne sont pas compatibles avec la définition usuelle de l'open source.
