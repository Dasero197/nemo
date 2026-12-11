# Nemo — Cahier de spécification d'implémentation Import / Export / Fusion

**Version :** 1.0  
**Date d'audit du dépôt public :** 5 décembre 2026  
**Dépôt audité :** `https://github.com/Dasero197/nemo` — branche `main`  
**Périmètre :** échanges portables et sélectifs d'années académiques, cours, séances et documents, avec artefacts dérivés, intégrité, import vers un contexte cible et fusion déterministe.

---

## 0. Résumé exécutif

Nemo possède déjà des mécanismes d'importation de fichiers et de sauvegarde/restauration d'un vault complet. Il ne possède pas, dans la CLI publique auditée, de système d'échange sélectif permettant d'exporter une année, un cours, une séance ou un document avec tous ses dérivés, puis de l'importer ou de le fusionner dans un vault déjà existant.

Le chantier ajoute un **format de package Nemo portable**, destiné au partage entre utilisateurs de Nemo.

Le package doit transporter les données pédagogiques et leurs artefacts : originaux, métadonnées, associations pertinentes, extractions, OCR, transcriptions et révisions, digests et revues, questions et versions, topics, notes, manifests et autres dérivations requises pour reconstruire le contexte importé. Il ne doit pas transporter une copie brute de la base SQLite du vault source.

L'importeur doit :

- vérifier intégralement le package avant mutation ;
- présenter un plan et les conflits ;
- choisir un contexte destination ;
- remapper les identifiants et relations ;
- dédupliquer les originaux par SHA-256 ;
- préserver les artefacts historiques divergents ;
- offrir une résolution explicite des conflits de contenu ou de version ;
- appliquer les changements de manière sûre, transactionnelle/idempotente et récupérable après interruption.

Un package document doit être **détaché de ses liens de cours/séance source**. Lors de l'import, l'utilisateur choisit le cours et éventuellement la séance de destination ; Nemo crée alors les nouvelles associations dans ce contexte.

Les commandes d'échange seront centralisées dans `nemo export` et `nemo import`. Elles ne doivent pas être confondues avec `nemo backup`/`nemo restore`, qui restent le mécanisme de snapshot/restauration intégrale du vault, ni avec `nemo build`/`nemo-export`, qui génèrent des documents pédagogiques.

## 1. Audit de l'existant au 5 décembre 2026

### 1.1 Modèle académique

Le dépôt documente les concepts suivants :

- `AcademicYear` : période, libellé, fuseau horaire et activation ;
- `Course` : matière durable appartenant à une année académique ;
- `Session` : occurrence datée d'un cours ;
- `Material` : ressource indépendante des séances avec `source_kind`, `media_kind`, SHA-256, taille et liens many-to-many avec les séances ;
- `Topic` : notion canonique rattachée à un cours, hiérarchie optionnelle, aliases et relations ;
- digest items et preuves ;
- banque de questions avec versions immuables ;
- plans et sessions de quiz, réponses et rapports.

Les références de confort sont des IDs courts ; les clés canoniques sont des UUIDv7. L'import ne doit jamais utiliser un préfixe court comme identité globale.

### 1.2 Import de fichiers existant

La CLI actuelle expose notamment :

- `nemo ingest add` : importe un fichier, détecte ses caractéristiques et calcule sa signature, son SHA-256 et sa taille ;
- `nemo doc add` : alias de `ingest add` ;
- `nemo doc list/show/open/link/unlink/remove` ;
- `doc link` attache une ressource à une ou plusieurs séances du même cours ;
- `doc unlink` retire une relation sans supprimer la ressource ;
- le retrait définitif supprime la ressource, ses dérivés et ses liens.

Ce mécanisme importe un fichier source et l'associe au contexte local. Il ne transfère pas le graphe de traitements, les transcriptions, les digests, les revues et les questions d'un autre utilisateur.

### 1.3 Backup/restore existant

La CLI possède :

- `nemo backup` ;
- `nemo backup list` ;
- `nemo backup verify` ;
- `nemo restore <BACKUP_PATH> --to <DESTINATION> [--dry-run]`.

Le restore valide un snapshot dans un nouveau dossier de destination qui ne doit pas exister. La sauvegarde possède un manifeste, un inventaire et des contrôles SHA-256 ; elle peut exclure les médias, et le restore vérifie également configuration, migrations et index.

**Différence de finalité :** backup/restore protège ou déplace un vault complet. Le nouveau package doit permettre des sélections fines et une intégration dans un vault déjà en cours d'utilisation. Il ne doit pas réutiliser `restore` comme un import sélectif.

### 1.4 Export existant

`nemo build` et `nemo-export` produisent des sorties pédagogiques (Markdown/PDF/Typst, Anki, Obsidian et formats documentés). Ce n'est pas un package de données reconstructible.

La CLI de la branche auditée ne présente pas de commande racine `nemo import` ou `nemo export` pour des packages de ressources académiques. La nouvelle fonctionnalité doit donc être un domaine CLI propre.

### 1.5 Stockage et artefacts

L'architecture du vault documente une organisation par année/cours/séance et des répertoires pour :

- métadonnées de cours, année, séance et ressources ;
- originaux des ressources ;
- extractions ;
- transcriptions et révisions ;
- digests, review snapshots, requêtes et réponses IA ;
- notes et exports.

La base SQLite du vault contient les relations, jobs/runs, topics, digests, preuves, questions et historique. Les index FTS5/embeddings sont reconstructibles ; les historiques et relations métier ne le sont pas et doivent être exportés/reconstruits depuis les enregistrements de données.

### 1.6 Conclusion de l'audit

| Capacité | État actuel | Écart pour le partage |
|---|---|---|
| Importer un fichier local | Existe | Réutiliser pour les nouveaux originaux, sans perdre les dérivés importés |
| SHA-256 des ressources | Existe | Réutiliser pour dédup inter-vault |
| Lier une ressource à une séance | Existe | Recréer les relations à l'import |
| Backup/restore complet | Existe | Ne répond pas aux imports sélectifs/fusions |
| Export PDF/MD/Anki/Obsidian | Existe | Ne préserve pas le graphe complet de travail |
| Package portable académique | Non démontré | À créer |
| Export par année/cours/séance/document | Non démontré | À créer |
| Import dans un vault existant | Non démontré | À créer |
| Fusion de cours/années et résolution de conflits | Non démontré | À créer |
| Déduplication des artefacts dérivés | Partielle selon les pipelines | À formaliser pour import/export |

