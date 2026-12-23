# Guide de démarrage — Nemo

Ce guide suit le parcours type d'un étudiant, de l'installation au quiz :

```text
setup → année / cours / séance → import ou enregistrement → transcription
      → digest → revue → notions / questions → quiz → PDF, sauvegarde, export
```

Chaque étape dit ce qu'elle fait et pourquoi. Tu n'as pas besoin de tout
suivre : sans IA ni audio, les étapes 1 à 5, la recherche et les quiz manuels
suffisent déjà.

## Sommaire

0. [Les mots à connaître](#0-les-mots-à-connaître)
1. [Installer et vérifier](#1-installer-et-vérifier)
2. [Configurer Nemo et créer le vault](#2-configurer-nemo-et-créer-le-vault)
3. [Organiser ton contenu](#3-organiser-ton-contenu)
4. [Importer ou enregistrer des sources](#4-importer-ou-enregistrer-des-sources)
5. [Transcrire un audio](#5-transcrire-un-audio)
6. [Générer un digest IA](#6-générer-un-digest-ia)
7. [Relire et adopter le digest](#7-relire-et-adopter-le-digest)
8. [Notions (topics) et questions](#8-notions-topics-et-questions)
9. [Réviser avec un quiz](#9-réviser-avec-un-quiz)
10. [Exporter en PDF](#10-exporter-en-pdf)
11. [Au quotidien : rechercher, sauvegarder, suivre](#11-au-quotidien--rechercher-sauvegarder-suivre)
12. [Fin de semestre : terminer, archiver, exporter](#12-fin-de-semestre--terminer-archiver-exporter)
13. [Quand quelque chose bloque](#13-quand-quelque-chose-bloque)

---

## 0. Les mots à connaître

| Mot | Ce que c'est |
| --- | --- |
| **Vault** | Le dossier où Nemo garde tout : base SQLite, fichiers importés, résultats. |
| **Référence** | Ce qui désigne un objet : nom, titre ou identifiant court (ex. `01a2022fc182da49`) affiché par les commandes. |
| **Contexte courant** | L'année, le cours et la séance sur lesquels les commandes travaillent sans référence. |
| **Default** | Une préférence enregistrée (`nemo config defaults`) : fournisseur IA, OCR, taille des quiz… |
| **Run** | Une exécution d'un traitement (transcription, digest…). Immuable une fois terminé. |
| **Révision** | Une version de ta correction. Les révisions s'ajoutent sans effacer les précédentes. |
| **Digest** | Résumé structuré d'une séance, généré par une IA à partir de ses sources, puis relu par toi. |
| **Provider** | Un profil de fournisseur IA. Plusieurs peuvent coexister. |

---

## 1. Installer et vérifier

Installe Nemo en suivant [Installation](./installation.md), puis ouvre un
**nouveau terminal** :

```bash
nemo --version
nemo doctor                        # ce qui manque, sans rien modifier
nemo deps tools install --needed   # outils requis (FFmpeg, Poppler…), après confirmation
nemo deps tools install --all      # en plus : OCR (Tesseract), PDF (Typst), runtimes locaux
```

`nemo doctor` fonctionne même sans vault et n'installe rien. `nemo deps`
télécharge (outils, modèles ASR, débruiteurs vocaux) et affiche son plan avant
d'agir ; en mode non interactif, confirme avec `--yes`. `nemo config` règle
tout le reste (ASR, audio, PDF, fournisseurs IA, defaults).

| Pour… | Il faut | Comment |
| --- | --- | --- |
| Lire des PDF | Poppler | `nemo deps tools install --needed` |
| PDF scannés | Tesseract (optionnel) | `nemo deps tools install tesseract` |
| Audio | FFmpeg | `nemo deps tools install --needed` |
| Transcrire | un moteur ASR : worker faster-whisper (`nemo deps tools install`), `whisper-cli` ou un service distant | [Guide ASR](./asr.md) |
| Digest, questions IA | un fournisseur IA local ou distant | [Fournisseurs IA](./llm-providers.md) |
| Supports PDF | Typst (optionnel) | `nemo deps tools install typst` |

Détails par système : [Gestion des dépendances](./dependencies.md).

---

## 2. Configurer Nemo et créer le vault

Au premier lancement dans un terminal, Nemo propose son **accueil** : Oui,
Plus tard (la commande demandée s'exécute ; la question revient 24 h plus
tard par défaut ; `nemo config defaults set onboarding.postpone_hours <heures>`
change ce délai)
ou Ne plus demander. L'accueil enchaîne trois commandes que tu peux aussi
lancer seules :

```bash
nemo onboarding          # l'accueil complet : guide, configuration, téléchargements
nemo guide               # le guide, page par page (nemo guide quotidien : une seule page)
nemo setup               # la configuration pas à pas
nemo setup --section ai  # une seule partie : vault, ai, transcription, audio, documents, first-course
```

`nemo setup` passe en revue chaque fonction : le vault et son fuseau, le
fournisseur IA (clé d'API, modèle local, ou création d'une clé Gemini
gratuite), la transcription, le débruiteur, l'OCR et les supports PDF, puis
propose de créer ta première année et ton premier cours. Chaque partie
affiche les commandes qui font la même chose à la main. Rien n'est téléchargé
pendant la configuration : à la fin, Nemo affiche une seule commande à copier
dans ton shell, qui fait tous les téléchargements choisis puis lance
`nemo doctor` ; il peut aussi la lancer tout de suite.

À la question de l'emplacement du vault, `~` et `~/Nemo` sont développés vers
ton dossier personnel et le chemin retenu est affiché. Nemo ne remplace ni les
variables (`$VAR`, `%VAR%`) ni `~nom` : il demande alors le chemin complet.
Un dossier réellement nommé `~` s'écrit `./~`.

Avec `nemo onboarding` seul, Échap met l'accueil en pause (code de sortie 0) ;
Ctrl+C l'interrompt (code 130). Dans les deux cas, `nemo onboarding` (ou la
prochaine commande) le reprend à l'étape quittée.
« Quitter le guide » passe à l'étape suivante. `nemo onboarding --restart`
le recommence. L'accueil n'est jamais proposé hors terminal, avec
`--json`, `--no-interactive` ou `--yes` (la commande part sans rien
enregistrer), dans un environnement `CI`, quand `NEMO_NO_ONBOARDING=1` est
défini, ni pour `setup`, `init`, `onboarding`, `guide`, `doctor`, `discover`,
`upgrade` et `help`. `--quiet` ne change rien : l'accueil reste proposé. Si tu
utilisais Nemo avant l'arrivée de l'accueil, il t'est proposé une fois, comme à
un nouvel utilisateur : chaque étape montre tes réglages actuels et propose de
les garder.

Lancé depuis la proposition du premier lancement (après un « Oui »), l'accueil,
terminé, en pause ou arrêté sur une erreur, est suivi de la page « Ta commande » :
« Lancer maintenant » relance ta commande telle quelle, avec les mêmes arguments, et
rend son code de sortie ; « Pas maintenant » ou Échap quitte avec le code 75, pour
qu'une chaîne de commandes avec `&&` s'arrête là. Les codes de
sortie sont listés dans la [référence CLI](./cli-reference.md#codes-de-sortie).

Si l'état de l'accueil (`onboarding.toml`) est illisible, Nemo le met de côté
dans `onboarding.toml.illisible-<date>`, le dit en une ligne et l'accueil repart
de zéro. Un état écrit par une version plus récente de Nemo n'est pas touché :
mets Nemo à jour, ou `nemo onboarding --restart` le met de côté et recommence.

Tant qu'un accueil tourne, il tient un verrou sur `onboarding.lock` (même dossier). Un
autre terminal, ou une commande que l'accueil enchaîne, ne le reproposent pas, et
`nemo onboarding` y répond que l'accueil est déjà en cours. Le système libère le
verrou à la fin de l'accueil, même si Nemo est tué.

À la main, sans assistant :

```bash
nemo --vault ~/nemo-vault init --timezone Europe/Paris
```

Nemo trouve son vault dans cet ordre : `--vault` ou `NEMO_VAULT`, puis le
default `vault.path` (enregistré par `setup` et `init`), puis le dossier de
données utilisateur. Choisis un disque avec de la place : l'audio pèse vite.

**Deux réglages à ne pas confondre** ([détails](./cli-defaults-and-context.md)) :

- les **defaults** (`nemo config defaults`) choisissent *comment* travailler
  (fournisseur, niveau de détail, OCR…) ;
- le **contexte** (`nemo context`) choisit *sur quoi* travailler (année,
  cours, séance).

`nemo discover` (ou `nemo discover --command digest`) affiche toutes les
commandes et options ; `--json` donne l'arbre complet pour les scripts.

---

## 3. Organiser ton contenu

Un **cours** est une matière ; une **séance** est une occurrence datée de ce
cours. Chaque création devient le contexte courant, pour ne pas répéter les
références.

```bash
nemo year new "2025-2026"
nemo course new "Algorithmes et structures de données"
nemo session new --title "Séance 1 — Introduction aux graphes"   # date du jour
nemo session new --date 2026-11-11 --title "Séance 2 — Parcours"

nemo context show        # où tu en es
nemo today               # la journée
nemo context use <ref>   # passer à un autre cours ou une autre séance
```

**Comment Nemo choisit sa cible.** Une référence explicite gagne toujours, et
elle devient le contexte si la commande réussit. Sans référence, Nemo prend la
séance courante, sinon la seule séance possible ; il l'annonce
(« Contexte … (déduit : seule séance du cours courant) ») et la sélectionne.
S'il y a ambiguïté, il s'arrête et demande une référence.

---

## 4. Importer ou enregistrer des sources

La provenance (`--source`) est obligatoire, car elle guide le digest :
`professor_lecture`, `professor_material`, `exercise`, `lab_report`,
`personal_note`, `external_reference` ou `other`.

```bash
nemo doc add cours-graphes.pdf --source professor_material
nemo doc add poly.pdf --source professor_material --pages 12-30 --pages 45   # seulement ces pages
nemo doc add seance1.m4a --source professor_lecture

nemo ingest record --source professor_lecture   # enregistrer le micro (voir `ingest record devices`)
nemo doc add --upload --source professor_lecture # recevoir un fichier d'un téléphone du réseau local

nemo doc list            # documents de la séance courante
nemo doc list --all      # tout le vault
```

Si le système refuse le microphone à l'application, il fournit des zéros sans
erreur. Nemo le détecte : au bout de quelques secondes d'un silence exact, il
affiche un avertissement qui nomme le réglage à corriger, et le bilan de la
capture le répète. Sous macOS, autorise ton terminal dans Réglages Système,
Confidentialité et sécurité, Microphone. Sous Windows, autorise les
applications de bureau dans Paramètres, Confidentialité et sécurité,
Microphone. Puis relance `nemo ingest record`. En `--json`, `audio.peak_amplitude`
vaut `0` pour une capture muette.

Nemo copie le fichier dans le vault (l'original n'est jamais modifié) et
détecte les doublons par empreinte. Un document appartient à un cours et peut
être lié à plusieurs séances (`nemo doc link <doc> --session <séance>`), chaque
lien avec sa propre portion de pages (`doc link … --pages`).

`--pages` sert quand un même polycopié couvre plusieurs séances : seules ces
pages sont extraites et envoyées au digest. `nemo extract <ref>` affiche le
texte d'un PDF (`--ocr` pour les pages scannées), mais ce n'est pas
obligatoire : `nemo digest prepare` extrait lui-même ce qui manque.

---

## 5. Transcrire un audio

> **Il faut un moteur ASR.** En local : le worker faster-whisper (installé par
> `nemo deps tools install`) ou whisper.cpp, avec un modèle téléchargé par
> `nemo deps asr-models download <modèle>`. Sinon, un service distant
> via `--engine remote`. `nemo config asr show` dit ce qui est prêt. Voir le
> [guide ASR](./asr.md).

```bash
nemo transcribe <ref>                     # moteur par défaut
nemo transcribe <ref> --engine remote     # un autre moteur, pour cette fois seulement
nemo transcript show <ref>
nemo transcript edit <ref>                # corriger dans ton éditeur
nemo transcript validate <ref>            # obligatoire avant le digest
nemo transcript show <ref> --format srt --output cours.srt
```

**Pourquoi valider ?** Le digest n'utilise que des transcriptions validées :
c'est ta garantie qu'aucun contenu non relu n'alimente tes résumés. Fermer
l'éditeur ne valide rien ; `transcript validate` crée une nouvelle révision
immuable.

Retranscrire une ressource déjà transcrite demande `--recompute` (avec
confirmation, ou `--yes`). Le profil de transcription d'un cours (langue,
prompt, lexique) se règle avec `nemo config asr course-profile set`, la
préparation audio (profil, débruitage vocal par défaut) avec `nemo config
audio`. Si un
run a échoué en laissant son résultat brut, `nemo transcript recover <job>` le
récupère sans relancer la transcription. Détails :
[Révisions de transcription](./transcription-revisions.md).

---

## 6. Générer un digest IA

> **Il faut un fournisseur IA.** `nemo setup --section ai` en configure un pas à
> pas ; [Fournisseurs IA, un par un](./ai-provider-guides.md) compare les six types.
> Avec un fournisseur distant, les sources envoyées quittent ta machine ; un
> fournisseur local (Ollama, llama.cpp) l'évite.

```bash
# Ollama : choisis une fenêtre que ta mémoire supporte, la même pour la sortie
nemo config providers add ollama-local --kind ollama --model llama3.2 --default \
  --max-context-tokens 8192 --max-supported-output-tokens 8192

nemo digest prepare      # rassemble les sources de la séance (aucun appel IA)
nemo digest plan         # facultatif : mode et budgets prévus (aucun appel IA)
nemo digest estimate     # facultatif : jetons estimés (aucun appel IA)
nemo digest run
nemo digest run --detail-level concise --instructions "Insiste sur les exemples"
nemo digest run --enrich # ajoute des compléments hors sources, marqués comme tels
```

Le digest est construit **uniquement** à partir des sources de la séance (PDF,
textes, transcriptions validées), sauf si tu demandes `--enrich`.

**Relancer ne coûte rien.** Si les entrées n'ont pas changé, `digest run`
renvoie le run existant sans appel IA ; un run interrompu reprend depuis ses
étapes déjà validées. `--recompute` force un nouveau calcul, `--resume <run>`
reprend un run précis et `--abandon` abandonne les runs incomplets.

```bash
nemo digest runs list            # runs à reprendre ou à vérifier
nemo digest runs show <run>      # étapes, budget, usage
nemo runs diff <run>             # comparaison avec le run précédent
nemo ai usage --days 30 --by model
```

Mécanismes détaillés : [Moteur IA](./nemo-ai-engine.md) et
[Budgets adaptatifs](./digest-adaptive-budget.md).

---

## 7. Relire et adopter le digest

Un digest généré est « à relire » : rien n'est considéré comme fiable avant ta
validation.

```bash
nemo iter start digest --run <run>    # revue élément par élément, confirmée par lot

nemo review <run> approve <item>      # ou à la main
nemo review <run> reject <item> --reason "hors sujet"
nemo review <run> edit <item> --content "Contenu corrigé"
nemo review <run> adopt               # les éléments approuvés deviennent des notes
```

Seuls les éléments approuvés servent ensuite aux questions et aux notes. Voir
[Revue interactive](./review-iterations.md).

---

## 8. Notions (topics) et questions

Les **topics** sont les notions du cours ; les questions s'y rattachent, ce qui
permet ensuite des quiz par notion.

```bash
nemo topics suggest                   # propositions IA, rien n'est appliqué
nemo iter start topics                # accepter ou rejeter
nemo questions generate --run <run>   # brouillons depuis le digest approuvé
nemo iter start questions             # seules les questions approuvées vont en quiz
```

`questions generate` exige au moins un topic accepté. Comme le digest, il
renvoie le résultat existant si rien n'a changé (`--recompute` pour forcer).
Détails : [Topics](./topics.md) et [Questions et quiz](./questions-and-quizzes.md).

---

## 9. Réviser avec un quiz

```bash
nemo quiz                              # dans le terminal, cours courant
nemo quiz --count 10 --topic <topic>
nemo quiz web                          # dans le navigateur (--lan pour un téléphone)
nemo quiz sessions                     # reprendre : nemo quiz resume <quiz>
nemo quiz export-anki --output cartes.tsv
nemo stats
```

Le quiz tire des questions approuvées et évite de reposer trop tôt une question
déjà répondue (`--repeat-after-days`). Il reste disponible sur un cours terminé
ou archivé.

---

## 10. Exporter en PDF

> **Il faut Typst** (`nemo deps tools install typst`).

```bash
nemo build list-elements <séance>
nemo build <séance> --output support.pdf
nemo build <séance> --profile exam --output examen.pdf --open
```

Profils (`essential`, `understanding`, `practice`, `exam`, `complete`) et
thèmes : [Export PDF](./pdf-export.md).

---

## 11. Au quotidien : rechercher, sauvegarder, suivre

```bash
nemo search "parcours en largeur"              # cours, séances, documents et texte
nemo search audit --type course --use 1        # et fait du résultat le contexte

nemo backup --verify                           # sauvegarde vérifiée
nemo restore --to ~/vault-restaure <sauvegarde> --dry-run   # vérifier avant de restaurer

nemo history checkpoint --message "Fin de la séance 1"
nemo jobs list                                 # traitements en cours ou passés
```

Une sauvegarde régulière protège ton travail de relecture, qui ne se
recalcule pas.

---

## 12. Fin de semestre : terminer, archiver, exporter

```bash
nemo course end <cours>                  # figé : plus de séances ni de documents
nemo course archive <cours>              # lecture seule, quiz exceptés
nemo course archive <cours> --jobs cancel   # si des traitements sont encore actifs
nemo course reopen <cours>               # tout est réversible
nemo session archive <séance>            # retirer une séance (`session unarchive` pour revenir)
```

| État | Nouvelles séances, documents | Traitements (transcription, digest…) | Lecture, quiz |
| --- | --- | --- | --- |
| en cours | oui | oui | oui |
| terminé | non | oui | oui |
| archivé | non | non | oui |

Pour partager ou changer de machine :

```bash
nemo export course <cours> -o ~/partage                  # package Nemo, à importer avec `nemo import`
nemo export course <cours> -o ~/docs.zip --format zip    # seulement les documents d'origine
nemo export course <cours> -o ~/docs --format folder
```

Détails : [Import et export](./import-export.md).

---

## 13. Quand quelque chose bloque

- **Un outil manque** : `nemo doctor`, puis `nemo deps tools install --needed`.
- **`nemo doctor` signale des éléments du vault lisibles par d'autres comptes** :
  le vault a été créé par une version qui suivait l'umask. Les dossiers et
  fichiers que Nemo crée sont maintenant réservés à ton compte (0700 et 0600
  sous Unix) ; pour un vault plus ancien, applique la commande que le diagnostic
  donne (`chmod -R go-rwx <vault>`). Nemo ne modifie jamais ces droits de lui-même.
- **« Référence ambiguë » ou « aucune séance »** : `nemo context show`, puis
  `nemo context use <ref>` ou une référence explicite.
- **« le cours est terminé / archivé »** : `nemo course reopen <cours>`.
- **Un traitement a échoué** : `nemo jobs list` ; une transcription se relance
  par `nemo transcribe <ressource> --recompute` (ou `nemo transcript recover
  <job>` si son JSON brut existe), un digest par `nemo digest resume <run>` (les runs
  à reprendre sont listés par `nemo digest runs list` ; un digest vide se
  relance par `nemo digest run <séance> --abandon`). `nemo jobs retry` ne
  relance rien : il nomme la commande qui convient.
- **L'IA ne répond pas** : `nemo doctor` dit ce qui manque (clé, fenêtre,
  profil par défaut, quotas), sans rien envoyer ; `nemo config providers test
  <profil>` vérifie ensuite le modèle, coût annoncé avant l'envoi.
- **Une option oubliée** : `nemo <commande> --help` ou la
  [référence CLI](./cli-reference.md).
- **Perdu** : `nemo guide aide` rappelle les commandes à taper dans le doute.

Chaque erreur indique la commande à lancer pour avancer.

- 🐛 [Signaler un bug](https://github.com/Dasero197/nemo/issues)
- 💬 [Discussions](https://github.com/Dasero197/nemo/discussions)
