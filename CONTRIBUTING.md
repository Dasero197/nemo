# Contribuer à Nemo

Merci de contribuer à Nemo. Le cahier des charges `docs/specification/nemo-specification-implementation-v1.0.md` est le contrat fonctionnel et technique de référence.

## Principes obligatoires

1. **Domaine pur** : `nemo-domain` ne dépend d'aucun adaptateur, stockage, CLI, runtime async ou fournisseur externe.
2. **Dépendances inversées** : les cas d'usage consomment les ports de `nemo-core`; les crates d'infrastructure implémentent ces ports.
3. **Adaptateurs isolés** : aucun type FFmpeg, Whisper, Tesseract, Ollama, Anthropic ou SDK fournisseur ne remonte dans les entités métier.
4. **Données traçables** : les identifiants sont stables ; les origines `source_kind` et `media_kind` restent distinctes ; une ressource n'est pas dupliquée pour chaque liaison à une séance.
5. **Migrations et tests** : tout changement de schéma ajoute une migration incrémentale et des tests d'intégrité/migration. Ne jamais modifier une migration déjà publiée/appliquée.
6. **Pas de perte silencieuse** : les sources originales, runs et versions approuvées ne sont pas écrasés par les traitements ultérieurs.
7. **Déterministe d'abord** : ne pas appeler un LLM pour une règle binaire, une sélection explicite ou la correction d'un QCM.
8. **Pas de dépendance prématurée** : justifier licence, maintenance, support Linux, taille de compilation et coût d'exécution avant ajout.
9. **Pas de daemon obligatoire**, pas de branche Git par séance et pas de base SQLite divergente par branche en v1.
10. **Pas de fonctionnalité fictive** : une commande non prise en charge doit échouer clairement plutôt que renvoyer une réussite simulée.
11. **Defaults centralisés** : toute nouvelle valeur initiale configurable doit être ajoutée à `config/defaults.json`, au DTO/validateur `nemo-config` et à `schemas/defaults.schema.json`. Ne pas créer une seconde valeur concurrente dans un crate. Les plafonds absolus, versions de schéma, limites de payload et autres invariants de sécurité restent des constantes de code explicites et ne sont pas abaissés par un fichier de defaults.

## Règles Rust

- Respecter Rust API Guidelines et les conventions idiomatiques de la communauté Rust.
- `cargo fmt --all -- --check` doit passer ; ne pas contourner rustfmt localement.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings` doit passer.
- `cargo test --workspace --all-features` doit passer.
- Code sûr uniquement : `unsafe` interdit dans le workspace sauf décision d'architecture motivée, revue et changement explicite de règle.
- Pas de `unwrap()`, `expect()`, `todo!()`, `dbg!()` dans le code produit. Préférer `Result`, `?`, erreurs typées avec `thiserror` et contexte avec `anyhow` à la frontière CLI.
- Pas de `panic!` comme contrôle de flux. Les erreurs utilisateur doivent être compréhensibles et ne pas divulguer de secrets.
- Documenter les API publiques et les invariants non évidents. Utiliser `#[must_use]` lorsque le résultat ne doit pas être ignoré.
- Éviter les clones inutiles, les états globaux et les abstractions prématurées.
- Éviter les opérations disque bloquantes dans un callback temps réel ; ce point s'appliquera au crate audio ultérieur.

## Organisation des patchs

Un patch doit avoir un objectif métier précis, être aussi petit que possible et ne pas combiner refactorisation sans lien et fonctionnalité. Pour chaque changement :

- expliquer le comportement attendu et le lien au contrat ;
- ajouter/adapter les tests ;
- ajouter une migration si le schéma évolue ;
- mettre à jour docs, schémas (notamment le contrat des defaults), matrice de conformité et notes de publication lorsque le comportement utilisateur évolue ;
- indiquer les choix non résolus et mesures nécessaires ;
- ne jamais intégrer des données de cours réelles ni des secrets dans les fixtures.
- Toute nouvelle dépendance Rust doit utiliser une licence autorisée ou une exception justifiée dans `deny.toml`; vérifier avec `cargo deny check licenses`.
- Toute dépendance système exécutable doit être déclarée dans `nemo-deps` (importance, vérification, plateformes, sources et prérequis). `nemo doctor` doit la découvrir depuis le catalogue ; ne crée pas de liste spécifique à Doctor ou à une commande. Mets à jour `docs/dependencies.md` et teste les cibles concernées.
- Les modèles, poids et fichiers de données appartiennent au crate du moteur qui les consomme (`nemo-asr` pour les modèles ASR et Silero VAD, `nemo-media` pour les modèles RNNoise), pas au catalogue `nemo-deps`. Chacun est épinglé par révision immuable, taille et SHA-256, installé avec les primitives de `nemo-deps` (magasin de ressources, reçus, verrous), géré par `nemo deps <domaine>` et diagnostiqué par `nemo doctor`. Un modèle ajouté ainsi met à jour `docs/dependencies.md` (source, révision, fichiers, licence) et a un test de forme des épingles.

## Commits

Format recommandé : `type(scope): description`.
Types courants : `feat`, `fix`, `refactor`, `test`, `docs`, `build`, `ci`, `chore`, `perf`, `security`.

Exemples :

- `feat(domain): add immutable material identity`
- `fix(store): enforce unique session-material links`
- `test(quiz): cover multi-select scoring`
- `docs(architecture): clarify digest provider boundary`

## Revue et communication

- Décrire les tests réellement exécutés et leur résultat ; ne pas annoncer un test non exécuté.
- En cas d'échec, transmettre la commande, la sortie complète et le commit courant.
- Garder un ton respectueux, précis et bienveillant ; critiquer le code et les décisions, jamais les personnes.
- Les signalements de vulnérabilité ne doivent pas être publiés avec des détails exploitables : suivre `SECURITY.md`.

## Licence des contributions

Les contributions intégrées à Nemo sont publiées sous **AGPL-3.0-only**. Les contributeurs conservent leurs droits d'auteur; aucun transfert de droits ni CLA n'est actuellement demandé. Une exception commerciale ou une double licence ne peut être accordée que par les titulaires des droits concernés. Si ces conditions posent question pour une contribution, contacte le mainteneur avant de l'envoyer.
