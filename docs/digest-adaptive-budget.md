# Budgets adaptatifs des digests

Cette page décrit le contrat de configuration, le comptage local et la
planification adaptative utilisés par `nemo digest run` et `nemo digest resume`.
La référence exhaustive des commandes et options est dans
[Référence CLI](./cli-reference.md).

## Profils provider

Chaque profil déclare les limites qui s'appliquent réellement à son endpoint :

- fenêtres de contexte, d'entrée et de sortie ;
- comptabilisation du contexte partagé ou de capacités d'entrée/sortie séparées ;
- backend, identité, version, portée et empreinte du tokenizer ;
- format de requête, overhead des messages/outils et politique multimodale ;
- taux d'utilisation, réserves fixes de sécurité et incertitude maximale ;
- estimation des sorties, regroupement Reduce, escalade de sortie et reprises.

Les profils existants restent lisibles. Les champs génériques sont chargés
depuis les fichiers JSON sous `config/` et fusionnés avec les valeurs spécifiques
du profil. Les capacités et budgets numériques propres à un modèle ne sont pas
déduits du nom du fournisseur ou du modèle : il faut les déclarer dans le profil.
Les chemins tokenizer relatifs dans `providers.toml` sont résolus depuis le
répertoire de configuration utilisateur.

Configuration et inspection :

```bash
nemo config providers inspect <profile-id>
nemo config providers set-model-limits <profile-id> \
  --context <tokens> --output <tokens> \
  --context-safety-reserve-tokens <tokens> \
  --output-safety-reserve-tokens <tokens>
nemo config providers set-tokenizer <profile-id> \
  --backend provider-estimate|tiktoken|hugging-face|sentencepiece|provider-reported \
  --counting-scope text-only|chat-messages|chat-messages-and-tools|provider-specific
nemo config providers set-request-accounting <profile-id> ...
```

Consulte `nemo config providers set-model-limits --help` et les blocs
`providers inspect` pour les champs complets et leurs valeurs autorisées.

## Comptage et budget

`TokenizerBackend` fournit le comptage local pour les encodages tiktoken, les
fichiers `tokenizer.json` Hugging Face, SentencePiece et l'estimateur local
configuré. Les vocabulaires locaux sont validés par SHA-256 et gardés en cache
pendant l'exécution. Le compteur indique sa précision et sa portée ; un estimateur
ne se présente pas comme un tokenizer exact.

Il n'existe pas de backend Gemini local déclaré : sa compatibilité doit être
validée différentiellement par modèle avant d'être revendiquée. Le protocole
réseau Gemini reste pris en charge. `provider-reported` ne peut pas mesurer une
requête avant son envoi ; il nécessite un repli local explicitement autorisé.

La représentation canonique mesure la requête structurée, et non le texte source
seul : consignes système, prompt rendu, source, schéma JSON, métadonnées,
définitions d'outils, overhead de conversation et descripteurs multimodaux
configurés. Les catégories sont présentées séparément pour le diagnostic ; un
même contenu n'est pas ajouté deux fois au total.

Le moteur applique d'abord les plafonds d'utilisation et réserves configurés,
puis les budgets One-Shot, Map et Reduce issus des capacités et ratios du profil.
Les décisions de sécurité utilisent la borne supérieure du compteur et
l'incertitude déclarée. Une requête structurée qui dépasse le budget sûr est
refusée avant l'appel provider. Aucun diviseur codé en dur par modèle ne décide
la taille d'un fragment.

## Planification

- **One-Shot** est choisi lorsque le comptage de la requête complète et
  l'estimation de sortie respectent leurs budgets sûrs.
- **Map** choisit des segments contigus aussi grands que possible tout en
  respectant le budget sûr de la requête complète. Instructions, schéma,
  identifiants, plages sources et preuves sont conservés.
- **Reduce** mesure la sérialisation des fragments et les requêtes candidates,
  puis regroupe les fragments adjacents compatibles en préservant leur ordre.
  Les fragments impossibles à envoyer sont détectés avant l'appel provider.

Les checkpoints Map et Reduce validés sont immuables et vérifiés à la reprise.
`nemo digest resume <run-ref>` crée une nouvelle tentative du job ; il ne modifie
pas le run source.

**Limite connue :** après un `MAX_TOKENS`, le moteur augmente le budget de sortie
selon la politique du profil jusqu'au plafond déclaré. Si une unité Reduce reste
tronquée à ce plafond, elle échoue avec un diagnostic ; la création automatique
d'un plan Reduce versionné avec des groupes plus petits n'est pas encore
implémentée. Ne pas confondre l'échec explicite avec un retry adaptatif complet.

