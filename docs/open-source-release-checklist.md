# Préparation de la publication open source

Cette liste distingue les éléments déjà présents dans le dépôt de ceux qui nécessitent une décision ou une action des mainteneurs. Elle évite de présenter un dépôt techniquement documenté comme juridiquement ou opérationnellement prêt sans vérification.

## Déjà présents dans le dépôt

- [x] README avec présentation, prérequis, installation depuis les releases, démarrage, fonctionnalités et limites connues.
- [x] Référence de commandes CLI et guides spécialisés.
- [x] CI GitHub Actions pour formatage, check, Clippy, tests et documentation Rust, avec tests et compilation sur Linux, macOS et Windows.
- [x] Workflow de publication des binaires Linux x86_64, macOS x86_64/ARM64 et Windows x86_64, avec sommes SHA-256.
- [x] Scripts d'installation/mise à jour des releases pour Linux/macOS et Windows PowerShell.
- [x] Guide de contribution et règles de développement.
- [x] Code de conduite.
- [x] Politique de sécurité initiale.
- [x] Changelog.
- [x] Schémas versionnés et configuration centrale des defaults.
- [x] Catalogue typé `nemo-deps` : importance, stratégies de vérification, plateformes, sources et graphe de prérequis.
- [x] `nemo doctor`, `nemo deps list` et `nemo deps tools install` raccordés au catalogue commun ; notes de publication historisées depuis la 0.2.0 jusqu'à la 0.6.0.
- [x] Licence AGPL-3.0-only choisie et déclarée dans Cargo.
- [x] `.gitignore` couvrant notamment les vaults, bases, sauvegardes, secrets, modèles et artefacts.

## À décider/faire avant l'annonce publique

- [ ] Faire vérifier par un juriste les modalités de licence commerciale et les droits sur les contributions avant de proposer des exceptions propriétaires. L'AGPL n'impose pas de redevance automatique sur les usages commerciaux conformes.
- [ ] Activer GitHub Private Vulnerability Reporting / Security Advisories sur le dépôt (`SECURITY.md` renvoie à cet onglet, puis à l'adresse de `CODE_OF_CONDUCT.md`).
- [ ] Définir les responsables/mainteneurs et le processus de revue des pull requests.
- [ ] Vérifier les notices et obligations de licence des dépendances Rust, des outils externes documentés (FFmpeg, Poppler, Tesseract, Typst, whisper.cpp) et des modèles ASR ; distinguer code, binaires et poids téléchargés. Si le worker faster-whisper est distribué, joindre aussi les licences transitives Python/native, le SBOM et les notices du bundle.
- [ ] Avant d'annoncer la transcription comme disponible sur les quatre plateformes, qualifier le worker faster-whisper (voir l'élément suivant) et vérifier la licence des poids DeepFilterNet3 téléchargés ; les modèles ASR, Silero VAD et RNNoise sont déjà épinglés (révision, taille et empreinte) et installés de façon atomique.
- [ ] Avant d'annoncer faster-whisper comme disponible sur les quatre plateformes, qualifier son dépôt de release séparé, ses archives autonomes et sa CI Linux/Windows/macOS Intel/macOS ARM64 ; les tests du dépôt Nemo ne couvrent pas ce worker externe.
- [ ] Vérifier les contenus de prompts, fixtures et captures d'exemple : aucun cours réel, secret, identifiant privé, chemin utilisateur ou donnée personnelle.
- [ ] Examiner l'historique Git, pas seulement la dernière version des fichiers : supprimer un fichier dans un commit ultérieur ne retire pas les anciennes copies de l'historique public.
- [ ] Exécuter et valider les workflows CI et release sur GitHub pour les plateformes déclarées; vérifier la disponibilité effective des runners et la création/téléchargement des assets d'une release.
- [ ] Vérifier manuellement les parcours et prérequis sur des machines propres; les tests CI ne valident pas les dépendances externes (FFmpeg, Whisper, Poppler, Tesseract, Typst).
- [ ] Décider si les exécutables macOS/Windows doivent être signés/notariés; les archives générées par le workflow ne sont pas signées.
- [ ] Définir une politique de versions supportées et de publication des tags/releases.
- [ ] Générer les notes de release depuis le changelog et joindre les limitations connues et dépendances externes requises.
- [x] Vérifier les permissions du workflow GitHub Actions et épingler les actions tierces selon la politique de sécurité du dépôt (actions épinglées par SHA de commit, pas de cache Cargo dans le build de release).

## Versionnement et publication courante

Pour la release en préparation, le workspace passe de `0.5.2` à `0.6.0` (version
pré-1.0 : des évolutions de commandes et de formats restent possibles avant la
`1.0`, et chaque changement important est documenté dans le changelog et les
notes de publication). Avant publication, vérifier que le tag est `v0.6.0`, que
les notes [`releases/v0.6.0.md`](./releases/v0.6.0.md) correspondent au
changelog et que les assets construits proviennent bien de ce tag.

## Chemin d'une release

1. Les fonctionnalités terminées sont fusionnées dans `develop`.
2. Les notes `docs/releases/v<version>.md` et l'entrée `## [<version>]` du
   changelog (avec la date du jour) sont prêtes sur `develop`.
3. PR `develop → main` : `Rust CI` (tests des quatre plateformes, macOS Intel
   compris) et la répétition de release (build sans cache, archives testées et
   SHA-256 des quatre plateformes, sans publication) doivent être verts.
   Fusionner avec un commit de fusion : aucun run ne repasse au push sur `main`.
4. Depuis `main` : `git tag v<version> && git push origin v<version>`. Le
   workflow vérifie le tag, les notes et le changelog, reconstruit sans cache,
   crée la release en brouillon avec archives, installateurs et
   `SHA256SUMS.txt`, puis la publie. En cas d'échec, aucune release n'est
   visible : corriger, supprimer le tag distant et le recréer.

## Vérification avant tag

Depuis la racine du dépôt, lancer le préflight complet avant de créer le tag :

```bash
./scripts/prepare-release.sh
```

Ce script formate le Rust, vérifie les scripts Unix (et PowerShell si `pwsh`
est disponible), exécute les tests d'installateurs/désinstallateurs, lance
`./scripts/verify.sh all`, construit le binaire release avec `--locked`, teste
les principales aides CLI et répète la structure de packaging Unix dans un
répertoire temporaire. Il vérifie aussi la cohérence de version, les notes de
release et les éléments attendus dans le workflow GitHub.
Les avis RustSec et la version minimale de Rust ne font pas partie de
`verify.sh all` : la CI de la PR vers `main` les vérifie, ou lance
`./scripts/verify.sh advisories msrv` avant la release.

Pour refuser la fin du préflight tant que le dépôt n'est pas propre :

```bash
./scripts/prepare-release.sh --require-clean
```

Le script ne crée ni commit, ni tag, ni GitHub Release et ne publie pas les
binaires. Il ne remplace pas les jobs natifs macOS/Windows : la CI GitHub doit
encore réussir sur les quatre runners, notamment le test du désinstallateur
PowerShell. Vérifier également les parcours manuels listés dans
[e2e-validation.md](./e2e-validation.md), puis les sommes SHA-256 des assets
réellement attachés à la release.
