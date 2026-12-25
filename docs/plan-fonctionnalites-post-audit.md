# Plan des fonctionnalités après l’audit

État au 25/12/2026 : les trois features acceptées sont implémentées et leur audit automatisé est
terminé sur des branches successives. Le rapport d'espace, le retrait des originaux sensibles,
la trace durable, le nettoyage et la purge sont disponibles sur `feature/reproducibility-cleanup`
(HEAD `6af1731`). La vérification locale complète est verte. L'intégration vers `develop`, puis
`main`, reste à faire par les PR et contrôles GitHub prévus dans le guide développeur; la
préparation et la publication de la prochaine release viennent ensuite. La mascotte ASCII reste
une piste distincte et différée.

## Décisions du propriétaire

Sauf précision ci-dessous, le propriétaire accepte les recommandations par défaut présentées dans
`audit-reste/questions-fonctionnalites.md`.

| Décision | Choix retenu |
| --- | --- |
| Q1 | Quatre niveaux de nettoyage, numérotés 0 à 3; la future commande `clean` de Nemo sans option vise L0. |
| Q2 | Un WAV dont les transcriptions sont toutes terminées et validées peut partir à L1. Un WAV nécessaire à la reprise d’un traitement incomplet reste protégé; L2 ne peut le supprimer qu’après reproduction et égalité du SHA. |
| Q3 | Garder le dernier run valide et chaque run référencé; autres runs seulement au niveau 3. |
| Q4 | Sorties IA payées uniquement en L3, avec `--include-paid`, coût affiché et confirmation par opération. |
| Q5 | Suppression directe pour L0/L1; quarantaine et restauration pour L2/L3. |
| Q6 | Rétention configurable des sauvegardes, garder la dernière vérifiée, ajouter `backup prune` et `backup remove`. |
| Q7 | Protéger modèle par défaut, modèles référencés par les réglages/transcriptions et modèles utilisés récemment. |
| Q8 | Découverte par signature Nemo depuis le dossier personnel actif et le dossier du binaire Nemo; chemins explicitement fournis ajoutés. Un chemin `/` demandé explicitement autorise une recherche à partir de la racine. Les entrées inaccessibles sont signalées et ignorées. |
| Q9 | État explicite « retiré » dans les données et le paquet; aucun faux fichier vide dans le vault. |
| Q10 | Retirer l’original et ses dérivés de même nature. Garder les informations dérivées de nature différente : transcription pour audio, texte extrait/indexé et résultats pédagogiques pour PDF/texte. |
| Q11 | Les originaux audio sensibles ne sont pas envoyés à l’ASR distant sans autorisation spécifique. Le traitement IA distant du texte déjà dérivé reste permis sans autorisation supplémentaire. Les sauvegardes/exportations savent exclure les originaux sensibles. |
| Q12 | L’export réussit par défaut en marquant les originaux sensibles comme retirés; son bilan nomme ce qui a été omis. `--include-sensitive` inclut explicitement les originaux. |
| Q13 | Garder SHA-256, taille et nom par défaut; le profil strict neutralise le nom. |
| Q14 | Ordre : `nemo storage`, confidentialité/retrait, trace de reproductibilité, nettoyage et purge. Chaque feature est auditée avec le processus de la campagne. |

Les dix choix techniques acceptés sont : trace de sortie dans une table durable; preuve de trace
pour L1 et réexécution avec comparaison SHA pour L2; enregistrer les versions/identités d’outils
sans les épingler; pas de mode ASR artificiellement déterministe; ne jamais supprimer les fichiers
posés à la main; purge des téléchargements dans `nemo deps … prune`; `nemo storage` en lecture
seule, tailles allouées et apparentes, caches et masquage des chemins; déplacer les fichiers
`nemo-recu-*` sous les données Nemo et rendre la rétention des journaux configurable; marque
confidentielle par document propagée par empreinte et aux compilations dépendantes; imports
réparables par source complète ou rattachement de même SHA; vocabulaire français « confidentiel »
et « retiré », options `--sensitive` / `--withhold`, format 1.1 seulement pour les paquets qui
contiennent un retrait.

## Ordre et conception

### 1. `nemo storage` — rapport d’espace en lecture seule

- Produire un rapport distinct pour chaque vault découvert, les données et la configuration
  utilisateur, les outils/modèles Nemo et les caches externes connus.
- Afficher tailles apparentes et allouées, occupation totale et espace libre par volume, nombre
  de fichiers, catégorie, état d’usage, « pourquoi conservé » et commande qui pourrait libérer
  l’espace. Les catégories couvrent originaux, extraits, dérivés, runs IA, base, travail,
  sauvegardes, journaux, ressources installées et autres. Un fichier partagé par lien dur n’est
  compté qu’une fois dans les totaux.
