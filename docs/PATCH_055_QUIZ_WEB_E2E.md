# Patch 055 — Tests bout en bout du quiz web

## Objectif

Renforcer les preuves de fonctionnement de la phase 6 sans ajouter de logique métier parallèle. Les tests utilisent le véritable serveur Axum sur un socket TCP local et la même session persistée que le CLI.

## Couverture ajoutée

- matrice QR terminal : présence d'une matrice régulière de dimensions cohérentes, sans exposer le jeton en texte ;
- serveur HTTP en écoute : ressource HTML et en-têtes de sécurité ;
- périmètre : route d'administration inconnue refusée ;
- API : requête sans Bearer refusée ;
- confidentialité : les données du quiz initial ne contiennent aucune clé de correction ;
- parcours complet : soumission d'une réponse, correction, score et état terminé ;
- persistance : fermeture puis réouverture du vault et vérification de la session terminée ;
- arrêt : fermeture réelle du serveur après la dernière réponse et à l'expiration du TTL.

## Limite du test automatisé

Les tests TCP couvrent le serveur sur loopback. Ils ne remplacent pas le contrôle matériel de l'accès depuis un iPhone sur le même Wi-Fi : cette validation dépend du réseau local et du pare-feu de la machine qui exécute Nemo.
