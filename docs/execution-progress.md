# Progression des traitements externes

Nemo doit rendre visible toute opération externe susceptible de durer plus qu'une
simple commande de consultation. Les adaptateurs qui exécutent un processus long
utilisent le contrat `nemo_core::ExecutionProgress` et son `ProgressCallback`.

## Sémantique des événements

- `percent: Some(n)` représente un pourcentage mesuré et fourni par le moteur. Nemo
  ne transforme pas une durée écoulée en pourcentage fictif.
- `percent: None` indique une étape ou une activité. Pour un sous-processus qui
  tourne encore, l'adaptateur émet périodiquement un battement de vie avec le temps
  écoulé. Cela prouve que le processus n'est pas terminé ; cela ne garantit pas à
  lui seul qu'il progresse en calcul ou qu'il n'est pas bloqué.
- Une réussite n'est signalée qu'après le code de sortie attendu et la validation
  de la sortie. Un échec de processus, un timeout ou une sortie invalide reste une
  erreur et ne doit jamais être présenté comme un succès.

## Affichage CLI

En terminal interactif, Nemo affiche une ligne réécrite avec un indicateur animé,
le pourcentage lorsqu'il existe, l'étape et le temps écoulé. En sortie redirigée,
les événements sont des lignes lisibles sur `stderr`.

Le pourcentage est toujours relatif à l'étape/outillage explicitement affiché
(par exemple « normalisation FFmpeg » puis « reconnaissance audio Whisper ») ;
le temps écoulé, lui, couvre toute la commande Nemo. Nemo ne présente pas encore
un pourcentage global pondéré entre plusieurs moteurs successifs.

Avec `--json`, chaque événement de progression est émis comme un objet JSON
indépendant (NDJSON) sur `stderr`. Le résultat métier final reste sur `stdout` et
peut donc être consommé comme JSON sans mélange avec la progression.

`--quiet` ne désactive pas le suivi d'une opération longue : il retire les messages
non essentiels, pas les informations nécessaires pour savoir qu'un traitement
est en cours ou a échoué.

## Intégrations actuelles

- **Whisper.cpp** : `--print-progress` est activé lorsqu'un callback est fourni.
  L'adaptateur analyse uniquement les événements natifs `progress = N%` envoyés sur
  `stderr`. Il continue à drainer `stdout` et `stderr`, limite la mémoire conservée,
  applique un timeout et publie un battement de vie chaque seconde.
- **FFmpeg** : la normalisation utilise `-progress pipe:1 -nostats`. Les lignes
  `out_time_us` (ou le champ historique `out_time_ms`) sont rapprochées de la durée
  connue pour calculer un pourcentage. Le 100 % n'est annoncé qu'à la fin du
  processus ; l'application termine ensuite les vérifications et la publication
  atomique du WAV.
- **FFprobe** : l'inspection et les vérifications de sortie ne fournissent pas de
  pourcentage pertinent. L'adaptateur annonce les étapes et émet des battements de
  vie, sans fabriquer de progression numérique.
- **Interrogation des versions** : les commandes de version FFmpeg, FFprobe et
  Whisper sont elles aussi observables et bornées par un timeout.
- **Digest One-Shot et Map-Reduce** : `run` et `resume` publient les étapes de
  résolution/validation du profil, chargement du paquet, comptage/planification,
  appels provider, réutilisation des checkpoints, validation et persistance.
  Dans un terminal, la CLI anime le spinner indépendamment des appels réseau et
  conserve les quatre dernières étapes comme historique. Les événements ne
  prétendent pas représenter un pourcentage global.

Les pourcentages réellement reçus des moteurs sont persistés dans la progression
SQLite des jobs. Les battements de vie sont des événements d'affichage éphémères :
ils ne sont pas écrits en base à chaque seconde afin d'éviter des écritures SQLite
inutiles. Le job conserve donc le dernier pourcentage durable, consultable avec
`nemo jobs show`. La détection et la récupération automatiques d'un processus Nemo
interrompu restent distinctes de ces événements de progression.

Pour les digests, les événements sont affichés sur `stderr`. En terminal, une
ligne de spinner reste active même pendant une requête provider synchrone ; en
sortie redirigée, seuls les changements d'étape sont écrits. Avec `--json`, les
événements sont des objets NDJSON sur `stderr`, séparés du résultat JSON sur
`stdout`.

## Règle pour les nouveaux adaptateurs

Tout nouvel adaptateur d'exécution longue (OCR, LLM, conversion, export ou autre)
qui prend en charge une progression doit implémenter la variante `*_with_progress`
correspondante. Il doit publier les pourcentages natifs lorsqu'ils existent, sinon
au moins le démarrage, des battements de vie et la fin/erreur. Les callbacks sont
synchrones et ne doivent pas bloquer le thread de lecture du sous-processus. Les
lecteurs de pipes drainent les flux en parallèle, avec des limites de mémoire et
un timeout explicite.

