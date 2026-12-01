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

## Acceptation manuelle de la gestion des dépendances (0.2.0)

Les tests automatisés ne remplacent pas une validation sur des machines propres
avec les gestionnaires et toolchains réels. Pour chaque cible officielle :

- Linux x86_64 : tester au minimum une distribution Debian/Ubuntu (APT), Fedora
  (DNF) et Arch/Manjaro (Pacman), y compris la détection `ID` / `ID_LIKE` ;
- macOS x86_64 et Apple Silicon : tester Homebrew présent, absent et un chemin
  d'installation qui utilise la toolchain Xcode ;
- Windows x86_64 : tester WinGet présent/absent, la présence des composants C++
  x64 de Visual Studio Build Tools et la reprise après ouverture d'un nouveau
  terminal lorsque le `PATH` vient d'être modifié.

Sur une installation neuve sans vault, vérifier également que `nemo doctor`
retourne les contrôles système et un statut `not_configured` pour le vault, sans
initialiser le vault ni sa base. Répéter avec un vault valide et avec un répertoire
existant mais invalide : dans ce dernier cas, le rapport doit signaler l'erreur
du vault tout en conservant les contrôles système.

Sur les plateformes concernées, vérifier `nemo deps list`, `nemo doctor`,
`nemo deps install --needed` et `nemo deps install --all` ; confirmer que les
prérequis conditionnels ne sont proposés que lorsqu'ils sont nécessaires, que
les dépendances optionnelles restent non bloquantes, que la relance après
installation est idempotente et qu'une source manuelle n'est pas exécutée comme
une installation automatique. Tester également le modèle Whisper valide, le
fichier modèle invalide déjà présent (qui doit être préservé) et le chemin
personnalisé via configuration / `NEMO_WHISPER_MODEL`.

## Acceptation manuelle avec des ressources réelles

Les contrôles suivants ne sont pas simulés par le test CLI et restent à réaliser sur la machine cible :

- import `ingest add --upload` depuis un téléphone et un autre ordinateur, avec un document et un enregistrement audio ;
- capture avec un microphone réel et récupération après interruption ;
- transcription avec le modèle Whisper choisi, ainsi que l'extraction/OCR sur des PDF représentatifs ;
- correction d'une transcription : retimer un segment, corriger son texte, en fusionner deux, en diviser un, supprimer un bloc et approuver une liste vide ; vérifier que les timestamps restent dans la durée du fichier, que les anciennes révisions et le JSON brut ne changent pas et que FTS reflète la dernière révision approuvée ;
- récupération d'un job Whisper échoué dont le JSON brut contient un segment à durée nulle : vérifier que `nemo transcript recover` ne relance pas Whisper, conserve le texte du segment dans les diagnostics, puis permet de le replacer manuellement après écoute ;
- ouvrir deux éditeurs sur le même run : la première sauvegarde doit réussir et le second brouillon devenu obsolète doit être refusé sans créer de branche concurrente ;
- génération Digest avec un fournisseur configuré et revue des preuves ;
- rendu visuel PDF avec Typst, thèmes/templates personnalisés et documents de plusieurs pages ;
- quiz web depuis un téléphone sur le réseau local ;
- déplacement d'une sauvegarde vers un autre emplacement et vérification de la restauration ;
- synchronisation Git avec le remote de l'utilisateur, après inspection de l'aperçu.

L'Annexe A de la [spécification d'implémentation](./specification/nemo-specification-implementation-v1.0.md) fournit le scénario long. Les outils externes ou les credentials ne sont pas requis par la suite automatisée.

Lors d'un retour de test, fournir la commande, le système, la version de l'outil externe concerné, le résultat attendu et l'erreur observée. Retirer les contenus privés et ne jamais transmettre de clé, token ou mot de passe.