## Usage et calibration

Chaque tentative conserve l'étape, le type de contenu, l'estimation d'entrée,
l'usage provider disponible, la sortie, le raisonnement si rapporté, la durée,
la raison d'arrêt, le budget demandé, le provider, le modèle et la version du
tokenizer. Les runs incomplets conservent aussi leurs tentatives dans l'index
partiel pour alimenter la calibration.

Les statistiques persistantes sont indexées par provider, modèle et version du
tokenizer ; elles ne contiennent pas le texte brut des prompts. Les percentiles
P50/P90/P95 sont exposés par `nemo digest usage <run-ref>`. Les observations
disponibles modifient les estimations de sortie des runs futurs, pas les
checkpoints ni les requêtes historiques.

## Diagnostic avant génération

```bash
nemo digest estimate <session-ou-paquet> [--provider <profile-id>] [--packet <packet-ref>] \
  [--instructions <texte> | --instructions-file <fichier>]
nemo digest plan <session-ou-paquet> --explain [--provider <profile-id>] [--packet <packet-ref>] \
  [--instructions <texte> | --instructions-file <fichier>]
nemo digest run [<session>] [--instructions <texte> | --instructions-file <fichier>]
nemo digest runs list [--limit <1..100>]
nemo digest runs show <run-ref> --budget
nemo digest usage <run-ref>
```

`--instructions` et `--instructions-file` sont mutuellement exclusifs. Le
fichier doit être un fichier régulier UTF-8 sans lien symbolique et ne peut
dépasser 16 KiB. La consigne complète le prompt Nemo : elle ne remplace ni les
règles de provenance, ni les preuves, ni les contraintes de validation.

Les rapports indiquent les composants comptés, précision/incertitude, marges,
budget effectif, mode retenu, unités Map et regroupements Reduce ; le coût
estimé de la consigne est présenté séparément. La consigne exacte d'un run est
conservée avec son empreinte et sa taille dans les artefacts immuables du run.
Une reprise utilise ce snapshot et ne permet pas de substituer silencieusement
une autre consigne. Les sorties `--json` sont destinées aux scripts. La liste
exhaustive des arguments de la CLI est maintenue dans
[Référence CLI](./cli-reference.md).

## Questions sources et compléments pédagogiques

Chaque run inspecte aussi les segments sources avec une requête dédiée et
budgetée pour repérer les questions et exercices déjà présents. Les
propositions valides sont créées dans la banque en brouillon, avec leurs
preuves et le lien au run ; une formulation sans réponse dans la source reste
sans corrigé. Elles ne deviennent jamais utilisables par un quiz sans revue et
approbation via `nemo iter start questions --course <course-ref>`.

Une seconde passe est lancée uniquement si la consigne demande explicitement
un complément hors des sources. Elle reçoit son propre contrôle de budget et
conserve les requêtes, réponses brutes et résultats validés dans les artefacts
du run. Chaque complément est lié à un ou plusieurs éléments sources, sans
preuve documentaire, reste à relire et est étiqueté comme contenu généré non
présent dans les sources. Sans demande explicite, cette passe n'est pas appelée.

## Progression `run` et `resume`

En terminal, `nemo digest run` et `nemo digest resume` affichent un spinner
continu via le renderer et l'étape actuelle, sans horodatage ni durée technique.
Le libellé suit les étapes réellement signalées par l'application : résolution du
profil et du paquet, comptage/planification, appels One-Shot ou Map, checkpoints
réutilisés, appels Reduce, validation et persistance. À la fin, les dernières
étapes sont affichées en petit historique. Les notifications (informations,
avertissements, erreurs et résultats intermédiaires) sont présentées séparément
avec leur tonalité sémantique.

En sortie redirigée, les changements d'étape sont rendus en lignes sur `stderr`.
Avec `--json`, les événements de progression sont émis au format NDJSON sur
`stderr`; l'objet résultat reste sur `stdout`. `--quiet` est appliqué par le renderer : il masque les progressions et notifications routinières, mais conserve les débuts/fins de tâche, résultats, avertissements, erreurs et demandes d'interaction. Aucun pourcentage global fictif n'est calculé.

## Vérification

Les vérifications locales du workspace sont décrites dans le guide développeur.
Pour exécuter les contrôles Rust et les tests :

```bash
./scripts/verify.sh rust licenses
```
