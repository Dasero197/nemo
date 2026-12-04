# Transcription ASR locale

Nemo expose une interface de transcription commune à deux moteurs. Le moteur,
le modèle logique et le profil technique sont trois préférences distinctes. Le
workflow applicatif conserve le même parcours de prévalidation, normalisation,
transcription, persistance et révision, quel que soit le backend sélectionné.

## Disponibilité réelle

L'architecture et les commandes de configuration sont intégrées, mais la
qualification de distribution ASR n'est pas encore terminée :

- **faster-whisper est le moteur par défaut** des configurations livrées. Le
  worker `nemo-faster-whisper-worker` est détecté et validé par Nemo, mais le
  catalogue `nemo-deps` le classe actuellement comme `UserProvided`. Aucune
  release officielle du bundle n'est déclarée dans ce dépôt ; une installation
  propre ne peut donc pas installer automatiquement le worker. Son chemin peut
  être indiqué par `NEMO_FASTER_WHISPER_WORKER_BIN`.
- **whisper.cpp reste sélectionnable** comme moteur secondaire. Son exécutable
  est géré par le catalogue de dépendances et peut être installé ou compilé
  selon la plateforme et les prérequis disponibles.
- **Le téléchargement des modèles par Nemo est désactivé** tant que chaque
  manifeste ne contient pas une révision immuable, la taille qualifiée et une
  empreinte SHA-256 exhaustive couvrant tous les fichiers de l'artefact. La
  commande `model download` refuse le transfert sans effectuer de requête réseau.
- `model verify` valide uniquement la structure locale requise. Ce contrôle ne
  certifie ni l'origine, ni la provenance, ni l'intégrité cryptographique.

Une installation fraîche n'est donc pas encore un parcours ASR complètement
automatisé de bout en bout. La qualification du bundle worker et des manifestes
de modèles est une condition de publication ; Nemo ne simule pas leur présence.

## Diagnostic de départ

```bash
nemo config asr show
nemo config asr engine show
nemo config asr model list
nemo config asr transcribe-set list
nemo doctor
nemo deps list
```

`nemo doctor` est en lecture seule : il diagnostique le moteur, les exécutables
et la présence structurelle du modèle configuré. Il n'installe ni moteur ni
modèle. `nemo deps list` affiche les sources et méthodes de résolution connues.

## Sélectionner le moteur

```bash
nemo config asr engine show
nemo config asr engine set faster-whisper
# Ou, pour une machine contrainte en mémoire :
nemo config asr engine set whisper.cpp
nemo doctor
nemo deps list
```

Le changement valide la compatibilité du Transcribe Set par défaut, mais ne
procède ni à l'installation du worker ni au téléchargement du modèle. Pour
faster-whisper, la résolution du programme suit cet ordre :

1. `NEMO_FASTER_WHISPER_WORKER_BIN`, lorsqu'il est défini explicitement ;
2. le runtime privé Nemo, sous `runtime/asr/faster-whisper/current` dans le
   répertoire de données applicatives ;
3. le worker voisin du binaire Nemo (packaging portable) ;
4. le worker utilisateur dans `~/.local/bin` (ou `%USERPROFILE%\.local\bin` sous Windows) ;
5. le nom du programme dans le `PATH`.

Sous Linux, le runtime privé est placé sous
`${XDG_DATA_HOME:-$HOME/.local/share}/nemo/runtime/asr/faster-whisper/current`.
Sur macOS et Windows, sa racine suit le répertoire de données natif fourni par
`nemo-config::user_data_directory()`. Le launcher Unix est placé dans `bin/`,
le launcher Windows à la racine de `current/`. Ce chemin constitue le contrat
d'installation privée ; il ne signifie pas qu'une release officielle du bundle
est déjà disponible.

Pour développer contre un checkout worker indépendant, utilise
`scripts/start-from-source.sh --worker-source <repo-worker> --setup-worker --`
(ou son équivalent PowerShell). Pour relier un worker source à une installation
Nemo locale, `scripts/install-from-source.sh --worker-source <repo-worker>
--setup-worker` installe un petit launcher dans `~/.local/bin`. Le runtime
privé conserve la priorité sur ce launcher utilisateur. Le worker reste un
processus CLI enfant ; il n'ouvre aucun port et ne démarre aucun serveur.

Le worker doit répondre à `--version` et `--capabilities --json` avec un
manifeste compatible avec le protocole attendu. Ne contourne pas ces contrôles
en renommant un autre programme.

Pour whisper.cpp, `NEMO_WHISPER_CLI_BIN` peut désigner un exécutable
`whisper-cli` fourni par l'utilisateur. Sans override, Nemo utilise la résolution
du catalogue, les binaires voisins de l'installation et les emplacements
utilisateurs déclarés.

## Catalogue logique des modèles

Les IDs logiques reconnus sont `tiny`, `base`, `small`, `medium`, `large-v3` et
`large-v3-turbo`.

| ID logique | Artefact faster-whisper | Artefact whisper.cpp |
|---|---|---|
| `tiny` | Répertoire CTranslate2 | Fichier GGML |
| `base` | Répertoire CTranslate2 | Fichier GGML |
| `small` | Répertoire CTranslate2 | Fichier GGML |
| `medium` | Répertoire CTranslate2 | Fichier GGML |
| `large-v3` | Répertoire CTranslate2 | Fichier GGML |
| `large-v3-turbo` | Répertoire CTranslate2 | Fichier GGML |

