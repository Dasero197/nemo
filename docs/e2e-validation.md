# Validation E2E de Nemo

## Parcours local automatisé

Lancer le scénario CLI qui exécute le véritable binaire `nemo` dans un vault et une configuration temporaires :

```bash
cargo test -p nemo-cli --test e2e
```

Le parcours traverse l'initialisation, la création d'une année, d'un cours et d'une séance, l'import d'un texte source et d'un rapport de TP (`lab_report`), la recherche FTS5, la revue humaine d'une question, un quiz déterministe, puis la création et la vérification d'une sauvegarde. Il contrôle également les tableaux en sortie humaine de `quiz sessions` et `backup list`. Il prévalide et restaure le snapshot vers un nouveau vault, puis vérifie que la recherche et la session de quiz persistent.

Le test n'utilise ni microphone, ni modèle ASR/LLM, ni réseau, ni données personnelles. Il contrôle aussi que l'import ne modifie pas le fichier source et que le mode `restore --dry-run` ne crée pas sa destination.

Les tests HTTP du quiz web sont dans `crates/nemo-web/src/tests.rs`. La CI
exécute les tests workspace et le build sur Linux, macOS et Windows ; le
formatage, Clippy, la documentation Rust et le contrôle des licences tournent
dans son job qualité sur Linux. Cela ne remplace pas les essais manuels avec
les périphériques et outils externes de chaque système.

## Acceptation manuelle avec des ressources réelles

Les contrôles suivants ne sont pas simulés par le test CLI et restent à réaliser sur la machine cible :

- import `ingest add --upload` depuis un téléphone et un autre ordinateur, avec un document et un enregistrement audio ;
- capture avec un microphone réel et récupération après interruption ;
- transcription avec le modèle Whisper choisi, ainsi que l'extraction/OCR sur des PDF représentatifs ;
- génération Digest avec un fournisseur configuré et revue des preuves ;
- rendu visuel PDF avec Typst, thèmes/templates personnalisés et documents de plusieurs pages ;
- quiz web depuis un téléphone sur le réseau local ;
- déplacement d'une sauvegarde vers un autre emplacement et vérification de la restauration ;
- synchronisation Git avec le remote de l'utilisateur, après inspection de l'aperçu.

L'Annexe A de la [spécification d'implémentation](./specification/nemo-specification-implementation-v1.0.md) fournit le scénario long. Les outils externes ou les credentials ne sont pas requis par la suite automatisée.

Lors d'un retour de test, fournir la commande, le système, la version de l'outil externe concerné, le résultat attendu et l'erreur observée. Retirer les contenus privés et ne jamais transmettre de clé, token ou mot de passe.
