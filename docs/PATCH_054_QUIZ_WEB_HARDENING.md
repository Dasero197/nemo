# Patch 054 — durcissement et tests HTTP du quiz web local

## Objectif

Fiabiliser le serveur `nemo-web` livré au patch 053 avant de poursuivre les validations réseau de la phase 6.

## Modifications

- Sérialiser les lectures cohérentes et les soumissions de réponses avec un verrou partagé par le serveur : deux requêtes concurrentes ne peuvent plus enregistrer deux fois la même question.
- Réauthentifier la requête après l'attente du verrou afin de tenir compte de l'expiration du jeton pendant cette attente.
- Authentifier la requête avant de lire ou désérialiser son corps HTTP.
- Borner à 8 Kio le corps JSON d'une réponse ; renvoyer `413` si la limite est dépassée et `400` pour un JSON invalide ou un champ inconnu.
- Refuser les options inconnues, les doublons d'options et plusieurs choix pour `single_choice` / `true_false`.
- Distinguer le rejeu d'une réponse déjà enregistrée (`409`) d'une réponse mal formée (`422`).
- Exécuter les cas d'usage synchrones de `NemoApp` via `tokio::task::spawn_blocking` afin de ne pas bloquer les threads de traitement HTTP avec les accès SQLite.
- Extraire la construction du routeur pour permettre des tests d'intégration HTTP sans ouvrir de port réseau.

## Couverture ajoutée

Les tests couvrent notamment :

- authentification absente/incorrecte et expiration ;
- authentification avant parsing du corps ;
- JSON invalide, champ inconnu et corps trop volumineux ;
- route d'administration inexistante et absence de clé de réponse dans la vue initiale ;
- en-têtes de sécurité et politique `no-store` ;
- sélection invalide, options dupliquées/inconnues et cardinalité mono-réponse ;
- correction, persistance, score final et rejet du rejeu ;
- soumissions concurrentes pour une même question ;
- questions `single_choice`, `multi_select` et `true_false`, ainsi que la possibilité de passer une question ;
- bind loopback par défaut et refus de démarrer sur une session terminée.

## Vérification

À exécuter sur l'environnement de développement :

```bash
cargo test -p nemo-web
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

La validation réelle de l'accès iPhone sur le Wi-Fi local reste un test manuel de recette de phase 6 :

```bash
nemo quiz web --lan --ttl 30
```
