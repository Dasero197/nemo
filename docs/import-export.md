# Import et export de contenus

`nemo export` et `nemo import` transportent une année, un cours, une séance ou un document
d'un vault Nemo à un autre. Le contenu voyage dans un **package** : un seul fichier
`.nemo-pack`, compressé sans perte, vérifiable, éventuellement chiffré, et indépendant de la
machine.

Ce mécanisme ne remplace pas la sauvegarde. `nemo backup` et `nemo restore` copient le vault
entier, brouillons de transcription non validés compris, pour le restaurer à l'identique. Le package, lui, transporte une partie choisie du
vault et l'intègre à un autre vault qui a déjà son propre contenu, sans jamais rien y
modifier ni y écraser.

Sommaire :

1. [Exporter](#exporter)
2. [Transmettre un package en sécurité](#transmettre-un-package-en-sécurité)
3. [Importer](#importer)
4. [Choisir la destination](#choisir-la-destination)
5. [Comment l'import décide](#comment-limport-décide) : identités, documents, copies,
   fichiers
6. [Conflits et leur résolution](#conflits-et-leur-résolution)
7. [Cycle de vie d'un plan](#cycle-de-vie-dun-plan)
8. [Fiabilité : tout ou rien, reprise après interruption](#fiabilité--tout-ou-rien-reprise-après-interruption)
9. [Sûreté des packages reçus](#sûreté-des-packages-reçus)
10. [Limites et risques connus](#limites-et-risques-connus)
11. [Format](#format)

## Exporter

```bash
nemo export year 2026-2027 --output ~/partages/            # dossier : nom dérivé de l'année
nemo export course anglais --output ./anglais               # devient ./anglais.nemo-pack
nemo export session <SESSION_REF> --output ./seance.nemo-pack
nemo export document <DOCUMENT_REF> --output ./support.nemo-pack
nemo export course anglais --output ./anglais.nemo-pack --encrypt   # chiffré
```

| Portée | Contenu exporté |
| --- | --- |
| `year` | L'année, ses cours et tout leur contenu. |
| `course` | Le cours, ses séances, documents, notions et questions. |
| `session` | La séance, ses documents, ses runs de digest, ses notes et les questions qui s'appuient sur ses documents. |
| `document` | Le document, ses dérivations (extraction, transcription, audio normalisé, révisions) et les questions qui s'appuient dessus. |

`--output` désigne un dossier ou un nom de fichier. L'extension `.nemo-pack` est toujours
appliquée : elle est ajoutée si elle manque, sans rien retirer du nom choisi (`notes.v2` donne
`notes.v2.nemo-pack`). Un dossier existant, ou un chemin terminé par `/`, reçoit un fichier
nommé d'après l'élément exporté (`apprentissage-automatique.nemo-pack`). Le chemin réellement
écrit est affiché à la fin de l'export.

Dans chaque cas, le package contient les fichiers originaux, les dérivations, les traitements
enregistrés, l'index de recherche et l'historique complet des questions : versions, états de
revue et options. Un document retiré du catalogue (`nemo doc remove`) n'est jamais exporté :
son original n'existe plus, et ses liens, preuves et traitements restent avec lui dans le
vault d'origine.

Options :

- `--compression maximum|balanced|fast` : `maximum` par défaut. La compression est toujours
  sans perte. `maximum` (zstd 19, longue fenêtre) donne le plus petit fichier ; c'est le plus
  lent à produire, mais la décompression reste rapide. Les médias déjà compressés (MP3, M4A,
  JPEG, PDF…) sont stockés à part avec un niveau rapide, car les recompresser ne gagnerait
  rien.
- `--force` : remplace un fichier de sortie existant. Sans cette option, Nemo n'écrase jamais
  un fichier.
- `--encrypt` : chiffre le package par phrase secrète. La phrase est demandée deux fois en
  saisie masquée (8 caractères au minimum ; plusieurs mots sont recommandés).
- `--passphrase-stdin` : chiffre avec la phrase secrète lue sur la première ligne de l'entrée
  standard, pour les scripts.
- `--include-sensitive` : inclut explicitement les originaux marqués confidentiels. Sans cette
  option, le package garde leurs données dérivées et inscrit l'original comme retiré.

Le rapport d'export affiche le **code de contrôle** du package (voir plus bas) et indique s'il
est chiffré.

L'export refuse de démarrer si un traitement est en cours ou en attente sur le contenu. Le
fichier est écrit sous un nom temporaire et n'apparaît sous son nom final qu'une fois complet :
une interruption (Ctrl+C) ne laisse aucun fichier partiel.

**Jamais exportés :** identifiants et clés des fournisseurs IA, tentatives et plans de quiz,
signalements de questions, suggestions de notions en attente, itérations de revue en cours,
enregistrements audio en cours de capture, contexte de navigation et journaux.

### Exporter seulement les documents

Pour récupérer ses fichiers (archive personnelle, partage hors Nemo), `--format zip` ou
`--format folder` n'écrivent que les **documents sources**, sous leur nom d'origine, sans
package Nemo :

```bash
nemo export course anglais --format zip --output ~/Documents/      # ~/Documents/Anglais.zip
nemo export year 2026-2027 --format folder --output ~/Cours        # arborescence dans ~/Cours
nemo export session <SESSION_REF> --format zip --output ./seance.zip
```

```text
2026-2027/
  Anglais/
    2026-11-07 - Séance du 2026-11-07/
      support.pdf
      cours.m4a
    Documents du cours/          ← documents liés à aucune séance
      lexique.pdf
```

- Seuls les fichiers originaux sont écrits : ni transcription, ni extraction, ni digest, ni
  métadonnées Nemo. Le résultat ne se réimporte pas avec `nemo import`.
- Les originaux confidentiels sont remplacés par un fichier explicatif `.nemo-retire.txt` ;
  `--include-sensitive` les inclut explicitement.

### Marquer et retirer un original confidentiel

Utilise `nemo ingest add <fichier> --source <type> --sensitive` à l'import ou
`nemo doc mark <document> --sensitive` ensuite; `nemo doc unmark <document>` retire
la marque. Elle suit les copies de même SHA-256.
L'ASR distant d'un audio confidentiel est refusé sauf si tu ajoutes
`--allow-sensitive-remote` à `nemo transcribe`. Pour retirer l'original tout en gardant
les données dérivées, lance `nemo doc withhold <document> --yes`. Un réimport du même
SHA-256 restaure l'original et son état complet.

Les sauvegardes conservent tout par défaut. `nemo backup --exclude-sensitive` omet les
originaux confidentiels et les dérivations audio correspondantes, marque ces originaux
comme retirés dans la base de la sauvegarde et garde les données dérivées de nature différente.
- Un document lié à plusieurs séances figure dans chacune ; deux documents de même nom dans un
  dossier sont départagés (`support (2).pdf`). Les caractères interdits par Windows ou macOS
  (`/ \ : * ? " < > |`) sont remplacés par `_`.
- Les documents archivés (`doc remove`) ne sont pas exportés ; une portée sans document est
  refusée.
- Les empreintes des originaux sont vérifiées avant d'écrire quoi que ce soit, et chaque copie
  est contrôlée (taille complète) avant de prendre son nom final.
- `zip` : `--output` désigne l'archive (`.zip` ajouté s'il manque) ou un dossier existant qui
  la reçoit sous le nom de l'élément exporté. L'archive est écrite sous un nom temporaire puis
  renommée. `folder` : `--output` est le dossier de destination, créé au besoin ; une
  interruption (Ctrl+C) y laisse les fichiers déjà copiés, mais jamais un fichier tronqué
  sous son nom final.
- Rien n'est écrasé sans `--force`, et pour `folder` tout conflit est signalé avant la première
  copie. `--compression`, `--encrypt` et `--passphrase-stdin` ne s'appliquent qu'au format
  `pack`.

## Transmettre un package en sécurité

Deux protections complémentaires, sans clé à partager ni serveur central.

**Le code de contrôle** prouve que le fichier reçu est exactement celui qui a été produit. Il
est calculé à partir de l'empreinte SHA-256 du fichier entier (80 bits, écrits
`XXXX-XXXX-XXXX-XXXX`). L'expéditeur le transmet **par un autre canal que le fichier** : un
message, un appel, de vive voix. Le destinataire le vérifie :

```bash
nemo import verify ./anglais.nemo-pack --expect K3QF-9ZTB-M2XW-7HNA
nemo import ./anglais.nemo-pack --into-year 2026-2027 --expect K3QF-9ZTB-M2XW-7HNA
```

Si le code diffère, Nemo refuse le package avant toute lecture de son contenu. La saisie
tolère les minuscules, les espaces à la place des tirets et les confusions courantes (`O` et
`0`, `I`/`L` et `1`). Sans `--expect`, le code est simplement affiché par `inspect`, `verify`
et `plan`, pour une comparaison à l'œil.

**Le chiffrement** rend le contenu illisible sans la phrase secrète. Le format est
[age](https://age-encryption.org) (phrase secrète, dérivation scrypt) : un package chiffré se
déchiffre aussi avec l'outil `age -d`, indépendamment de Nemo. Le chiffrement est authentifié :
un octet modifié dans le fichier rend le package illisible, il n'est jamais importé à moitié.
La phrase secrète n'est enregistrée nulle part ; perdue, le package est perdu.

À l'import, Nemo détecte un package chiffré et demande la phrase en saisie masquée. En mode non
interactif, `--passphrase-stdin` la lit sur l'entrée standard.

| Menace | Protection |
| --- | --- |
| Fichier abîmé pendant le transfert | Empreintes SHA-256 de chaque contenu, vérifiées avant toute écriture. |
| Fichier remplacé ou modifié en chemin | Code de contrôle vérifié avec `--expect` ; chiffrement authentifié. |
| Lecture du contenu par un tiers | Chiffrement par phrase secrète. |
| Package fabriqué pour piéger le destinataire | Validation stricte du contenu (voir [Sûreté](#sûreté-des-packages-reçus)) ; Nemo n'exécute jamais rien. |

Le code de contrôle ne prouve pas *qui* a produit le package : il prouve que le fichier est
celui que la personne vous a annoncé. Des packages signés par une identité d'expéditeur sont
prévus dans le plan d'évolution.

## Importer

### En une étape

```bash
nemo import ./anglais.nemo-pack --into-year 2026-2027
```

Nemo vérifie le package, calcule le plan d'import, l'affiche et demande confirmation avant de
l'appliquer. Avec `--yes`, la confirmation est implicite ; avec `--json`, `--no-interactive` ou sans terminal en
entrée et en sortie, `--yes` est obligatoire. `--dry-run` s'arrête après le plan : il reste enregistré et peut être appliqué
plus tard avec `nemo import apply`.

### Pas à pas

```bash
nemo import inspect ./anglais.nemo-pack            # contenu et références, sans extraction
nemo import verify ./anglais.nemo-pack             # vérification complète des empreintes
nemo import plan ./anglais.nemo-pack --into-year 2026-2027
nemo import apply <PLAN_REF>                       # confirmation, ou --yes
nemo import list                                   # plans enregistrés et leur état
nemo import abandon <PLAN_REF>                     # libère un plan non appliqué
```

`<PLAN_REF>` est l'identifiant complet du plan ou un préfixe non ambigu. `inspect`, `verify`,
`plan` et l'import en une étape acceptent `--expect <CODE>` et `--passphrase-stdin`.
`apply` n'a plus besoin de la phrase secrète : le package a été vérifié et extrait par `plan`.

### Importer une partie du package

`nemo import inspect` affiche l'arborescence du package : années, cours, séances et documents,
chacun avec sa référence courte et le volume de ses fichiers. Seuls le manifeste et les
enregistrements sont lus : ils sont au début de l'archive, la lecture s'arrête avant les
fichiers.

`--only <RÉF>` (répétable, avec `plan` ou l'import en une étape) n'importe que les éléments
désignés, avec ce qu'ils emportent. La règle est celle de l'export : importer une séance d'un
package d'année donne exactement ce qu'aurait contenu l'export de cette séance (ses
documents, leurs dérivations, ses digests, les notions qui lui sont associées et les questions
qui s'appuient sur ses documents).

```bash
nemo import inspect ./annee.nemo-pack
# Une séance, rangée dans un cours que j'ai déjà :
nemo import ./annee.nemo-pack --only 0190a1b2c3d4e5f6 --into-course statistiques
# Deux cours de l'année, dans mon année existante :
nemo import ./annee.nemo-pack --only 0190aaaa11112222 --only 0190bbbb33334444 --into-year 2026-2027
```

| Sélection | Traitée comme |
| --- | --- |
| Un seul élément | Un package de cet élément : les règles de destination ci-dessous s'appliquent (une séance demande `--into-course`, un cours `--into-year` ou `--into-course`…). |
| Plusieurs éléments d'un même cours | Un package de ce cours réduit à ces éléments : `--into-course` les range dans un cours existant, `--into-year` crée le cours avec eux seuls. |
| Des éléments de cours différents | Un package de l'année réduit à ces éléments et à leurs cours. |

Les liens entre éléments gardés (document d'une séance, preuve d'une question, notion d'un
document…) sont conservés ; les références vers ce qui n'est pas importé sont retirées, comme
à l'export. Toute l'archive reste lue et vérifiée, mais seuls les fichiers des éléments
choisis sont extraits sur le disque. Une référence inconnue est refusée avant toute
extraction. Le plan affiche la sélection (ligne « Sélection »), et `apply` recalcule la même
partie.

### Lire un plan

Le plan décrit tout ce que l'application fera, sans rien avoir modifié :

| Ligne | Sens |
| --- | --- |
| Sélection | Éléments choisis avec `--only` (absente : tout le package). |
| Destination | Où le contenu sera rangé. |
| À créer | Éléments absents du vault, par type. |
| Déjà présent | Éléments que le vault possède déjà : ils restent tels quels. |
| Fichiers | Fichiers nouveaux (et volume à copier), identiques, en conflit. |
| Originaux partagés | Originaux identiques à un fichier local : liés sans copie. |
| Documents déjà présents | Documents reconnus à leur empreinte ; leurs dérivations importées sont rattachées au document local. |
| Rapprochements | Fusions d'année, de cours, de notions, restaurations et copies, en clair. |
| Package | Code de contrôle et chiffrement. |

## Choisir la destination

| Package | Sans option | Options possibles |
| --- | --- | --- |
| Année | Crée l'année (non activée). Refusé si une autre année porte le même libellé. | `--into-year <ANNÉE>` fusionne dans une année existante : les cours de même nom sont fusionnés, les autres ajoutés. |
| Cours | Exige une destination, sauf si ce même cours existe déjà dans le vault (il est alors complété). | `--into-year <ANNÉE>` crée le cours dans cette année ; `--into-course <COURS>` fusionne dans un cours existant. |
| Séance | Exige `--into-course`, sauf si la séance existe déjà dans le vault. | `--into-course <COURS>` |
| Document | Exige `--into-course`, sauf si le document existe déjà dans le vault. | `--into-course <COURS>`, et `--into-session <SÉANCE>` pour le rattacher en plus à une séance du cours. |

Un import qui ajouterait des séances ou des documents à un cours **terminé**, ou qui écrirait
quoi que ce soit dans un cours **archivé**, est refusé avant toute écriture : rouvre le cours
(`nemo course reopen`) ou importe dans un autre.

Une année importée n'est jamais activée automatiquement : `nemo context use <année>` la
sélectionne. Un cours importé dans une année qui contient déjà un cours du même nom est
refusé avec la commande à utiliser (`--into-course`) pour les fusionner.

## Comment l'import décide

### Principe

**Reconstruire ce qui manque, laisser ce qui existe.** L'import ajoute au vault ce qu'il ne
possède pas. Il ne modifie, ne remplace et ne supprime jamais une ligne ni un fichier local.

### Identités

Chaque élément (année, cours, séance, document, traitement, notion, question…) garde
l'identifiant qu'il avait dans le vault d'origine. Réimporter un package ne crée donc rien de
nouveau, et deux vaults qui échangent des packages dans les deux sens convergent sans
doublon.

Un élément déjà présent sous le même identifiant et au même endroit est **conservé tel quel** :
la version locale fait foi, même si celle du package diffère.

Certains éléments sont rapprochés par leur nom plutôt que par leur identifiant :

- une **année** fusionnée par `--into-year` ;
- un **cours** fusionné par `--into-course`, ou, dans une année fusionnée, un cours de même nom
  (slug) ;
- une **notion** de même nom (slug) dans le cours de destination.

Les références vers un élément rapproché (cours d'une séance, notion d'une question…) sont
réécrites vers l'élément local.

### Documents : l'empreinte fait foi

Chaque document original a une empreinte SHA-256 unique. Un même contenu n'est jamais
dupliqué dans un cours. Pour chaque document du package, l'import applique le premier cas qui
correspond :

| Situation dans le vault de destination | Décision |
| --- | --- |
| Le cours de destination contient déjà ce contenu, **sous le même identifiant** | Document conservé. Son original est restauré s'il manque. Les dérivations du package qui manquent sont ajoutées. |
| Le cours de destination contient déjà ce contenu, **sous un autre identifiant** (ajouté de son côté) | **Réancrage** : aucun nouveau document. Les dérivations importées (extractions, transcriptions, révisions, digests, preuves des questions, index) sont rattachées au document local, rangées dans son dossier, et leurs fichiers adaptés pour le citer. Le `metadata.json` local est gardé. |
| Le document existe dans le vault, mais **dans un autre cours** | **Nouveau document** dans le cours de destination, sous une identité dérivée stable. Son original est un **lien physique** vers le fichier local identique (aucune copie, aucun espace disque en plus) ; à défaut (système de fichiers sans liens physiques), une copie. Le document de l'autre cours n'est pas touché. |
| Le contenu est absent | Document créé tel quel. |

Un document **retiré** localement (`nemo doc remove`) et présent dans le package est
**restauré** : il redevient actif et son original est remis en place.

Un document local qui porte le même identifiant, dans le même cours, mais un autre contenu
est une incohérence : l'import est refusé plutôt que de choisir à l'aveugle.

### Dérivations : la plus récente gagne

Si le vault possède déjà une dérivation du même type pour un document (par exemple une
transcription) et que le package en apporte une autre, les deux sont conservées dans
l'historique du document. Comme partout dans Nemo, la plus récente devient la version
courante : une transcription importée plus récente que la transcription locale devient celle
que digest, recherche et questions utilisent. La version locale reste consultable.

### Copies sous identité dérivée

Un élément du package dont l'identifiant existe déjà localement **avec un autre
rattachement** (par exemple un traitement attaché au document d'un autre cours) n'écrase
jamais l'élément local. Il est importé comme une copie, sous une identité dérivée de son
identifiant d'origine et du cours de destination. Cette identité est stable : réimporter le
même package vers le même cours retrouve la copie au lieu d'en créer une autre. Une copie
entraîne celle des éléments qui en dépendent (exécutions d'un traitement copié, par exemple).

Une séance qui existe déjà dans un autre cours n'est pas copiée : l'import est refusé.

### Réécriture des références

Les rapprochements, réancrages et copies changent des identifiants et des chemins. L'import
les réécrit partout où ils apparaissent : dans les lignes importées et dans les fichiers
texte dérivés (JSON, JSONL, Markdown, texte, CSV, TOML, YAML, sous-titres) de 32 Mio au plus.
Quand un fichier change, son empreinte change aussi ; les fichiers qui la citent (une révision
cite sa transcription, un digest sa révision…) sont réécrits à leur tour jusqu'à stabilité.

**Les documents originaux ne sont jamais modifiés.** Seuls les fichiers dérivés le sont, et le
plan indique combien.

### Emplacement des fichiers

Les fichiers sont rangés dans le dossier du cours de destination
(`academic-years/<année>/courses/<cours>/…`), même si le cours d'origine portait un autre nom
ou appartenait à une autre année. Les fichiers d'un document réancré vont dans le dossier du
document local ; ceux d'un document déjà présent restent à l'emplacement local.

## Conflits et leur résolution

Pour chaque fichier, le plan compare le contenu à écrire avec ce qui occupe déjà le chemin :

| Sur le disque | Décision |
| --- | --- |
| Rien | Le fichier est écrit (ou lié). |
| Le même contenu | Rien à faire (« identique »). |
| Un autre contenu, ou un dossier | **Conflit.** |

En cas de conflit, l'application exige `--keep-local` : la version locale reste en place,
intacte, et la version importée est rangée à part dans
`.nemo/imports/<plan>/conflicts/<chemin>` pour comparaison. Sans `--keep-local`,
l'application est refusée et rien n'est modifié.

Les conflits de lignes n'existent pas au sens propre : une ligne déjà présente est gardée
(version locale), et une ligne rattachée autrement devient une copie (voir plus haut). Seuls
deux cas sont refusés parce qu'aucune décision sûre n'existe : un document de même
identifiant mais de contenu différent dans le même cours, et une séance déjà rangée dans un
autre cours.

**Aucun fichier n'est jamais écrasé**, même apparu après le calcul du plan : chaque écriture
échoue si la destination existe. Si le vault a changé depuis le plan, l'application le
détecte avant d'écrire et demande un nouveau plan.

## Cycle de vie d'un plan

| État | Sens |
| --- | --- |
| Planifié | Package vérifié et extrait dans `.nemo/imports/<plan>/staging`, plan enregistré. Rien n'a changé dans le vault. |
| Appliqué | Contenu intégré. L'extraction de travail est supprimée ; le plan reste pour l'historique. |
| Abandonné | Plan libéré par `nemo import abandon` ; son extraction est supprimée. |

- **Plan à jour.** `apply` recalcule le plan et le compare, par empreinte, au plan enregistré :
  lignes à insérer, fichiers et leur décision, restaurations, destination. Si le vault a
  changé entre-temps (un autre import, un document ajouté, un fichier apparu), il refuse et
  demande un nouveau plan.
- **Un import à la fois.** Le calcul, l'application et l'abandon d'un plan prennent un verrou
  du vault (`.nemo/imports/.lock`). Un second import simultané est refusé avec un message
  clair.
- **Provenance.** Chaque import appliqué est enregistré : package, empreinte de l'archive,
  vault source, destination et rapport. `inspect` et `plan` signalent un package déjà importé.

## Fiabilité : tout ou rien, reprise après interruption

L'application se déroule en deux temps :

1. **Fichiers.** Chaque fichier est écrit sous un nom temporaire puis mis en place sans
   jamais remplacer un fichier existant. Il est ensuite inscrit, avec son empreinte, dans le
   journal du plan (`.nemo/imports/<plan>/journal.jsonl`), synchronisé sur disque.
2. **Base.** Toutes les lignes sont insérées dans **une seule transaction SQLite**, avec
   l'enregistrement de l'import. Les contraintes d'intégrité sont vérifiées avant validation ;
   un défaut déjà présent dans le vault ne bloque pas l'import, seul un défaut nouveau le fait.

Si une étape échoue, les fichiers écrits sont retirés et la base reste inchangée.

Après une interruption brutale (coupure, arrêt forcé), le prochain `plan`, `apply` ou
`abandon` reprend d'abord ce qui a été laissé :

- **Import non enregistré en base** : chaque fichier du journal est retiré, **seulement s'il a
  toujours exactement le contenu écrit par l'import**. Un fichier modifié depuis par
  l'utilisateur est conservé. Les copies de conflit sont retirées.
- **Import enregistré en base** (l'interruption est survenue juste après la validation) : les
  fichiers sont conservés et le plan est marqué appliqué.
- **Calcul de plan interrompu** : l'extraction de travail orpheline est supprimée.

Un journal illisible bloque la reprise avec un message qui désigne le fichier, plutôt que
d'être ignoré. Seule une dernière ligne tronquée par l'interruption est tolérée.

## Sûreté des packages reçus

Un package est une donnée non fiable, même venant d'une personne de confiance. **Nemo
n'exécute jamais rien de ce qu'il contient.** Avant toute écriture dans le vault, il vérifie :

**L'archive** (crate `nemo-package`) :

- entrées ordinaires uniquement, chemins prévisibles, pas de lien, pas de chemin absolu ni de
  remontée (`..`), pas de doublon ;
- taille et SHA-256 de chaque entrée, références entre enregistrements ;
- plafonds : manifeste 64 Mio, 256 Mio par jeu d'enregistrements et 384 Mio au total (ils sont
  lus en mémoire), 2 millions d'entrées, 64 Gio par fichier, 512 Gio au total ;
- version du format : une version majeure inconnue ou une fonctionnalité requise inconnue est
  refusée ; une version mineure plus récente reste lisible.

**Le contenu** (plan d'import) :

- la portée : un package de document ne peut pas contenir de cours, ni un package de cours
  une année ; une seule racine ;
- chaque identifiant est bien formé et correspond à son enregistrement ;
- chaque référence pointe vers un élément **du package**, du bon type. Un package ne peut pas
  rattacher ses traitements, questions ou index à un élément local qu'il ne contient pas. Les
  seules exceptions sont les rattachements remplacés par la destination choisie (cours d'un
  document, par exemple) ;
- chaque document porte exactement un original, conforme à sa fiche (chemin, taille,
  empreinte) ;
- chaque fichier vise la zone de l'élément qui le porte : le dossier du document pour un
  document ; digests, notes, opérations IA et dossier de la séance pour une séance. Les
  chemins des traitements restent dans la zone de leur cible. Les noms réservés ou
  invalides sous Windows sont refusés, pour garder des vaults portables ;
- deux contenus différents pour un même chemin sont refusés ;
- **programmes et scripts refusés** : par extension (`.exe`, `.dll`, `.bat`, `.cmd`, `.ps1`,
  `.vbs`, `.lnk`, `.jar`, `.msi`, `.apk`, `.appimage`, `.deb`, `.rpm`, `.dmg`, `.so`,
  `.dylib`…) et par signature binaire (ELF, PE Windows, Mach-O, classe Java), quel que soit le
  nom du fichier ;
- l'espace disque : deux fois la taille décompressée doit être disponible.

Un package refusé ne laisse aucune trace : ni plan, ni extraction.

## Limites et risques connus

- **Fusion de séances.** Une séance ne se fusionne pas dans une séance existante :
  `--into-session` sert seulement à rattacher un document importé.
- **Suggestions en attente.** Les suggestions de notions en attente ne sont pas transportées ;
  seules les notions validées le sont.
- **Liens physiques.** Deux documents qui partagent un original par lien physique partagent le
  même fichier sur le disque. Nemo ne modifie jamais un original ; un outil externe qui le
  modifierait en place changerait les deux.
- **Identité de l'expéditeur.** Le code de contrôle et le chiffrement ne prouvent pas qui a
  produit le package. Les packages signés sont prévus dans le plan d'évolution.
- **Risque accepté : opérations IA citées par un digest.** Le manifeste d'un digest liste les
  opérations IA (`operations/<id>`) qui l'ont produit, et l'export d'une séance les emporte. Un
  package fabriqué pourrait faire citer, par le digest d'une séance importée, des opérations
  d'autres séances du vault destinataire ; un export ultérieur de cette séance les
  embarquerait. Il faudrait pour cela connaître à l'avance les identifiants de ces opérations,
  des UUIDv7 aléatoires propres au vault destinataire, qui ne sortent jamais du vault. Le
  risque est donc jugé négligeable et documenté ici plutôt que bloqué.

## Format

Le package est une archive tar compressée en zstd, éventuellement enveloppée dans un
chiffrement age v1 (phrase secrète, scrypt). Sa première entrée est `manifest.json` (format,
portée, vault source, empreintes). Viennent ensuite `records/<type>.json` (les
enregistrements) et `blobs/sha256/<xx>/<sha256>` (les fichiers, dédupliqués par contenu). Le
format est versionné (`nemo-package` 1.0 pour un package complet, **1.1** lorsqu'il
contient un original retiré) et lu par la crate `nemo-package`, qui ne dépend que des
primitives `nemo-fs` et `nemo-redact`.