- Fournir un JSON versionné et un cache de mesures invalide explicitement par `--refresh`.
- Ne jamais supprimer ni modifier un fichier; les chemins restent locaux et peuvent être masqués
  dans un rapport destiné au partage.
- Découvrir les vaults en lisant leur signature Nemo depuis le dossier personnel actif et le
  dossier contenant l’exécutable Nemo; dédupliquer les chemins qui se recouvrent. Ne pas suivre
  les liens symboliques. Ignorer les répertoires auxquels l’utilisateur actif n’a pas accès et
  signaler le nombre d’entrées ignorées. Un chemin de recherche fourni par l’utilisateur ajoute
  une racine; `/` déclenche bien une recherche à partir de la racine si l’utilisateur le demande.

### 2. Contenu confidentiel et export avec retrait

- Ajouter un état interrogeable par document, distinct de la provenance : normal/sensible et
  original présent/retiré. Faire passer les opérations qui ouvrent un original par un accès
  typé qui refuse un original retiré avec une marche à suivre. Persister l’état dans une colonne
  de base migrée et dans le manifeste; ne pas le cacher dans un champ JSON non indexé.
- Poser/retirer la marque à l’import et via les commandes document; la propager aux copies de
  même SHA et aux artefacts dérivés dont la source est marquée.
- Le paquet enregistre un élément « retiré » sans blob. L’export en dossier peut ajouter un
  marqueur explicatif; le vault n’a pas de fichier vide remplaçant l’original.
- Retirer les dérivés audio de même nature avec l’original audio, mais garder transcription et
  digests. Retirer l’original PDF/texte tout en gardant extraction, index et résultats issus de
  ce contenu. Le comportement d’archives doit appliquer ces classes sans ambiguïté.
- Empêcher l’ASR distant d’un original sensible par défaut; demander une autorisation propre à
  la commande pour envoyer l’audio. Le texte dérivé peut continuer vers le moteur IA distant.
- `nemo export` continue avec un bilan explicite des originaux retirés. `--include-sensitive`
  inclut les originaux seulement après demande explicite. Les sauvegardes proposent
  `--exclude-sensitive`.
- Un paquet contenant un retrait annonce la fonctionnalité requise en version 1.1; les paquets
  complets restent en 1.0. Un original complet déjà présent gagne à l’import; un original de
  même SHA peut rétablir l’état complet.

### 3. Trace de reproductibilité, nettoyage et purge des dépendances

**État de la branche `feature/reproducibility-cleanup` au 25/12/2026 : implémentée et vérifiée.**
Les runs conservent dans SQLite les SHA-256 et tailles des manifestes d'entrée et des sorties.
`nemo clean` couvre L0, les restes audio historiques et les WAV normalisés qui ont au moins une
transcription associée et dont toutes les transcriptions sont réussies et validées; les jobs
actifs ou les traces inconnues protègent le WAV. L'application rescane sous le verrou partagé avec
les opérations de contenu et revalide les empreintes. `nemo deps prune`, `nemo backup prune` et
`nemo backup remove` sont présents. Le niveau L3 cible un seul résultat IA payé par commande,
exige `--include-paid`, `--yes` et la répétition de l'identifiant, garde le manifeste, met en
quarantaine résultat et checkpoints ensemble, protège le dernier résultat de chaque identité et
permet la restauration. L2 couvre
les WAV normalisés sans référence ni job incomplet : il compare la source, les options, FFmpeg,
FFprobe, le SHA-256 et la taille après une nouvelle normalisation, puis met le WAV en quarantaine
et sait le restaurer. Les autres artefacts sans trace complète restent protégés. Les runs
conservent leur empreinte d'entrée et de sortie quand ces fichiers existent et sont ordinaires;
l'absence de preuve empêche le nettoyage. La relecture adverse a vérifié la restauration, les
chemins symboliques, les changements entre aperçu et application, le dernier résultat IA, les
checkpoints, les verrous de confidentialité/sauvegarde et les échecs de rollback. La gate complète
`scripts/verify.sh < /dev/null` est passée avec `set -m` et l'environnement isolé.

Une idée d’évolution non prioritaire reste en attente : afficher une petite mascotte Nemo en ASCII
dans certaines commandes courtes et, pendant les opérations longues, proposer une animation ANSI
à la place du spinner. Les visuels source (PNG/MP4) et les choix de terminal restent à fournir et
à discuter; cette piste ne fait pas partie de la présente feature ni de son audit.

