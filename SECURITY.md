# Politique de sécurité

Nemo manipule des contenus de cours, des enregistrements vocaux et potentiellement des données de tiers. La protection des originaux et des secrets est prioritaire. Les données du vault (base SQLite, documents, transcriptions et artefacts) ainsi que les sauvegardes Nemo sont stockées en clair par l'application; elles ne sont pas chiffrées par Nemo. Utilisez le chiffrement du système d'exploitation et protégez les sauvegardes.

Les appels configurés vers des fournisseurs LLM distants transmettent au fournisseur les contenus nécessaires à la génération. Avant d'utiliser un tel fournisseur, consultez ses conditions et sa politique de conservation. Avec un fournisseur local, ces requêtes ne sont pas envoyées à un service distant par Nemo.

## Signaler une vulnérabilité

Ne publiez pas de secret, de donnée personnelle ou de procédure d'exploitation dans une issue publique. Utilisez de préférence le signalement privé de GitHub : onglet **Security → Report a vulnerability** du dépôt, qui ouvre un avis visible des seuls mainteneurs. Si cette fonction n'est pas disponible, écrivez à l'adresse de contact publiée dans [CODE_OF_CONDUCT.md](./CODE_OF_CONDUCT.md), sans détail sensible dans un premier message si possible. Fournissez une description, l'impact, les versions concernées et un moyen de reproduire sans données réelles.

## Règles de développement

- Ne jamais committer de jeton, clé API, mot de passe ou fichier `.env`.
- Ne jamais journaliser le contenu brut des cours, des transcriptions ou des prompts par défaut.
- Valider les chemins et refuser les traversées (`..`) ainsi que les liens symboliques non autorisés.
- Préserver les originaux ; toute transformation doit produire une dérivation.
- Borner les tailles, durées, retries et ressources des traitements futurs.
- Garder le serveur web local désactivé par défaut ; l'import LAN n'est ouvert que sur demande : il utilise un jeton temporaire, accepte un seul fichier et s'arrête à l'expiration du jeton.
- Utiliser SQLite avec transactions, clés étrangères et API Backup dédiée ; ne pas copier la base active par `cp`.

## Versions prises en charge

Aucune politique de branches ou de durée de support n'est encore définie. Indiquez dans les futures annonces de version les branches et versions effectivement maintenues ; ne supposez pas qu'une ancienne version reste corrigée.
