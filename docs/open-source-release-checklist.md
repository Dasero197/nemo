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
- [x] Licence AGPL-3.0-only choisie et déclarée dans Cargo.
- [x] `.gitignore` couvrant notamment les vaults, bases, sauvegardes, secrets, modèles et artefacts.

## À décider/faire avant l'annonce publique

- [ ] Faire vérifier par un juriste les modalités de licence commerciale et les droits sur les contributions avant de proposer des exceptions propriétaires. L'AGPL n'impose pas de redevance automatique sur les usages commerciaux conformes.
- [ ] Activer GitHub Private Vulnerability Reporting / Security Advisories ou publier une adresse de contact sécurité dédiée dans `SECURITY.md`.
- [ ] Définir les responsables/mainteneurs et le processus de revue des pull requests.
- [ ] Vérifier les notices et obligations de licence des dépendances Rust, des outils externes documentés (FFmpeg, Poppler, Tesseract, Typst, whisper.cpp) et des modèles Whisper ; distinguer code, binaires et poids téléchargés.
- [ ] Vérifier les contenus de prompts, fixtures et captures d'exemple : aucun cours réel, secret, identifiant privé, chemin utilisateur ou donnée personnelle.
- [ ] Examiner l'historique Git, pas seulement la dernière version des fichiers : supprimer un fichier dans un commit ultérieur ne retire pas les anciennes copies de l'historique public.
- [ ] Exécuter et valider les workflows CI et release sur GitHub pour les plateformes déclarées; vérifier la disponibilité effective des runners et la création/téléchargement des assets d'une release.
- [ ] Vérifier manuellement les parcours et prérequis sur des machines propres; les tests CI ne valident pas les dépendances externes (FFmpeg, Whisper, Poppler, Tesseract, Typst).
- [ ] Décider si les exécutables macOS/Windows doivent être signés/notariés; les archives générées par le workflow ne sont pas signées.
- [ ] Définir une politique de versions supportées et de publication des tags/releases.
- [ ] Générer les notes de release depuis le changelog et joindre les limitations connues et dépendances externes requises.
- [ ] Vérifier les permissions du workflow GitHub Actions et épingler les actions tierces selon la politique de sécurité du dépôt.

## Vérification avant tag

Depuis la racine du dépôt :

```bash
./scripts/verify.sh all
```

Vérifier également `nemo --help`, `nemo config defaults show`, `nemo setup --help`, les sommes SHA-256 des assets publiés et les parcours manuels listés dans [e2e-validation.md](./e2e-validation.md) sur l'environnement de publication ciblé.
