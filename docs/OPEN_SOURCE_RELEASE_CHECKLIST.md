# Préparation de la publication open source

Cette liste distingue les éléments déjà présents dans le dépôt de ceux qui nécessitent une décision ou une action des mainteneurs. Elle évite de présenter un dépôt techniquement documenté comme juridiquement ou opérationnellement prêt sans vérification.

## Déjà présents dans le dépôt

- [x] README avec présentation, prérequis, installation Linux, démarrage, fonctionnalités et limites connues.
- [x] Référence de commandes CLI et guides spécialisés.
- [x] CI GitHub Actions pour formatage, check, Clippy, tests et documentation Rust.
- [x] Guide de contribution et règles de développement.
- [x] Code de conduite.
- [x] Politique de sécurité initiale.
- [x] Changelog.
- [x] Schémas versionnés et configuration centrale des defaults.

## À décider/faire avant l'annonce publique

- [ ] Choisir la licence du projet et ajouter le fichier `LICENSE`. Ne pas renseigner de champ `license` Cargo avant cette décision.
- [ ] Activer GitHub Private Vulnerability Reporting / Security Advisories ou publier une adresse de contact sécurité dédiée dans `SECURITY.md`.
- [ ] Définir les responsables/mainteneurs et le processus de revue des pull requests.
- [ ] Vérifier les notices et obligations de licence des dépendances Rust, des outils externes documentés (FFmpeg, Poppler, Tesseract, Typst, whisper.cpp) et des modèles Whisper ; distinguer code, binaires et poids téléchargés.
- [ ] Vérifier les contenus de prompts, fixtures et captures d'exemple : aucun cours réel, secret, identifiant privé, chemin utilisateur ou donnée personnelle.
- [ ] Exécuter la CI complète sur une machine Linux propre et vérifier les installations/prérequis déclarés dans le README.
- [ ] Valider les builds et parcours sur les plateformes réellement annoncées comme supportées ; ne pas revendiquer Windows/macOS sans pipeline et tests adaptés.
- [ ] Décider d'une politique de versions supportées, de tags et de releases.
- [ ] Générer les notes de release depuis le changelog et joindre les limitations connues et dépendances externes requises.
- [ ] Vérifier les permissions du workflow GitHub Actions et épingler les actions tierces selon la politique de sécurité du dépôt.
- [ ] Vérifier que `.gitignore` exclut les vaults, bases locales, sauvegardes, modèles, secrets et artefacts de build.

## Vérification avant tag

Depuis la racine du dépôt :

```bash
./scripts/bootstrap-check.sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --all-features
```

Vérifier également `nemo --help`, `nemo config defaults show`, `nemo setup --help` et les parcours manuels listés dans `docs/E2E_VALIDATION.md` sur l'environnement de publication ciblé.