## Journaux techniques

Les événements `tracing` sont distincts des événements de progression et du résultat métier.
Par défaut, les niveaux INFO et supérieurs sont conservés dans le journal du vault
(`.nemo/logs/`) ; les niveaux DEBUG sont ajoutés au fichier lorsque `--debug` ou un
filtre `RUST_LOG` les active. Les fichiers sont séparés par jour, découpés à 10 Mio et
les fichiers vieux de plus de 14 jours sont nettoyés au démarrage. Les avertissements
et erreurs restent visibles sur `stderr`. `--info` affiche les événements INFO sur
`stderr`, tandis que `--debug` affiche également DEBUG. En mode `--json`, les
journaux techniques restent dans le fichier même avec ces options afin de réserver
`stderr` au flux de progression NDJSON.

Le flux JSON métier reste exclusivement sur `stdout`. Avec `--json`, la progression
NDJSON reste sur `stderr` ; elle ne doit jamais être mélangée aux lignes de journal
ou à la réponse JSON.

## Corrélation inter-couches

`ExecutionProgress` transporte facultativement `operation_id`, `ai_operation_id` et
`run_id`. Le runner commun enrichit les événements `OperationEvent` au fur et à mesure
que les identifiants persistants sont créés ; les événements terminaux gardent les IDs
même si le run n'existait pas au démarrage. `OperationEvent` est sérialisable et
désérialisable afin de servir de contrat de transport commun aux adaptateurs CLI, Web
et GUI. Les champs de corrélation absents sont omis du JSON.

Pour les commandes `--json`, ces identifiants apparaissent dans les événements NDJSON
sur `stderr`, tandis que le résultat métier reste seul sur `stdout`. Les journaux
techniques de `tracing` sont routés vers le fichier rotatif du vault ; ils ne sont
jamais injectés dans les payloads de résultat.

Les générations Topics et Questions publient désormais dans leur callback typé les
identifiants du run de génération et de l'opération IA persistée avant l'appel au
fournisseur. Les méthodes historiques conservent leur signature et exécutent le même
traitement avec un callback silencieux lorsqu'aucun suivi n'est demandé.

## Instrumentation des cas d'utilisation et protection des secrets

Les 120 entrées publiques `NemoApp::*_use_case` (y compris la variante avec progression)
possèdent un span `tracing` avec un champ `operation` stable. Ces spans utilisent `skip_all` :
les arguments complets ne sont jamais
enregistrés automatiquement, car ils peuvent contenir des prompts, des chemins, du contenu
de cours ou des valeurs confidentielles. Les appels imbriqués héritent du span parent.
Le runner ajoute `correlation_id` (identique à l'`operation_id` partagé avec les événements),
`operation`, `run_id`, `ai_operation_id` et `target` dès que ces identifiants sont connus.

`nemo_core::redact_secrets` assainit les messages avant leur journalisation ou leur
transmission. Il masque les valeurs `Bearer`, `Authorization`, `Proxy-Authorization`,
`x-api-key`, `x-goog-api-key`, les variantes courantes de `api_key`, `api_secret`,
`client_secret`, `private_key`, `access_token`, `refresh_token`, `session_token`, `password`,
`passwd`, `credential`, `secret` et `token`, sous forme
`clé=valeur`, `clé: valeur` ou champ JSON, sans tenir compte de la casse. Ce helper est
explicite : il ne remplace pas une politique de journalisation sûre et n'est pas un filtre
automatique appliqué à chaque champ `tracing`. Les nouveaux événements doivent donc
continuer à utiliser `skip_all`, des métadonnées non sensibles ou `Redacted<T>` ; ils ne
doivent jamais inclure de prompt, de réponse brute, de correction ou de secret.

L'initialisation du subscriber appartient à l'hôte. Le binaire CLI installe ses couches
fichier/terminal et leurs filtres ; `nemo-web` reste une bibliothèque et exige que son hôte
initialise `tracing` avant de démarrer le serveur. Une future GUI pourra donc configurer
ses propres destinations et niveaux sans que `nemo-app` ou `nemo-web` prennent possession
du subscriber global.

`scripts/check-observability.sh` contrôle que chaque cas d'utilisation public conserve
son span `skip_all`. Les points d'entrée et handlers principaux de `nemo-web` disposent
aussi de spans dédiés pour le serveur de quiz, l'import temporaire et les routes de lecture/
soumission. Le script est exécuté par `scripts/verify.sh` et la CI.
