# Politique de sécurité

Nemo manipule des contenus de cours, des enregistrements vocaux et potentiellement des données de tiers. La protection des originaux, des secrets et de la base locale est prioritaire.

## Signaler une vulnérabilité

Ne publiez pas de secret, de donnée personnelle ou de procédure d'exploitation dans une issue publique. Contactez le mainteneur via le canal privé configuré dans le dépôt et fournissez une description, l'impact, les versions concernées et un moyen de reproduire sans données réelles.

## Règles de développement

- Ne jamais committer de jeton, clé API, mot de passe ou fichier `.env`.
- Ne jamais journaliser le contenu brut des cours, des transcriptions ou des prompts par défaut.
- Valider les chemins et refuser les traversées (`..`) ainsi que les liens symboliques non autorisés.
- Préserver les originaux ; toute transformation doit produire une dérivation.
- Borner les tailles, durées, retries et ressources des traitements futurs.
- Garder le serveur web local désactivé par défaut ; le mode LAN exigera appairage, jeton à durée courte et périmètre réduit.
- Utiliser SQLite avec transactions, clés étrangères et API Backup dédiée ; ne pas copier la base active par `cp`.