## 2. Objectifs

### 2.1 Objectifs obligatoires

- Exporter une année académique entière.
- Exporter un cours avec tous ses éléments dépendants.
- Exporter une séance avec toutes ses ressources et traitements nécessaires.
- Exporter un document seul, détaché de son cours/séance source, avec tous ses artefacts dérivés pertinents.
- Importer ces packages dans un vault existant ou un contexte ciblé.
- Recréer les liens d'appartenance au contexte destination.
- Dédoublonner les originaux par SHA-256.
- Préserver les transcriptions, extractions, digests, revues, topics et questions présents dans le package.
- Fusionner un cours dans un cours existant, et permettre le même principe pour une année lorsque le plan d'import le prévoit.
- Résoudre les conflits entre contenus locaux et importés sans écraser silencieusement les travaux.
- Rendre l'opération inspectable et testable avant mutation (`dry-run`/plan).

### 2.2 Hors périmètre de la première version

- Synchronisation bidirectionnelle automatique/continue entre vaults.
- Réplication réseau temps réel.
- Résolution automatique de toutes les divergences sémantiques.
- Fusion de deux bases SQLite entières.
- Import d'exécutables, plugins ou scripts arbitraires à partir d'un package.
- Transfert des secrets provider, tokens API, clés privées, keyring ou paramètres d'authentification.
- Transfert par défaut des tentatives de quiz individuelles, réponses, scores et statistiques personnelles des apprenants.
- Chiffrement end-to-end intégré obligatoire ; l'archive est un conteneur portable et peut contenir des documents sensibles. Le chiffrement pourra être ajouté comme option dédiée après la première version.

## 3. Principes d'architecture

1. **Le package est un format d'échange, pas une sauvegarde SQLite.**
2. **Le contenu source est content-addressed** par SHA-256 ; les identifiants locaux sont remappés à l'import.
3. **Les artefacts dérivés restent des objets versionnés**, liés à l'original et à leur configuration de traitement.
4. **Les relations sont exportées explicitement** et recréées via un mapping local.
5. **L'import est prévalidé** avant l'écriture définitive.
6. **Aucun conflit substantiel n'est résolu en silence.**
7. **Les packages sont idempotents** : réimporter le même package dans le même contexte ne duplique pas tout.
8. **Les fonctions métier passent par `nemo-app` et les ports `nemo-core`.** Le CLI se limite au parsing, aperçu, interaction et rendu.
9. **`nemo-vault` porte les écritures sûres, chemins, copies et hash.** `nemo-store` porte transactions SQLite et repositories.
10. **Les sauvegardes restent séparées** : `nemo backup/restore` n'est pas remplacé.

## 4. Commandes CLI proposées

Les opérations sont centralisées au premier niveau :

```bash
nemo export year <YEAR_REF> --output ./2026-2027.nemo-pack
nemo export course <COURSE_REF> --output ./anglais.nemo-pack
nemo export session <SESSION_REF> --output ./session-anglais.nemo-pack
nemo export document <DOCUMENT_REF> --output ./support.nemo-pack

nemo import inspect ./anglais.nemo-pack
nemo import verify ./anglais.nemo-pack
nemo import plan ./anglais.nemo-pack --into-year <YEAR_REF>
nemo import plan ./session.nemo-pack --into-course <COURSE_REF>
nemo import plan ./document.nemo-pack --into-course <COURSE_REF> --into-session <SESSION_REF>
nemo import apply <PLAN_REF> --yes
```

Variantes ergonomiques :

- `nemo import <PACKAGE> --dry-run ...` peut être un alias d'inspection + plan ;
- `--mode create|merge` explicite l'intention ;
- `--into-year`, `--into-course`, `--into-session` guident l'attachement au contexte local ;
- une importation de document exige un cours cible, avec session facultative ;
- une importation de session exige un cours cible si le package ne contient pas une année/cours à recréer ;
- une importation de cours peut créer un cours dans une année cible ou fusionner dans un cours explicitement sélectionné ;
- une importation d'année peut créer une année ou fusionner dans une année explicitement sélectionnée.

L'interface exacte Clap doit suivre le style des commandes actuelles, des options globales `--vault`, `--json`, `--quiet`, `--no-interactive`, `--yes` et du renderer unique.

## 5. Scopes et fermeture de dépendances du package

Chaque export sélectionne une portée (scope) et calcule la fermeture des dépendances à inclure.

### 5.1 Export `year`

Inclure :

- métadonnées de l'année ;
- cours de cette année ;
- séances de chaque cours ;
- ressources/materials et leurs liens dans le périmètre ;
- topics et relations appartenant aux cours ;
- digests, revues, questions et versions associées ;
- transcriptions, révisions, extractions et dérivations ;
- notes et artefacts pédagogiques pertinents ;
- manifests et provenance des runs.

### 5.2 Export `course`

Inclure :

- métadonnées du cours ;
- topics, alias, hiérarchie, relations, associations ;
- sessions du cours ;
- toutes les ressources appartenant au périmètre du cours ou liées à ses sessions ;
- chaque original une seule fois ;
- dérivations de chaque ressource ;
- digests et review snapshots des sessions ;
- questions, versions, options, topics et preuves ;
- notes et artifacts de cours ;
- toutes relations internes au cours.

L'année source peut être conservée comme contexte d'origine informatif ; elle ne doit pas empêcher le cours d'être importé dans une autre année cible.

### 5.3 Export `session`

Inclure :

- métadonnées de séance ;
- association au cours source comme contexte informatif uniquement ;
- documents/ressources liés à la séance ;
- original unique de chaque ressource ;
- toutes les dérivations pertinentes : extractions, OCR, transcriptions et révisions, digests/runs/reviews, questions dont les preuves concernent la séance/les ressources ;
- topics référencés par les artefacts, comme snapshots de dépendance ou associations à remapper.

Une ressource partagée avec plusieurs séances est incluse une seule fois. Seules les relations avec la séance exportée sont actives dans le package ; les autres liens hors périmètre ne sont pas recréés à l'import.

### 5.4 Export `document`

Inclure :

- ressource/material et métadonnées essentielles ;
- original binaire ;
- SHA-256, taille, format/média, source_kind ;
- extractions, OCR, chunks et artefacts de dérivation valides ;
- transcriptions et révisions si c'est une ressource audio/vidéo supportée ;
- digests/éléments ou questions qui ont explicitement cette ressource en preuve, si la portée et le modèle permettent de les transporter comme dérivés du document ;
- provenance et configurations de traitement.

