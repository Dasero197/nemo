# Politique de sécurité

Nemo manipule des contenus de cours, des enregistrements vocaux et potentiellement des données de tiers. La protection des originaux et des secrets est prioritaire. Les données du vault (base SQLite, documents, transcriptions et artefacts) ainsi que les sauvegardes Nemo sont stockées en clair par l'application; elles ne sont pas chiffrées par Nemo. Utilisez le chiffrement du système d'exploitation et protégez les sauvegardes.

Les appels configurés vers des fournisseurs LLM distants transmettent au fournisseur les contenus nécessaires à la génération. Avant d'utiliser un tel fournisseur, consultez ses conditions et sa politique de conservation. Avec un fournisseur local, ces requêtes ne sont pas envoyées à un service distant par Nemo.

## Signaler une vulnérabilité

Ne publiez pas de secret, de donnée personnelle ou de procédure d'exploitation dans une issue publique. Pour un dépôt GitHub dont le signalement privé est activé, utilisez l'onglet **Security → Report a vulnerability** afin d'ouvrir un avis privé. Si cette fonction n'est pas disponible, ne publiez pas de détails sensibles : demandez d'abord au mainteneur un canal privé via le moyen de contact officiel affiché sur le dépôt. Fournissez une description, l'impact, les versions concernées et un moyen de reproduire sans données réelles.

Avant la première publication publique, les mainteneurs doivent activer le signalement privé GitHub. Si cette fonction n'est pas activée, la procédure actuelle demande de solliciter un canal privé sans publier les détails; il faut configurer un canal de sécurité dédié avant d'annoncer le dépôt.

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
