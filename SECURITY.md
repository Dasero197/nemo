# Politique de sécurité

Nemo manipule des contenus de cours, des enregistrements vocaux et potentiellement des données de tiers. La protection des originaux, des secrets et de la base locale est prioritaire.

## Signaler une vulnérabilité

Ne publiez pas de secret, de donnée personnelle ou de procédure d'exploitation dans une issue publique. Pour un dépôt GitHub dont le signalement privé est activé, utilisez l'onglet **Security → Report a vulnerability** afin d'ouvrir un avis privé. Si cette fonction n'est pas disponible, ne publiez pas de détails sensibles : demandez d'abord au mainteneur un canal privé via le moyen de contact officiel affiché sur le dépôt. Fournissez une description, l'impact, les versions concernées et un moyen de reproduire sans données réelles.

Avant la première publication publique, les mainteneurs doivent activer le signalement privé GitHub ou ajouter ici une adresse de sécurité dédiée. Aucune adresse de contact privée n'est actuellement publiée dans ce fichier.

## Règles de développement

- Ne jamais committer de jeton, clé API, mot de passe ou fichier `.env`.
- Ne jamais journaliser le contenu brut des cours, des transcriptions ou des prompts par défaut.
- Valider les chemins et refuser les traversées (`..`) ainsi que les liens symboliques non autorisés.
- Préserver les originaux ; toute transformation doit produire une dérivation.
- Borner les tailles, durées, retries et ressources des traitements futurs.
- Garder le serveur web local désactivé par défaut ; le mode LAN exigera appairage, jeton à durée courte et périmètre réduit.
- Utiliser SQLite avec transactions, clés étrangères et API Backup dédiée ; ne pas copier la base active par `cp`.

## Versions prises en charge

Aucune politique de branches ou de durée de support n'est encore définie. Indiquez dans les futures annonces de version les branches et versions effectivement maintenues ; ne supposez pas qu'une ancienne version reste corrigée.