**Détachement :** ne pas inclure les relations actives source `course_id`/`session_id` comme des relations à recréer. Le package peut contenir un bloc `origin_context` informatif (année/cours/séance d'origine) mais l'importeur ne doit jamais l'utiliser comme destination par défaut sans demande explicite.

### 5.5 Ressources de fermeture et références externes

Tout objet inclus doit avoir ses dépendances nécessaires :

- un digest inclut le paquet préparé, ses références de source, ses requêtes/réponses et son manifeste si le choix d'export inclut les digests ;
- une question inclut sa version et ses options ; ses preuves doivent référencer les ressources présentes ;
- une relation de topic est incluse uniquement si ses deux extrémités sont dans le package ; sinon elle est omise ou exportée comme référence externe non résolue ;
- aucune référence de package ne doit pointer implicitement vers un chemin absolu du vault source.

## 6. Format de package portable

### 6.1 Extension et compression

Format recommandé : archive TAR compressée Zstandard, extension `.nemo-pack` (contenu logique `tar + zstd`). Le format permet un flux, une compression élevée, des chemins relatifs explicites et une bonne portabilité Windows/Linux/macOS.

Profil initial proposé : Zstandard niveau 15 ; proposer éventuellement `--compression balanced|maximum` sans changer le format. Les fichiers déjà compressés (PDF, PNG, JPEG, MP3, MP4, ZIP) ne seront pas recompressés à forte intensité si cela réduit le débit sans gain utile.

### 6.2 Structure de l'archive

```text
<package>.nemo-pack
├── manifest.json
├── metadata/
│   ├── academic-years.json
│   ├── courses.json
│   ├── sessions.json
│   ├── materials.json
│   ├── topics.json
│   ├── questions.json
│   └── relationships.json
├── records/
│   ├── digest-runs/...
│   ├── question-versions/...
│   ├── transcript-runs/...
│   ├── extraction-runs/...
│   ├── processing-runs/...
│   ├── review-snapshots/...
│   └── notes/...
├── artifacts/
│   ├── digests/...
│   ├── transcripts/...
│   ├── extractions/...
│   ├── ocr/...
│   ├── derivatives/...
│   └── ai-operations/...
└── blobs/
    └── sha256/<first-two-hex>/<full-sha256>
```

L'arborescence est une proposition ; le manifest est l'autorité. Un objet peut être référencé plusieurs fois mais son blob source est stocké une seule fois.

### 6.3 Manifest

Le manifest doit inclure au minimum :

- `format_name = "nemo-package"` ;
- `format_version` (major/minor) ;
- `package_id` UUID ;
- `package_scope` (`academic_year`, `course`, `session`, `document`) ;
- `created_at` UTC ;
- `created_by_nemo_version` ;
- `source_vault_id` ;
- les identifiants d'origine des entités ;
- `minimum_nemo_version` si nécessaire ;
- liste des entités et références package-locales ;
- inventaire des fichiers avec chemin relatif, taille, SHA-256, rôle et éventuel média ;
- inventaire de dépendances/artifacts ;
- indicateurs d'inclusion/exclusion (médias, quiz attempts, credentials etc.) ;
- signature du manifeste ou bloc de provenance si signé.

Le manifest ne doit contenir aucun secret d'authentification ni chemin absolu du système source.

### 6.4 Versionnement du format

- Une rupture de compatibilité dans le package format augmente le major.
- Les champs additionnels compatibles augmentent le minor.
- L'importeur rejette un major futur inconnu.
- Il peut ignorer les champs optionnels d'un minor futur, mais doit refuser les fonctionnalités obligatoires inconnues.
- Le package conserve la version Nemo d'origine, mais une version Nemo plus récente peut importer un ancien format si elle possède un lecteur compatible.

### 6.5 Pas de base SQLite dans le package

Ne jamais inclure la base `.nemo/state.sqlite3` en tant que source de vérité d'import. Exporter des records canoniques structurés et les artefacts associés. L'import reconstruit les entités via les ports/services applicatifs et les repositories, avec IDs locaux/remappés, migrations courantes et validation des relations.

Raison : deux bases indépendantes ont leurs propres séquences d'identifiants, contraintes, index, migrations et états transactionnels. Copier/merger des pages SQLite ne serait pas un import sélectif sûr.

## 7. Identifiants et remapping

### 7.1 Identité d'origine

Chaque entité exportée doit avoir une identité portable :

```text
(source_vault_id, entity_type, source_entity_id)
```

Chaque record possède un `package_entity_id` stable dans le package. Lors de l'import, Nemo crée ou résout un ID local et conserve une table de correspondance.

### 7.2 Identifiants locaux

- les nouvelles entités reçoivent des UUIDv7 locaux ;
- les IDs de source ne sont jamais utilisés directement comme clés locales sans vérification ;
- les references internes du package sont remappées vers les IDs locaux ;
- aucun préfixe court n'est utilisé comme clé d'identité.

### 7.3 Idempotence

Persister l'identité d'import, par exemple :

- `imported_packages(package_id, package_sha256, source_vault_id, scope, imported_at, target_scope_id, state)` ;
- `import_entity_map(package_id, package_entity_id, entity_type, local_entity_id)` ;
- `import_artifact_map(package_id, package_artifact_id, local_artifact_id)`.

Réimporter le même package dans le même contexte doit détecter l'import précédent et être un no-op ou proposer une mise à jour/fusion contrôlée, jamais créer des doublons par défaut.

## 8. Déduplication des originaux et artefacts

### 8.1 Originaux

Le SHA-256 est calculé ou revérifié sur les octets réels. Pour le même SHA :

- ne pas recopier l'original ;
- réutiliser la ressource locale si elle est compatible avec la destination ;
- préserver les noms alternatifs/provenances dans les métadonnées si nécessaire ;
- ajouter les relations de destination selon le plan.

Un nom de fichier identique avec un SHA différent n'est jamais un doublon.

### 8.2 Artefacts dérivés

Le SHA-256 du fichier dérivé ne suffit pas à déterminer s'il remplace un autre résultat. Définir une empreinte logique de run fondée sur :

- SHA-256 de la source ;
- type de pipeline ;
- engine et version ;
- modèle et révision ;
- options ;
- version du prompt et schéma ;
- profil/paramètres de traitement ;
- éventuellement source revision parent.

Règles :

- même fingerprint logique + même hash d'artefact : déduplication exacte ;
- même source mais pipeline/options/modèle différents : conserver comme runs distincts ;
- même source et résultats divergents : conserver les deux historiques et demander quelle version doit être considérée comme résultat courant/approuvé si le workflow possède un pointeur actif ;
- ne jamais écraser une révision approuvée par une version importée sans résolution explicite.

### 8.3 Digests et questions

Un digest différent sur la même source peut refléter un autre modèle, prompt, brief ou une autre revue. Conserver les deux runs. Une question identique peut être associée à des preuves supplémentaires ; une question différente doit rester une version distincte.

## 9. Import de document détaché

C'est une exigence essentielle.

### Export

- inclure le document et ses artefacts dérivés ;
- retirer les associations actives vers le cours et la séance source ;
- conserver seulement un contexte d'origine informatif facultatif ;
- s'assurer qu'aucun chemin dans le manifest n'utilise le dossier de cours source.

### Import

- demander le cours de destination ;
- demander éventuellement la séance de destination ;
- créer ou réutiliser la ressource dans ce cours ;
- attacher à la séance choisie si fournie ;
- remapper toutes les preuves transcript/digest/question vers le nouvel ID local de la ressource ;
- conserver les timestamps, pages, revisions et fichiers bruts ;
- ne pas créer le cours source ni rattacher au cours d'origine.

La ressource importée doit apparaître comme si elle avait été ingérée dans le cours destination, avec ses traitements déjà disponibles.

## 10. Import de séance et cours

### 10.1 Import de séance

- le package contient une séance et les ressources liées dans son périmètre ;
- l'utilisateur choisit un cours cible ou importe le cours parent si le package contient un scope plus large ;
- créer une nouvelle séance dans le cours cible par défaut ;
- conserver date, titre, résumé, notes, relations internes et historique des traitements ;
- les ressources partagées à l'origine sont importées une fois et attachées uniquement aux séances dans le package.

### 10.2 Import de cours

Modes :

- `create` : créer le cours dans l'année cible ou importer sa structure de cours ;
- `merge` : fusionner explicitement dans un cours existant choisi par l'utilisateur.

Une correspondance automatique uniquement par nom/slug est insuffisante. Le destination `course_id` doit être explicite en mode merge. Le nom normalisé peut aider à suggérer un candidat mais ne doit pas décider silencieusement.

Le merge conserve le cours cible comme identité locale et importe ses nouveaux objets et relations. Les relations importées sont remappées au cours cible.

### 10.3 Import d'année académique

Modes :

- création d'une nouvelle année ;
- fusion dans une année explicitement sélectionnée.

Lors d'un merge d'année, chaque cours source doit être :

- associé à un cours destination existant explicitement choisi ; ou
- créé comme nouveau cours dans l'année destination.

Ne pas fusionner deux cours simplement parce qu'ils ont le même nom.

## 11. Fusion et résolution des conflits

### 11.1 Étapes obligatoires

1. Inspecter le manifest et la portée.
2. Vérifier archive, tailles, SHA, chemins et version.
3. Résoudre le scope destination.
4. Construire les correspondances entités/relations.
5. Détecter les originaux identiques.
6. Détecter les artefacts dérivés identiques ou divergents.
7. Détecter les conflits de topics, questions, sessions et métadonnées.
8. Produire un plan de fusion lisible et révisable.
9. Demander la confirmation groupée.
10. Appliquer les opérations dans un staging puis valider DB/fichiers.
11. Refaire les index/projections nécessaires et produire le rapport final.

### 11.2 Conflits de ressource SHA-identique

Si la source originale du package et la source locale ont le même SHA-256 : c'est le même contenu binaire. Nemo ne doit pas créer un second original.

Pour les divergences de métadonnées (nom, description, origine, labels), conserver les métadonnées locales comme canon, ajouter la provenance importée/alias, ou proposer un choix si une donnée est réellement incompatible.

### 11.3 Conflits de dérivations

Pour une même ressource :

- transcription existante vs transcription importée ;
- révision corrigée vs révision corrigée ;
- extraction PDF/OCR différente ;
- digest existant vs digest importé ;
- question versions identiques ou différentes.

Choix proposés :

- garder la version locale comme active ;
- sélectionner la version importée comme active ;
- conserver les deux et laisser l'utilisateur choisir plus tard ;
- ignorer l'artefact importé lorsque la preuve le rend redondant.

Ne jamais supprimer une version historique. Si un pointeur actif doit changer, l'action doit être explicite et enregistrée dans l'historique.

### 11.4 Topics

Les topics sont manuels/déterministes et limités à un cours. Les collisions nom/slug/alias ne doivent pas être résolues silencieusement.

Options :

- mapper un topic importé à un topic local existant ;
- créer un nouveau topic si aucun conflit ;
- fusionner explicitement si l'utilisateur le décide via la logique transactionnelle de topics existante ;
- laisser l'association non résolue si l'utilisateur reporte.

Les relations orientées et l'arborescence sont recréées uniquement lorsque leurs extrémités ont été mappées sans cycle et dans le même cours.

### 11.5 Questions

- questions et versions exactes : associer/reconnaître si le fingerprint sémantique le permet ;
- options et réponses différentes : nouvelle version, sans écraser ;
- ne pas fusionner les questions seulement parce qu'elles partagent un même texte court ;
- conserver preuves/import provenance et état de revue.

### 11.6 Sessions

La correspondance d'une séance ne doit pas être déduite uniquement d'une date/titre identique. Par défaut, créer une nouvelle séance. Une fusion dans une séance existante est permise uniquement après sélection explicite et aperçu des relations/artefacts à ajouter.

## 12. Dry-run, plan et interaction utilisateur

L'import doit être prévisible. `nemo import plan` génère un rapport comprenant :

- scope package et destination ;
- nombre d'années/cours/sessions/documents ;
- taille compressée et taille décompressée ;
- nombre de blobs uniques ;
- nombre d'artefacts par famille ;
- originaux déjà présents (SHA identique) ;
- nouveaux originaux ;
- dérivations identiques ;
- dérivations divergentes ;
- collisions de topics/questions/sessions ;
- relations à créer, à remapper, à ignorer ;
- exclusions de données personnelles ;
- espace disque estimé ;
- choix restant à effectuer.

Le plan est versionné et lié au SHA-256 du package et à l'état du vault cible utilisé pour le calcul. Si le package ou les entités cibles changent avant `apply`, le plan doit être invalidé ou recalculé.

En mode `--no-interactive`, les conflits doivent être fournis via des options/fichier de décisions ; sinon l'application refuse de choisir arbitrairement.

## 13. Sécurité du format et de l'import

Le package est une entrée non fiable, même s'il vient d'un camarade.

### 13.1 Validation de l'archive

- refuser chemins absolus, `..`, séparateurs ambigus et chemins hors root ;
- refuser liens symboliques, hardlinks, devices, sockets et entrées non régulières ;
- refuser chemins en doublon après normalisation Unicode/casse lorsque la plateforme cible pourrait les confondre ;
- limiter nombre d'entrées, taille d'un fichier, taille totale décompressée, ratio de compression, profondeur et taille du manifest ;
- vérifier SHA-256 et taille de chaque blob/artifact ;
- refuser les entrées non listées dans le manifest, sauf extension explicitement autorisée ;
- valider JSON strict et versions de schémas ;
- valider toutes les références avant écriture ;
- ne jamais exécuter un contenu extrait.

### 13.2 Secrets et données privées

Ne pas exporter :

- credentials provider, clés API, keyring, tokens ;
- variables d'environnement ;
- chemins absolus ou secrets de transport ;
- historiques individuels de quiz/réponses/scores par défaut ;
- journaux techniques susceptibles de contenir secrets ou données privées.

Exporter les métadonnées de provider/model nécessaires à la provenance en les nettoyant (id, nom, modèle, version/protocole), sans credential ni secret d'endpoint.

### 13.3 Confidentialité

Un package peut contenir cours, voix, transcriptions, PDFs et notes. La CLI doit l'indiquer avant export, utiliser permissions restrictives pour le fichier temporaire et afficher la destination. Le chiffrement par mot de passe est un candidat futur, non requis pour le premier incrément.

## 14. Transactions et reprise d'une importation

L'import touche le filesystem et SQLite ; l'opération ne peut pas être atomique par une seule transaction système.

Stratégie recommandée :

1. Décompression dans un staging privé du vault, sans toucher aux destinations finales.
2. Validation complète des hashes, JSON et références.
3. Écriture des blobs nouveaux dans un stockage staging/content-addressed.
4. Création d'un journal d'import persistant (package hash, plan hash, phase, actions) sous `.nemo/imports/`.
5. Validation finale des cibles et locks nécessaires.
6. Promotion atomique des fichiers vers les emplacements finaux quand possible.
7. Transaction SQLite : créations/remappings/relations/runs/import maps.
8. Rebuild ou mise à jour des index FTS5/search et projections dérivées.
9. Marquer le package importé et le job réussi.
10. Nettoyer le staging non référencé.

En cas d'échec :

- la base ne doit jamais référencer un fichier incomplet ;
- les fichiers nouvellement copiés non référencés peuvent être nettoyés ;
- les fichiers existants ne sont jamais supprimés par rollback ;
- l'opération doit pouvoir reprendre ou être annulée ;
- le plan de fusion reste consultable.

Les opérations doivent être idempotentes : un crash entre la copie d'un blob et l'insertion DB ne doit pas rendre impossible une reprise.

## 15. Persistance et provenance de l'import

Ajouter des structures de persistance adaptées (noms indicatifs, à aligner sur les repositories réels) :

- `import_jobs` : package, scope, target, status, progress, errors, created/finished ;
- `imported_packages` : package ID, archive SHA, source vault ID, target scope, import date, package format version ;
- `import_entity_map` : mapping package entity -> local entity ;
- `import_artifact_map` : mapping package artifact -> local artifact ;
- `import_conflicts` : type, source/local IDs, decision, resolution status ;
- éventuel `import_provenance`/`entity_origins` pour garder la source d'une donnée importée.

Chaque artefact importé conserve un lien d'origine (package ID, source vault ID, entity ID, artifact ID) sans dépendre du chemin du vault d'origine.

Il faut prévoir les migrations incrémentales SQLite et tests d'intégrité des clés étrangères.

## 16. Organisation des crates

### `nemo-domain`

- types de scope export/import ;
- modèles métier d'échange uniquement si indépendants du storage/CLI ;
- règles d'invariants sur relations.

### `nemo-core`

- ports/services de package repository/import-export ;
- contrats typés `ExportRequest`, `ExportResult`, `ImportInspection`, `ImportPlan`, `ImportDecision`, `ImportOutcome` ;
- erreurs stables et événements de progression.

### `nemo-app`

- orchestration des sélections, fermeture des dépendances, plan, conflits, décisions, apply et reprise ;
- réutilisation des cas d'usage académiques, documents, digest, question, topics ;
- ne pas placer la logique métier dans CLI.

### `nemo-store`

- transactions, records de plan/import, mappings et conflits ;
- récupération d'IDs locaux et relations ;
- intégrité référentielle.

### `nemo-vault`

- safe path, package reader/writer, staging, hash, copies atomiques, vérifications d'entrées, permissions ;
- ne pas extraire les fichiers sans validation de sécurité.

### `nemo-cli`

- commandes `export` / `import`, aperçu, interactions de résolution et sortie via le renderer existant ;
- `--json`, `--quiet`, `--yes`, `--no-interactive`.

### `nemo-export`

Le crate actuel rend des supports pédagogiques. Ne pas le détourner pour la sérialisation de packages si cela mélange les responsabilités. Un crate `nemo-package` ou des modules dédiés dans `nemo-vault`/`nemo-app` peuvent être évalués en phase 0. La décision doit suivre la séparation actuelle entre domaine d'échange et rendu pédagogique.

## 17. Plan de travail par phases

### Phase I0 — Audit du workspace local et inventaire complet

- confirmer schéma SQLite et migrations actuelles ;
- inventorier l'arborescence du vault réel ;
- inventorier tous les artefacts et chemins de dérivation ;
- tracer les relations année/cours/session/material/topic/question/digest ;
- examiner les APIs backup/restore et vault files ;
- identifier les artefacts non reconstituables ;
- créer fixtures de vault avec données mixtes.

**Sortie :** inventory graph et liste exacte des objets à exporter/importer.

### Phase I1 — Schéma et format du package

- définir `manifest.json`, format version, inventaire SHA ;
- choisir tar+zstd et politique compression ;
- définir records entity snapshots et IDs package-local ;
- définir blobs content-addressed ;
- tests de sérialisation et compatibilité.

**Sortie :** format v1 documenté et fixtures de référence.

### Phase I2 — Export par scopes

- exporter document détaché ;
- exporter session ;
- exporter course ;
- exporter academic year ;
- calculer fermeture de dépendances ;
- copier blobs une fois et conserver dérivés ;
- manifest complet et checksums ;
- export atomique et rapport.

**Sortie :** quatre types de package vérifiables.

### Phase I3 — Inspect/verify et sécurité d'archive

- manifest reader strict ;
- path traversal/symlink/device rejection ;
- size/ratio limits ;
- SHA/size validation ;
- compatibility version ;
- rapport d'inspection ;
- aucune mutation du vault.

**Sortie :** import inspection sûre sans extraction finale.

### Phase I4 — Import create (nouveau contexte)

- mapping IDs ;
- import d'année/cours/séance ;
- import document détaché vers course/session cible ;
- réhydrater records/artefacts ;
- recréer relations ;
- indexes/search ;
- staging/transactions/rollback.

**Sortie :** import d'un package complet dans un nouveau contexte local.

### Phase I5 — Déduplication et idempotence

- SHA-256 des originaux ;
- déduplication des blobs ;
- fingerprints d'artefacts dérivés ;
- import maps ;
- même package réimporté sans duplication ;
- même document SHA dans différents packages.

**Sortie :** import répétable et sans duplication des originaux.

### Phase I6 — Merge cours et année

- sélectionner cours/année de destination ;
- mapper sessions/documents/topics/questions ;
- identifier les conflits ;
- appliquer choix local/importé/les deux ;
- préserver historiques ;
- topics et relations transactionnels ;
- merge idempotent.

**Sortie :** fusion contrôlée de cours/années.

### Phase I7 — Import session et document dans contexte existant

- créer session dans cours cible ;
- intégrer document dans cours cible, et session facultative ;
- détacher relations source ;
- mapping preuves transcript/digest/questions ;
- tests ressources partagées.

**Sortie :** partage d'un document ou d'une séance déjà traitée.

### Phase I8 — CLI et ergonomie de conflits

- commandes définitives ;
- dry-run/plan/apply ;
- sélection de destination ;
- choix de conflits groupés ;
- rapport final et statut JSON ;
- suggestions commandes en mode non interactif.

**Sortie :** workflow utilisable par les étudiants sans toucher manuellement au vault.

### Phase I9 — CI, migration, documentation et release

- tests Linux/Windows/macOS ;
- archives volumineuses et corruption ;
- interruption/reprise ;
- migrations SQLite ;
- performances compression ;
- docs et examples ;
- compatibilité ascendante format ;
- tests de round-trip et de fusion.

**Sortie :** format package v1 publiable.

## 18. Tests détaillés

### Export

- année vide ; année avec plusieurs cours ; cours avec sessions/documents ; séance avec plusieurs ressources ; ressource liée à plusieurs sessions ; document détaché ; audio avec transcriptions/révisions ; PDF avec plusieurs extractions/OCR ; digest Map-Reduce avec checkpoints ; questions et versions ; topics avec hiérarchie/relations ; notes.

### Round-trip

Pour chaque scope : export -> verify -> import vers vault vierge -> comparer structure, hashes des originaux et artefacts, relations et counts. Les IDs locaux peuvent changer ; les mappings et les identités d'origine doivent permettre la comparaison.

### Détachement document

- package ne contient aucune relation active source course/session ;
- import dans cours cible ;
- relation cible uniquement ;
- preuves gardent les timestamps/pages et pointent vers ressource destination ;
- aucun cours source créé.

### Déduplication

- original SHA identique ;
- nom différent mais bytes identiques ;
- nom identique mais bytes différents ;
- deux dérivations identiques ;
- même original, modèles différents ;
- transcript corrigé local et importé divergents ;
- digest local et importé divergents ;
- question version différente.

### Fusion

- cours existant explicitement sélectionné ;
- année existante ;
- duplicate exact ;
- collision topic alias/slug ;
- cycles parent/relations invalides ;
- relation vers un ID hors package ;
- question ou session homonyme ;
- choix de résolution et historique.

### Sécurité

- `../` et chemins absolus ;
- symlinks/hardlinks ;
- entrée non régulière ;
- manifest trop gros ;
- nombre d'entrées excessif ;
- ratio de compression anormal ;
- SHA faux ;
- fichiers manquants ou supplémentaires ;
- JSON invalide ;
- version major inconnue ;
- interruption en extraction/staging/commit ;
- package malveillant ne doit jamais exécuter du code.

### Cross-platform

- noms Unicode ;
- chemins longs ;
- sensibilité casse ;
- séparateurs Windows ;
- zstd decompress sur Linux/Windows/macOS ;
- permissions et atomic rename ;
- fichiers médias volumineux en streaming.

## 19. Critères d'acceptation

1. Les quatre scopes exportent un package complet avec manifest et SHA-256.
2. Les originaux sont stockés une seule fois dans l'archive.
3. Un document exporté est détaché de son cours/séance source.
4. Un import document peut le rattacher à un cours et une séance de destination.
5. Un import séance/cours/année reconstruit les relations internes et les artifacts.
6. Les transcriptions, extractions, digests, revues, questions, topics et notes inclus dans le périmètre arrivent prêts à être consultés sans relancer les modèles.
7. Les secrets provider et les tentatives de quiz personnelles sont exclus par défaut.
8. Les SHA-256 sont re-vérifiés à l'import.
9. Un import identique dans le même contexte est idempotent.
10. La fusion demande les décisions pour les conflits substantiels ; elle ne choisit pas silencieusement local/importé.
11. Les artefacts divergents restent historisés.
12. Une interruption ne laisse pas de DB pointant vers des fichiers incomplets.
13. Les migrations et tests multiplateformes passent.
14. `nemo backup/restore` continue à fonctionner et reste indépendant.
15. `nemo build` et les exports pédagogiques existants ne changent pas de sens.

## 20. Risques et arbitrages recommandés

- **Volume :** les audios/vidéos dominent la taille ; fournir un aperçu de taille et un niveau Zstd configurable.
- **Compression :** ne pas compresser intensivement des fichiers déjà compressés ; stream par fichier et hash pendant copie.
- **DB/filesystem :** transaction distribuée impossible ; utiliser staging + journal + opérations idempotentes.
- **IDs :** remappage systématique, ne jamais copier les clés locales brutes.
- **Dérivations :** ne pas confondre same source avec same processing result ; conserver les versions différentes.
- **Topics :** ils appartiennent à un cours ; résoudre avant création des relations, ne pas rattacher un topic au mauvais cours.
- **Question bank :** préserver les versions et états, éviter de mélanger drafts générés et questions sources.
- **Privacy :** inclure voix, documents et notes peut révéler des données personnelles ; avertir avant partage et exclure credentials.
- **Backup vs package :** ne pas fusionner les deux fonctions ; l'une restaure un vault, l'autre échange des sous-ensembles.
- **Format évolutif :** format de package versionné, migrations de records et capacités optionnelles.

## 20 bis. Audit I0 du dépôt local et décisions d'implémentation (11 décembre 2026)

L'audit du dépôt local corrige plusieurs hypothèses des sections précédentes. Ces décisions priment sur elles.

### Constats de l'audit

- **Les dérivés vivent dans des fichiers, pas en base.** Les tables `digest_items`, `evidence_refs`, `transcript_segments` et `extracted_blocks` existent, mais aucun code ne les écrit. Transcriptions, révisions, extractions, digests, revues, questions sources et enrichissements sont des fichiers JSON du vault. En base, un traitement n'est qu'une ligne `processing_jobs` et ses `processing_runs`, dont `input_manifest_path` et `output_path` sont des chemins relatifs.
- **Ces fichiers se référencent entre eux par chemin et par SHA-256.** Par exemple, `transcript.json` contient `source.original_path` et `source.original_sha256`. Une révision contient `source_transcript_path` et `source_transcript_sha256`. Un digest enregistre `packet_sha256` et `digest_sha256`. Les chargeurs vérifient ces valeurs.
- **Un chemin stocké ne dépend pas des noms actuels.** `materials.stored_path` fait autorité. Renommer une année ou un cours ne déplace aucun fichier, et rien ne recalcule l'emplacement d'un fichier existant à partir des noms.
- **L'identité du vault existe** : `vault_id` (UUIDv7) dans `nemo-vault.toml`. Elle sert de `source_vault_id`.
- **Une sauvegarde ignore tout `.nemo/` sauf la base**, donc les runs de digest et les paquets préparés. Hors périmètre ici, mais à corriger dans `nemo backup`.

### Décision 1 : import qui préserve les identités (corrige §7.2 et §8.2)

Remapper les UUID obligerait à réécrire le contenu des artefacts, puis à recalculer en cascade les SHA-256 qu'ils se citent mutuellement. Le moindre oubli casserait la lecture d'un digest ou d'une révision. À la place :

- **les UUIDv7 d'origine sont conservés.** Ils sont uniques au monde. L'import vérifie chaque identifiant contre le vault cible, conformément à §7.2 (« jamais sans vérification »).
  - Si l'identifiant est absent, l'entité est créée.
  - S'il est présent et désigne la même entité (même type, même rattachement), l'import est idempotent : l'entité est complétée sans doublon.
  - S'il est présent avec un rattachement incompatible, par exemple une ressource d'un autre cours, l'import refuse avec un message explicite.
- **les fichiers gardent leur chemin relatif d'origine.** Seules les relations de rattachement sont remappées vers le contexte cible : `course_id` d'une ressource ou d'une séance, `academic_year_id` d'un cours. C'est le comportement d'un renommage, que Nemo tolère déjà. Aucun artefact n'est réécrit, donc tous les SHA-256 restent valides.
- **un fichier déjà présent avec le même SHA-256 est ignoré.** Un fichier présent avec un contenu différent n'est jamais écrasé : la version locale reste active, la version importée est conservée sous `.nemo/imports/<import>/conflicts/`, et le plan l'annonce.

Limite assumée en V1 : un document ne peut pas être importé une seconde fois dans un autre cours du vault d'où il vient (identifiant déjà pris par un autre cours). La CLI l'explique.

### Décision 2 : crates (précise §16)

- `nemo-package` (nouvelle crate primitive, sans dépendance Nemo) : format, manifeste, enregistrements génériques, écriture tar+zstd et lecture sûre (§6 et §13.1).
- `nemo-core` : port `ExchangeRepository` de lecture et d'écriture de lignes portables.
- `nemo-store` : son implémentation. Les colonnes viennent de `PRAGMA table_info`, la transaction est unique et les triggers de questions sont respectés.
- `nemo-app::service::exchange` : fermeture des dépendances, plan, conflits, application et reprise.
- `nemo-cli` : commandes `nemo export` et `nemo import`.

### Décision 3 : format (précise §6)

- **Une seule arborescence de contenus**, `blobs/sha256/<2>/<64>`, au lieu de `artifacts/` et `blobs/` séparés. Tout fichier, original ou dérivé, est stocké une seule fois. L'enregistrement qui le porte indique son rôle et son chemin relatif.
- **Les données structurées sont des enregistrements** `records/<type>.json`, et non `metadata/*.json`. Un enregistrement contient les colonnes de la ligne, ses références vers d'autres enregistrements et ses fichiers.
- **Les chemins de l'archive sont totalement prévisibles.** Toute autre entrée est refusée, ce qui exclut par construction les traversées, les liens et les ambiguïtés Unicode ou de casse.
- **Compression maximale par défaut**, à la demande de l'utilisateur : Zstandard niveau 19, correspondances longues sur une fenêtre de 128 Mio, multi-cœurs. Les contenus de même nature sont regroupés. Les médias déjà compressés vont dans une dernière trame de niveau 3. Les profils `balanced` (niveau 12) et `fast` (niveau 3) restent disponibles sans changer le format.

### Décision 4 : contenu exporté (précise §5)

Sont exportés :

- les lignes des années, cours, séances, ressources et liens séance↔ressource ;
- les jobs et runs de traitement des ressources et séances du périmètre ;
- les topics, leurs relations (seulement si les deux extrémités sont dans le package) et leurs associations ;
- les questions, leurs versions et options, leurs topics et leurs preuves (seulement si la ressource prouvée est dans le package) ;
- les documents de recherche (`search_documents`) des cibles exportées ; l'index FTS5 est reconstruit par ses triggers ;
- pour chaque ressource, tout son répertoire : original, `metadata.json`, extractions, audio normalisé, transcriptions et révisions ;
- pour chaque séance : ses paquets préparés, ses runs de digest (revues, questions sources, enrichissement), ses notes et les opérations `nemo-ai` citées par ses digests.

Sont exclus par défaut :

- tentatives, plans et réponses de quiz ;
- signalements de questions ;
- suggestions de topics en attente et runs d'assistance ;
- itérations de revue en cours ;
- contexte actif et sélections récentes ;
- journaux, verrous, fichiers `*.partial` et captures ;
- tout identifiant fournisseur.

Une année importée n'est jamais activée automatiquement.

### Décision 5 : plan et application (précise §12 et §14)

- `import plan` vérifie et extrait le package dans `.nemo/imports/<plan>/staging`. Il calcule les actions : créations, entités déjà présentes, fichiers identiques, conflits. Il enregistre `plan.json`, lié au SHA-256 du package et à une empreinte des actions.
- `import apply` recalcule les actions. Si elles diffèrent de celles du plan (vault modifié entre-temps), il refuse et demande un nouveau plan. Il copie ensuite les nouveaux fichiers de façon atomique, en les inscrivant dans un journal, puis insère toutes les lignes dans **une seule transaction SQLite**. Si la transaction échoue, les fichiers créés par cet import sont retirés.
- La provenance est conservée dans deux tables (migration 0013) : `imported_packages` et `import_entity_origins`. Réimporter le même package dans le même contexte ne crée rien.
- Raccourci : `nemo import <package>` (`--dry-run` pour s'arrêter au plan).

### Statut de livraison (11 décembre 2026)

Livré : I0 à I6 dans le périmètre des décisions 1 à 5 :

- crate `nemo-package` : format, écriture, lecture vérifiée, extraction ;
- port `ExchangeRepository` dans `nemo-core` et son implémentation `nemo-store` (migration 0013) ;
- service `nemo-app::service::exchange` (export, plan, apply, inspect, list, abandon) ;
- commandes `nemo export` et `nemo import` ;
- guide utilisateur `docs/import-export.md`.

Tests :

- `nemo-package` : aller-retour pour chaque profil, packages forgés ou corrompus, limites, versions ;
- `nemo-package` : chiffrement (phrase secrète exigée, mauvaise phrase, altération détectée), codes de contrôle ;
- `nemo-app` : aller-retour d'une année avec réimport idempotent, fusion d'année homonyme, conflits et `--keep-local`, document et séance vers un autre cours, abandon, plan rendu obsolète, réancrage d'un même contenu sous un autre identifiant (dérivations rattachées et réécrites), nouveau document dans un autre cours avec original lié, restauration d'un document retiré, sept packages forgés refusés pour la bonne raison, package chiffré avec code de contrôle, reprise après interruption (non validé, validé, plan orphelin), fichier apparu après le plan jamais écrasé ;
- `nemo-cli` : parsing (dont `--encrypt`, `--passphrase-stdin`, `--expect`) et e2e binaire (export d'un cours, `verify`, `--dry-run`, `apply --yes`, `list`, export chiffré, `inspect --expect`).

Audit de bout en bout (11 décembre 2026) : quatorze défauts relevés et corrigés — références vers des éléments locaux hors package, documents sans original, chemins de traitement non contrôlés, reprise après crash qui pouvait retirer les fichiers d'un import validé, journal non protégé contre la concurrence, copies de conflit non journalisées, document archivé réutilisé comme source, empreinte de plan incomplète, portée non contrôlée, consommation mémoire non bornée, zones de fichiers trop larges, dérivations non rattachées après fusion, contrôle d'intégrité global, entretien des plans (abandon, journal corrompu, extraction orpheline, verrou). Le seul risque accepté est documenté dans le guide (opérations IA citées par un digest).

Écarts assumés par rapport aux sections 4 à 18 :

- **Pas d'option `--mode create|merge`.** L'intention se déduit des options `--into-*` : une destination existante de même portée signifie une fusion, sinon une création.
- **Pas de fusion de séances.** `--into-session` ne concerne que l'import d'un document. Une séance s'importe dans un cours ; si elle y est déjà (même identifiant), l'import la complète.
- **Documents reconnus à leur empreinte.** Même contenu dans le cours cible sous un autre identifiant : réancrage des dérivations sur le document local. Document rangé dans un autre cours : nouveau document sous identité dérivée stable, original partagé par lien physique. Document retiré : restauré. Tout élément déjà rattaché ailleurs : copie sous identité dérivée (décisions du 11 décembre 2026).
- **Fichiers rangés dans le cours cible.** Les chemins sont réécrits vers le dossier du cours de destination ; les originaux ne sont jamais modifiés, seuls les fichiers texte dérivés le sont.
- **Chiffrement et code de contrôle.** Phrase secrète facultative (format age) et code de contrôle de 80 bits vérifiable par `--expect`. Les packages signés par une identité d'expéditeur restent à faire (plan d'évolution).
- **Suggestions en attente exclues.** Les suggestions de notions non validées ne sont pas transportées.
- **Doublons de preuves.** Les preuves de question qui ont `NULL` dans leur clé composite peuvent exister en double dans SQLite ; elles sont exportées une seule fois.
- **Sauvegarde sans `.nemo/imports`.** Une sauvegarde (`nemo backup`) ignore les extractions de travail et les plans d'import, comme le reste de `.nemo/` hors base de données.

## 21. Références de dépôt auditées

- Architecture : `docs/architecture.md` — https://github.com/Dasero197/nemo/blob/main/docs/architecture.md
- CLI reference — https://github.com/Dasero197/nemo/blob/main/docs/cli-reference.md
- Model/DB specification : `docs/specification/nemo-specification-implementation-v1.0.md` — https://github.com/Dasero197/nemo/blob/main/docs/specification/nemo-specification-implementation-v1.0.md
- README : https://github.com/Dasero197/nemo/blob/main/README.md
- Topics : `docs/topics.md` — https://github.com/Dasero197/nemo/blob/main/docs/topics.md
- Review iterations : `docs/review-iterations.md` — https://github.com/Dasero197/nemo/blob/main/docs/review-iterations.md

---

**Instruction d'implémentation :** commencer par I0 et auditer le workspace local. Réutiliser `nemo-vault`, repositories `nemo-store`, orchestration `nemo-app` et renderer `nemo-cli`. Ne pas faire de copie directe ou de fusion brute de la base SQLite. Tous les changements de schéma doivent être incrémentaux, testés et récupérables.