Les formats ne sont pas interchangeables : faster-whisper charge un répertoire
CTranslate2 multi-fichiers ; whisper.cpp charge un fichier GGML. Le chemin
physique est résolu en fonction du moteur et de l'ID logique.

```bash
nemo config asr model list
nemo config asr model show small
nemo config asr model show small --engine whisper.cpp
nemo config asr model verify small
nemo config asr model set-default small
```

`set-default` sélectionne un ID logique ; il ne garantit pas que l'artefact est
installé. Le préflight de transcription valide l'exécutable, le modèle local,
le Transcribe Set, les options et les empreintes avant toute normalisation audio
coûteuse.

La commande suivante est actuellement volontairement bloquée :

```bash
nemo config asr model download small
```

Ne remplace pas cette protection par un téléchargement depuis une branche, un
alias mutable ou une URL sans checksum exhaustif. `verify` confirme uniquement
la structure des fichiers requis ; son résultat ne signifie pas que SHA-256 a
été vérifié par rapport à un manifeste qualifié.

La suppression passe par `model remove`, demande une confirmation et utilise un
verrou exclusif. Elle échoue si une transcription utilise déjà l'artefact.

## Transcribe Sets

Un Transcribe Set contient les paramètres techniques communs et les options
propres à chaque moteur. Les profils intégrés, dont `standard`, sont en lecture
seule. Clone un profil intégré pour créer une variante utilisateur :

```bash
nemo config asr transcribe-set list
nemo config asr transcribe-set show standard
nemo config asr transcribe-set clone standard low-memory
nemo config asr transcribe-set validate low-memory
nemo config asr transcribe-set set-default low-memory
nemo config asr transcribe-set export low-memory low-memory.toml
nemo config asr transcribe-set import low-memory.toml
```

Le champ `threads` a une source unique dans le Transcribe Set. Les options
spécifiques à faster-whisper et whisper.cpp résident dans leurs sections
respectives. Le set ne contient ni le moteur global, ni le modèle par défaut,
ni la langue, le prompt ou le lexique pédagogique du cours.

- Les profils personnalisés sont stockés dans `transcribe-sets/` du répertoire
  de configuration utilisateur, hors du vault.
- `clone` crée un nouvel identifiant sans modifier le profil source.
- `import` refuse d'écraser un profil existant ; `export` écrit un nouveau fichier.
- `validate` vérifie le schéma et les capacités du moteur ; `set-default` refuse
  un set incompatible avec le moteur sélectionné.

## Résolution et workflow

La langue effective suit cette priorité : option explicite d'exécution, profil
du cours, puis préférence globale `asr.language`. Le prompt et le lexique sont
résolus depuis le profil pédagogique du cours et les apports explicites de
l'exécution selon les règles de combinaison existantes. Ils ne sont pas copiés
dans le Transcribe Set.

Le workflow applicatif :

1. Résout les préférences globales, le moteur et l'ID de modèle.
2. Charge et valide le Transcribe Set pour le moteur sélectionné.
3. Prévalide le worker/exécutable, le modèle local et les options effectives.
4. Crée la dérivation audio normalisée seulement après le succès du préflight.
5. Exécute le moteur dans un job/run ASR distinct.
6. Valide et persiste le résultat complet, en conservant le JSON brut.
7. Autorise consultation, récupération et corrections humaines sous forme de révisions immuables.

Chaque run conserve un snapshot des préférences résolues, du moteur, de la
version détectée, du modèle, du Transcribe Set, des paramètres et des empreintes.
Les révisions humaines ne modifient ni l'audio original ni le JSON brut du moteur.

```bash
# Exécution : l'administration du catalogue reste sous `config asr`.
nemo transcribe <référence-ressource>
nemo transcript show <référence-ressource>
nemo transcript edit <référence-ressource>
```

## Plateformes et qualification restante

Les quatre cibles de release Nemo sont Linux x86-64, Windows x86-64, macOS Intel
x86-64 et macOS Apple Silicon ARM64. Les workflows Nemo compilent et testent le
workspace sur ces runners ; cela ne prouve pas que le worker Python externe
fonctionne sur ces quatre systèmes.

Le dépôt du worker est séparé et n'est pas inclus dans cette archive de sources.
Sa CI, ses archives runtime autonomes, son SBOM et ses tests d'inférence réels
doivent être qualifiés dans ce dépôt avant d'annoncer faster-whisper comme
installation clé en main. Une campagne réelle doit également utiliser les
artefacts de modèles qualifiés sur chaque plateforme et parcourir transcription,
corrections et traitements aval (digest, quiz, export).

## Références

- [Dépendances et limites d'installation](./dependencies.md)
- [Qualité et résilience des transcriptions](./transcription-quality-pipeline.md)
- [Révisions de transcription](./transcription-revisions.md)
- [Validation de bout en bout](./e2e-validation.md)
- [Benchmarks ASR de référence](./asr-benchmarks.md)
