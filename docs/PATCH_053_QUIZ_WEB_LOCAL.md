# Patch 053 — première tranche du quiz web local

## Objectif

Ajouter le premier parcours web fonctionnel de la phase 6, déclenché uniquement
par `nemo quiz web`. Le serveur est temporaire et limité à une session de quiz
persistée ; il réutilise les cas d'usage de `nemo-app` et le moteur de correction
existant.

## Commandes

Mode PC, lié exclusivement à la boucle locale :

```bash
nemo quiz web
```

Mode réseau local, à activer explicitement pour répondre depuis un iPhone :

```bash
nemo quiz web --lan --ttl 30
```

`--ttl` accepte une durée de 1 à 1440 minutes et vaut 30 minutes par défaut.
Le nombre de questions et le cours utilisent les valeurs par défaut du parcours
`nemo quiz` (cours courant ou cours éligible unique, 5 questions par défaut).

Le serveur choisit un port TCP libre. En mode LAN, il écoute uniquement sur
l'adresse IPv4 privée détectée (pas sur toutes les interfaces) et l'affiche. Le QR et le lien embarquent un jeton
aléatoire UUIDv4 dans le fragment URL (`#token=...`) : ce fragment n'est pas
transmis dans la requête HTTP. Le navigateur retire le fragment de la barre
d'adresse après lecture puis envoie le jeton avec l'en-tête `Authorization:
Bearer`.

## Contrat HTTP

- `GET /` : page statique responsive, sans données du coffre.
- `GET /app.js` et `GET /style.css` : assets locaux intégrés au binaire.
- `GET /api/quiz` : état de la session et questions filtrées ; aucune clé de
  correction n'est envoyée.
- `POST /api/answer` : enregistre une réponse à la prochaine question non répondue.
  Les ID de question et de version sont déterminés côté serveur depuis le plan
  immuable ; le client ne peut pas choisir une autre version.

Toutes les routes API exigent le jeton Bearer, vérifié en temps constant pour
les valeurs de longueur attendue. Les réponses API ont `Cache-Control: no-store`.
Le serveur ne définit aucune route de fichiers, de configuration,
d'administration ou de liste globale des sessions. Les bonnes options et
l'explication ne sont renvoyées qu'après l'enregistrement de la réponse.

Le serveur s'arrête à la fin du quiz, à l'expiration du TTL ou avec Ctrl+C. Si le
TTL expire ou si l'utilisateur interrompt le serveur avant la fin, la session
reste `in_progress` et peut être reprise avec `nemo quiz resume <REF>`.

## Sécurité et limites de cette tranche

- `127.0.0.1` est la seule adresse d'écoute par défaut.
- `--lan` est obligatoire pour accepter les connexions d'autres appareils.
- Le jeton est aléatoire, limité à une session, temporaire et non placé dans une
  query string.
- L'interface et les assets sont servis localement ; aucune ressource distante
  ni CDN n'est chargé.
- Le mode LAN utilise HTTP et doit être réservé à un réseau local de confiance.
  La phase 6 ne prévoit ni exposition Internet, ni tunnel distant.
- Cette tranche n'ajoute pas encore l'appairage QR persistant : le QR contient
  directement le lien temporaire de cette session.

## Validation ciblée

```bash
cargo test -p nemo-web
cargo test -p nemo-cli quiz_and_stats_commands_parse_the_phase_five_contract
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Le test `quiz_view_never_serializes_the_answer_key` vérifie que le JSON initial
n'expose ni `correct_option_ids` ni `is_correct`. Le test d'authentification
couvre l'absence de jeton, un jeton erroné, un jeton correct et l'expiration.
Le test workspace demeure obligatoire avant clôture.