- Ajouter un registre durable des entrées/sorties : SHA, taille, type d’artefact, source, options,
  pipeline, empreinte/version des outils et modèle. La trace doit survivre à la suppression du
  dossier du run.
- La future commande `clean` de Nemo est toujours à blanc par défaut; `--yes` applique le niveau choisi. L0 traite les
  restes démontrés sans valeur. L1 traite les artefacts inutilisés, exactement reconstruisibles
  ou rendus sans dépendance de reprise par une transcription validée. L2 ne traite un artefact
  conditionnellement reproductible qu’après vérification des versions et reproduction identique
  du SHA; il ne supprime un run historique que s’il n’est référencé par aucune transcription,
  révision, preuve, digest ou job de reprise. L3 exige `--yes` et une confirmation textuelle; les
  sorties payées exigent aussi `--include-paid` et sont listées séparément avec leur coût.
- Le plan à blanc donne catégorie, raison, quantité, octets réellement libérables, coût de
  recalcul, état de sauvegarde et commandes. Avant application, rescanner et refuser si les
  candidats ont changé.
- Garder toujours les bases, originaux présents, brouillons humains, décisions, preuves citées,
  fichiers inconnus ou posés à la main, captures incomplètes, imports en cours et données encore
  nécessaires à la reprise. Un fichier sans entrée connue n’est jamais déclaré inutile au seul
  motif qu’il n’est pas référencé en base.
- Coordonner les verrous de jobs, imports, digest, transcription et sauvegarde. Ne pas déduire
  qu’un job est mort uniquement de son état SQLite. Ne jamais suivre de symlink. Une interruption
  doit laisser un plan reprenable. Revalider chaque candidat juste avant suppression, tenir
  compte des liens durs, laisser une période de grâce après arrêt brutal et rendre la purge
  idempotente.
- Le rapport `doctor` et le plan de nettoyage partagent le classificateur; ils ne doivent pas
  donner des listes de candidats contradictoires.
- Modèles, outils et workers se purgent par `nemo deps` avec l’action `prune`. L’option `--deps`
  de la future commande `clean` délègue à
  cette commande et agrège les aperçus; les actions restent du ressort de `nemo deps`.
- Garder les modèles par défaut, ceux définis dans les ensembles de transcription, ceux cités
  par l’historique utile et ceux utilisés dans les N derniers runs. Afficher la version avant de
  retirer un ancien worker; ne pas retirer un moteur actif sans avertissement.
- Ajouter les commandes de rétention/suppression de sauvegardes et protéger au moins la dernière
  sauvegarde vérifiée.

## Architecture

Respecter `docs/architecture.md`, `scripts/check-crate-levels.sh` et la règle d’autonomie des
crates. `nemo-fs` porte les primitives de parcours/taille et de suppression sûre sans logique de
vault; `nemo-vault` classe ses chemins et expose les signatures; `nemo-store` porte les requêtes
et le registre; `nemo-package` gère les entrées de paquet; `nemo-asr` applique les règles du moteur
ASR; `nemo-ai` ne reçoit pas de connaissance des documents; `nemo-app` compose les cas d’usage;
`nemo-cli` expose les commandes et rend les rapports. `nemo-config` ne porte que des réglages et
`nemo-deps` toutes les installations/purges de ressources.

Les accès distants sont contrôlés dans `nemo-app` au point d’entrée de l’opération, y compris
pour les replis, plutôt que de coupler `nemo-ai` au domaine des documents.

## Audit de chaque étape

Pour chacune des trois features :

1. Inventorier les surfaces d’écriture, lecture, migration, CLI, export et restauration avant
   modification.
2. Définir les invariants et des fixtures isolées; garder les tests e2e sans GUI, HOME/XDG
   temporaires, sans bus D-Bus réel ni trousseau réel.
3. Ajouter des tests de régression et scénarios CLI; ne jamais affaiblir un garde ou un test.
4. Relire les modifications de façon adverse, contrôler les dépendances et sorties déterministes,
   puis lancer `scripts/verify.sh < /dev/null` avec `set -m` et l’environnement sans GUI.
5. Mettre à jour changelog, documentation, fiches d’audit et rapport; fermer les points avant la
   feature suivante.

## Point de branchement (historique)

La reprise effective a créé des branches successives depuis le HEAD audité, conformément à la
décision prise ensuite : `feature/confidential-document-removal`, puis
`feature/reproducibility-cleanup`. Les trois features et leur audit sont terminés. La branche
`feature/reproducibility-cleanup` est la branche source complète pour la PR vers `develop` ; les
anciennes branches intermédiaires ne sont pas nécessaires à l'intégration. Après validation et
fusion dans `develop`, préparer une PR de `develop` vers `main` avec les contrôles de release.
