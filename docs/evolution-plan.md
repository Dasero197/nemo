# Plan d'évolution de Nemo (après la 0.5.0)

Document d'idées, pas d'engagement. Chaque piste devra recevoir sa propre spécification
avant d'être implémentée. Rédigé le 2026-12-12, complété les 2026-12-13 et 2026-12-15;
position de release actualisée le 2026-12-25.

## Position actuelle

La 0.5.2 est la dernière release publiée. Les trois chantiers acceptés après l'audit —
`nemo storage`, le retrait des originaux confidentiels et la traçabilité/nettoyage — sont
implémentés et vérifiés localement sur `feature/reproducibility-cleanup`. Ils doivent encore
passer par les PR vers `develop`, puis `main`, et par la CI GitHub avant la préparation de la
prochaine release. Voir [le plan des fonctionnalités après l'audit](./plan-fonctionnalites-post-audit.md)
et [le chemin de release](./developer-guide.md#branches-et-chemin-vers-une-release).

Les anciennes listes des sections 5 et 6 consignent des pistes relevées en décembre; elles ne
constituent pas à elles seules le périmètre de la prochaine release. Il faut les revalider après
l'intégration et avant de figer les notes de release.

La mascotte ASCII animée, destinée à remplacer certains spinners et à précéder quelques
commandes, reste une idée différée. Les sources graphiques et vidéo devront être converties en
images terminal compatibles et évaluées séparément; ce travail n'entre pas dans la clôture de
l'audit ni dans les trois chantiers déjà implémentés.

## 1. Usage étudiant : ce qui manque aujourd'hui

Par ordre de valeur estimée pour un usage personnel quotidien.

### 1.1 Échéances et examens
- Entités datées rattachées à un cours : examen, partiel, devoir à rendre, exposé, TP noté.
- `nemo today` et une vue « semaine » montrent ce qui arrive.
- Périmètre d'un examen : séances et notions concernées.
- Plan de révision calculé à rebours depuis la date de l'examen.

### 1.2 Répétition espacée et maîtrise par notion
- Aujourd'hui, le quiz évite seulement de reposer une question avant un intervalle minimal.
- Planification par question (date de prochaine révision selon les réponses passées).
- Commande « à réviser aujourd'hui », tous cours confondus.
- Niveau de maîtrise par notion : notions jamais interrogées, notions faibles, quiz ciblé
  sur les faiblesses ; couverture d'un cours avant un examen.

### 1.3 Interroger ses propres cours
- « Explique-moi X d'après mes cours » : réponse construite sur les extraits indexés et
  les digests approuvés, avec citations (séance, document, page ou horodatage).
- Passe par `nemo-ai` comme les autres opérations ; aucune réponse sans source.

### 1.4 Notes et moyennes (gestion académique)
- Évaluations avec note, barème, coefficient, date ; cours avec crédits et coefficient.
- Regroupements (UE, semestre) et règles de calcul configurables : pondération, note
  éliminatoire, compensation, rattrapage. Les règles varient selon l'école : elles se
  déclarent, elles ne se codent pas en dur.
- Moyennes en cours d'année, simulation (« quelle note me faut-il pour valider ? »),
  alertes sur les cours en difficulté.
- Croisement avec la maîtrise par notion : relier une mauvaise note aux notions faibles.

### 1.5 Emploi du temps
- Import d'un calendrier ICS : création des séances à l'avance.
- Séances passées sans ressource ni digest : ce qui reste à rattraper.

### 1.6 Annales et examens blancs
- Import d'anciens sujets, rattachés aux notions.
- Mode examen blanc : durée limitée, pas de correction avant la fin, barème.

### 1.7 Notes personnelles
- Annotations de l'étudiant sur une séance, un élément de digest ou une notion.
- Questions à poser à l'enseignant, liste de choses à faire par cours.
- Les annotations suivent les exports et la recherche.

### 1.8 Divers
- Fiches de révision et formulaires par cours (sélection d'éléments de digest, export PDF).
- Suivi du temps de travail par cours.
- Bibliographie et références d'un cours.

## 2. Version hébergée, multi-utilisateur, interface graphique

Le code est déjà une bibliothèque (`nemo-app`) derrière des adaptateurs. Points à tenir
dès maintenant pour ne pas fermer cette porte :

- **Modèle de cloisonnement : un vault par utilisateur.** Le serveur ouvre le vault de
  l'utilisateur authentifié ; l'authentification reste hors de Nemo. Nemo ne connaît
  qu'un identifiant d'entité.
- **État global du processus à réduire** : cache de configuration process-wide de
  `nemo-config`, répertoires dérivés de `HOME`, registre et quotas de `nemo-ai`. Chacun
  doit pouvoir être fourni par utilisateur.
- **Aucune logique dans la CLI** dont une API ou une GUI aurait besoin : confirmations
  (décision dans l'adaptateur, mais règle unique), vérifications de quarantaine des
  transcripts, écriture des defaults.
- **Identité de l'auteur** sur les entités créées et dans les origines d'import, utile
  aussi pour le partage entre étudiants.
- **Secrets** : clés des fournisseurs par utilisateur, jamais partagées entre vaults.
- **Traitements longs** (transcription, digest) : déjà des jobs repris et annulables ;
  à exposer comme tâches asynchrones avec progression.
- **Synchronisation entre appareils** : l'import/export avec dédoublonnage en est la base.

## 3. Autres axes

### 3.1 Mobile
- Enregistrer un cours ou réviser depuis le téléphone. `nemo-web` sert déjà un quiz et
  reçoit des fichiers : c'est le point de départ.

### 3.2 Travail à plusieurs
- Fusionner les notes de plusieurs étudiants sur un même cours. L'import avec
  dédoublonnage le permet déjà en partie ; il manque l'identité de l'auteur (§2).
- Paquets signés avec une clé personnelle ; partage par lien (long terme).
- Synchronisation continue entre vaults (hors périmètre de l'import/export 0.5).
- Transfert facultatif des tentatives de quiz et des statistiques personnelles.

### 3.3 Schémas, figures et formules
- Aujourd'hui un PDF donne du texte : figures, tableaux et formules manuscrites se
  perdent. Piste : analyse multimodale par `nemo-ai` (nouvelle capacité), avec preuve
  rattachée à la page.
- Compaction des images et des documents non extractibles.

### 3.4 Mesure de la qualité de l'IA
- Jeu de séances de référence pour mesurer si un changement de modèle, de prompt ou de
  mode de compaction améliore ou dégrade les digests et les questions.
- Sert aussi à trancher une question restée ouverte : quel niveau de modèle pour le
  nettoyage et pour la condensation.

### 3.5 Coût
- Budget IA mensuel avec alerte, par profil. Les prix ne s'inventent pas : ils se
  déclarent, comme les quotas.

### 3.6 Cycle de vie du vault
- Archiver une année terminée, alléger le vault, purger les artefacts intermédiaires.

## 4. Suites des chantiers livrés en 0.5

Ce que les spécifications de la 0.5 avaient laissé hors périmètre. Ces spécifications ont
été retirées du dépôt une fois implémentées ; l'historique git les conserve.

- **Recherche** : digests, quiz et questions comme types cherchables ; recherche
  sémantique par embeddings locaux si le besoin apparaît.
- **ASR distant** : API Files pour envoyer au-delà de la limite en ligne ; diarisation ;
  temps réel ; OpenAI quand un modèle durable fournira des horodatages. La limite d'envoi
  en ligne de l'adaptateur Gemini reste à confirmer par un appel réel.
- **Compaction** : dédoublonnage entre extraits différents.
- **Questions ouvertes** : aujourd'hui exclues des quiz, faute de correction fiable.
  Piste : capacité `decision` de `nemo-ai` pour corriger une réponse libre ; pour les
  questions ouvertes importées des sources, proposer une réponse ou les transformer en
  QCM.
- **`nemo-ai`** : capacité d'embeddings ; analyse multimodale (§3.3).
- **Arrêt sûr** : délai maximal d'attente, état de reprise affiché à la relance.
- **Notifications** : page web locale (écartée pour la 0.5) ; retour à la fenêtre au
  clic hors voie OSC.

## 5. Prochaine release : problèmes connus et corrections prévues

Relevés à l'usage le 2026-12-15. Rien n'est encore implémenté ; chaque point recevra sa
conception avant le code.

### 5.1 Digest : échec `cannot_reduce` sur une séance volumineuse

**Problème.** Le Map/Reduce échoue au dernier niveau quand le digest complet dépasse la
sortie maximale du modèle (« le traitement Map/Reduce ne peut pas réduire davantage »).
Cas observé : 12 unités Map, 111 éléments, environ 145 000 caractères de JSON ; les deux
derniers fragments ne tiennent pas ensemble sous le plafond de sortie Gemini (65 536
tokens, 54 705 utilisables avec les marges).

**Cause mesurée.** La Reduce dédoublonne, elle ne résume pas : sur ce run, elle a fusionné
1 élément sur 139 et recopié tous les autres, à 2 % près en taille. Une fusion coûte donc
une sortie proportionnelle au digest entier, pas au nombre de doublons, et le dernier
appel doit réécrire tout le digest. Les citations recopiées mot pour mot représentent
32 % de la sortie Map. Augmenter la fenêtre du modèle repousse la limite sans la
supprimer.

**Contournements actuels.** `--detail-level standard` ou `concise`, `nemo compact`,
découpage de la séance (plages de pages ou plusieurs séances). Voir
[Budgets adaptatifs des digests](./digest-adaptive-budget.md#limite-connue--digest-plus-grand-que-la-sortie-du-modèle).

**Corrections prévues**, dans cet ordre :

1. **Fusion déterministe en dernier recours.** Quand aucun regroupement Reduce ne tient,
   le code fusionne sans appel IA : il concatène les éléments, réunit les extraits dans
   l'ordre du document, renomme les identifiants en collision et fusionne les doublons
   exacts (preuves et notions réunies). La convergence est garantie ; les quasi-doublons
   restent visibles à la relecture.
2. **Avertissement avant le run.** Prévenir quand le digest attendu risque de dépasser la
   sortie maximale du modèle, d'après le volume du paquet, le niveau de détail et les
   rapports sortie/entrée déjà observés pour les modèles de la chaîne de fallback.
   Proposer les contournements ci-dessus.
3. **Calibration sans le raisonnement.** Les tokens de raisonnement Gemini
   (`thoughtsTokenCount`) sont comptés dans la sortie et gonflent le rapport
   sortie/entrée calibré, ce qui rend le regroupement plus pessimiste. Les séparer de la
   sortie utile dans l'estimation.
4. **Digest par plan (mode `plan`)** (piste de fond, à concevoir). L'IA renvoie un plan
   d'opérations sur des éléments identifiés et le code l'applique, au lieu de réécrire le
   contenu. Le mode actuel, où le modèle réécrit les éléments à chaque étape, devient le
   mode `rewrite`. Les deux modes coexistent, choisis par option ou par default, pour
   comparer sur les mêmes séances le coût (tokens, appels), la convergence et la qualité
   à la relecture ; `rewrite` reste le mode par défaut tant que la comparaison n'a pas
   tranché. Développement sur une branche de fonctionnalité dédiée. Ce que le mode `plan`
   change :
   - *Reduce par plan de fusion* : le modèle reçoit une vue compacte des éléments
     (identifiant, type, texte court) et renvoie les groupes à fusionner, les
     contradictions à signaler et le texte des seuls éléments fusionnés. La sortie devient
     proportionnelle aux doublons, et le fan-in peut augmenter.
   - *Preuves par référence* : le modèle désigne un segment source par son identifiant
     au lieu de recopier la citation ; le code insère le texte exact. Environ un tiers de
     sortie Map en moins, et des citations exactes par construction.
   - Limite : le texte réellement rédigé (contenu, présentations) reste généré par le
     modèle. Les identifiants renvoyés sont validés ; une référence inconnue rejette la
     réponse.

### 5.2 `nemo ai` et messages d'échec

- L'échec `cannot_reduce` s'affiche comme un « conflit », suivi d'un `core_error`
  générique : message dédié qui cite les contournements du §5.1.

### 5.3 Quiz et questions

- `nemo quiz --count N` démarre avec moins de N questions, sans prévenir, quand le cours
  n'en a pas assez d'actives. Annoncer le nombre disponible et les brouillons à relire.
- `nemo quiz web` refuse `--count`, `--course`, `--topic`, `--repeat-after-days` et
  `--mode` placés après `web` (seul `--resource` est global). Les rendre
  globaux.
- Après la relecture d'un digest, rien n'indique que les questions restent à générer
  (`nemo questions generate`) puis à relire (`nemo iter start questions`).
- `nemo questions accumulate --session` change le contexte courant : à trancher pour une
  commande de consultation.
- Extraction des questions sources : les questions à trous perdent leur blanc (« A attack
  attempts… ») et gardent leur numéro d'origine (« 33. … »).

## 6. Dette technique reportée

Le découpage de la 0.5 s'est fait en déplacements purs. Ce qui suit a été reporté parce
que cela change la logique, des messages ou la structure. À décider point par point.

### 6.1 Defaults dans `nemo-config` (à concevoir avant de coder)
- Table unique des clés (type, bornes, valeurs permises) à la place des deux validations
  actuelles (`DefaultsRegistry::validate` et `validate_default_value` de la CLI), soit
  environ 35 clés dupliquées.
- Lecture et écriture atomique de `defaults.toml` dans `nemo-config`.
- Deux obstacles : la lecture déclenche une migration de `nemo-asr`, et certaines clés se
  valident contre les profils de `nemo-ai`. `nemo-config` étant une primitive, ces deux
  contrôles doivent rester dans `nemo-app`, branchés sur la table.
- `validate_provider_block` : les blocs `ai` et `llm` n'ont pas les mêmes contrôles.

### 6.2 Primitives partagées
- Lecteurs bornés, écritures atomiques, lancement de processus : les copies existantes
  ne sont pas identiques.
- Chaînes d'état à remplacer par des énumérations.

### 6.3 Par crate
- **nemo-ai** : `resume_call`/`handle_truncation` (les deux branches de troncature
  diffèrent) ; `resolve_operation_id` (la réservation doit vivre tout `execute`) ;
  `ProtocolCodec` ; `COLUMNS`/`event_from_row` de l'usage.
- **nemo-app** :
  - `run_digest_internal` en trois fonctions et `DigestRunManifest` typé ;
  - `collect_pdf/text/audio` (état mutable partagé) ; `scan_session_runs` commun (les
    deux boucles diffèrent) ;
  - écriture et indexation du transcript (3 copies, titres et messages différents) ;
    contrôle d'identité du manifeste de capture (2 versions) ;
  - `compute_plan` en `PlanContext` : seulement si le besoin apparaît, le code actuel
    fonctionne ;
  - `manifest_base` et manifestes d'échec topics/questions (clés différentes).
- **nemo-cli** : codes de sortie des confirmations ; `BuildOutput` et fusion
  `digest plan`/`digest estimate` ; 6 branches de `run_provider_config` au-delà de
  7 arguments (structures de paramètres) ; `update_profile` (validations différentes) ;
  `EffectiveDefaults` typé ; `StatusEntry`/`LogEntry` ; `demo` PDF vers `nemo-export` ;
  `remove_model_artifact_safely` vers `nemo-asr`.
- **nemo-store** : `accept_in_transaction` (les deux séquences diffèrent).
- **nemo-package** : `scan` non découpé (état mutable partagé).
- **nemo-media** : `WriterContext` pour `writer_loop`.

## 7. Organisation git après la 0.5.0

- `main` ne reçoit que les releases ; le travail se fait sur des branches de fonctionnalité
  fusionnées dans `develop`, puis `develop` → `main` à chaque release.
- Fait : la CI se déclenche sur les PR vers `develop` et `main` et sur les pushes
  sur `develop` (voir le [guide développeur](./developer-guide.md#branches-et-chemin-vers-une-release)).
