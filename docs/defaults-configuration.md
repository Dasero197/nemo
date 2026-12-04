# Valeurs par défaut de l'application

`config/defaults.json` est le fichier de defaults livré avec Nemo. Il centralise les valeurs produit non secrètes qui déterminent le comportement initial : fuseau horaire, options et limites CLI, normalisation audio, transcription, extraction documentaire/OCR, quiz, paramètres de génération et runtime LLM, budgets de tokens, retry, traitement des jobs et thème PDF.

## Chargement et priorité des sources

Le crate `nemo-config` analyse et valide le document JSON au démarrage du processus. L'instance est ensuite gardée en mémoire dans un `OnceLock` immuable et partagée par les crates consommateurs. Lire `nemo_config::defaults()` ne relit donc pas le disque et ne reparcourt pas le JSON.

Nemo résout le fichier externe selon cet ordre :

1. `NEMO_DEFAULTS_PATH`, si cette variable est définie ;
2. `defaults.json` dans le répertoire de données propre à Nemo, déterminé par la bibliothèque `directories` pour le système d'exploitation ;
3. la copie embarquée de `config/defaults.json` si aucun fichier externe n'existe.

Sous Linux, le répertoire de données suit `XDG_DATA_HOME` ou, à défaut,
`~/.local/share`. macOS et Windows utilisent leurs répertoires de données
utilisateur natifs. L'installateur Linux copie le fichier dans son répertoire
de données ; les builds macOS et Windows conservent les valeurs embarquées si
aucun fichier externe n'est installé.

Un chemin explicitement fourni mais introuvable, non régulier, symbolique, trop grand, mal formé ou incompatible avec le schéma fait échouer l'initialisation. Nemo ne remplace pas silencieusement une configuration choisie par un autre fichier. Le fichier est borné à 1 Mio et sa version est indiquée par `schema_version`.

L'installateur Linux copie `config/defaults.json` dans le répertoire de données Nemo à côté du binaire. Les builds non installés conservent une copie compilée dans l'exécutable, de sorte que le développement et les distributions autonomes disposent du même jeu de valeurs.

## Organisation

| Section JSON | Contenu |
|---|---|
| `app` | Fuseau horaire initial utilisé pour créer un nouveau vault. |
| `cli` | Limites de listes et valeurs initiales de certaines options CLI. |
| `user_defaults` | Valeurs livrées pour le mécanisme de préférences `nemo config defaults`. |
| `quiz` | Taille et intervalle de répétition des nouveaux quiz. |
| `audio` | Délais d'inspection/normalisation et paramètres WAV normalisés. |
| `transcription` | Anciennes valeurs conservées dans les defaults embarqués pour compatibilité interne ; les préférences utilisateur sont désormais gérées sous `asr.*`. |
| `document_extraction` | Activation initiale de l'OCR et langues Tesseract. |
| `web_quiz` | Durée de vie initiale du serveur de quiz. |
| `processing` | Nombre de tentatives par défaut d'un nouveau job. |
| `llm` | Génération initiale, endpoints, quotas non présumés, tokenizer, comptage, budgets et retry. |
| `pdf` | Thème de rendu PDF intégré (page, typographie, couleurs et éléments). |

Le contrat de forme est publié dans [`schemas/defaults.schema.json`](../schemas/defaults.schema.json). Le parseur Rust applique aussi des validations sémantiques : enums reconnues, fuseau IANA, valeurs bornées, cohérence des valeurs quiz historiques et invariants de budget.

## Trois niveaux à ne pas confondre

- **Defaults applicatifs** (`config/defaults.json`) : valeurs fournies par la version de Nemo. Ils sont communs à tous les utilisateurs de ce binaire et ne contiennent pas de secrets.
- **Préférences utilisateur** (`defaults.toml`, gérées par `nemo config defaults set|reset`) : surcharges persistées localement pour les choix réellement personnalisables.
- **Options explicites de commande** : valeurs ponctuelles qui priment sur les préférences utilisateur.

Les profils de fournisseurs restent stockés dans `providers.toml` ; les secrets restent dans le trousseau ou dans l'environnement. Le fichier global des defaults ne doit jamais contenir de secret, chemin privé propre à une personne ou donnée de cours.

## Règles de conception

- Ajouter un paramètre configurable au groupe fonctionnel correspondant, avec un type et une validation explicites.
- Conserver les limites absolues de sécurité dans le code. Modifier un default ne doit pas permettre de dépasser une limite maximale ou d'activer un comportement réseau sensible sans consentement explicite.
- Ne pas ajouter les invariants métier, les versions de schéma, les tailles maximales de payload, les bornes antidéni de service ou les valeurs de fixtures à ce fichier.
- Les clés JSON et structures Rust sont versionnées. Toute évolution incompatible doit incrémenter `schema_version`, mettre à jour le schéma et documenter la migration ou le comportement de refus.
- Les valeurs par défaut ne doivent être chargées qu'à la frontière du processus ; les couches domaine restent indépendantes du crate de configuration. Les ressources textuelles livrées par l'application (par exemple les sources Typst) sont des fichiers de ressources versionnés séparément, pas des valeurs de configuration JSON. Les valeurs de compatibilité Serde et les paramètres propres aux fixtures de tests ne remplacent pas les defaults applicatifs et restent documentés dans leurs contrats respectifs.

Les plafonds de taille, de réseau et de ressources, les versions de schéma,
les noms de fichiers internes, les clés de trousseau, les valeurs de
compatibilité des données historiques, les états vides et les fixtures de test
ne sont pas des préférences produit : ils restent dans le code ou dans leurs
contrats de données. Le trait Rust `Default` décrit souvent un état neutre et
ne signifie pas que la valeur doit être configurable.

## Ajouter un default

1. Ajouter le champ dans `config/defaults.json` sous le bon groupe.
2. Ajouter/mettre à jour le DTO typé et sa validation dans `crates/nemo-config/src/lib.rs`.
3. Mettre à jour `schemas/defaults.schema.json`.
4. Consommer `nemo_config::defaults()` dans la couche appropriée, sans réintroduire une constante concurrente.
5. Ajouter un test de parsing/validation et un test comportemental du consommateur.
6. Actualiser les pages README/CLI/architecture concernées et le changelog.
