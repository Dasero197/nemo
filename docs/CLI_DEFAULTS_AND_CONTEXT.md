# Defaults de configuration et contexte courant

Nemo distingue volontairement deux mécanismes indépendants.

## 1. Defaults : quel outil ou quelle configuration utiliser ?

Les defaults sont des choix de configuration utilisateur. Ils vivent hors du vault, dans `defaults.toml` sous le répertoire de configuration de Nemo. Les profils de fournisseurs restent décrits dans `providers.toml`. Aucun secret n'est écrit dans ces fichiers.

Commandes :

```bash
nemo config defaults show
nemo config defaults set digest.provider claude-main
nemo config defaults set digest.model claude-model-id
nemo config defaults set digest.temperature 0.2
nemo config defaults set digest.max_output_tokens 4096
nemo config defaults set digest.timeout_seconds 120
nemo config defaults set transcription.model ~/Models/ggml-small.bin
nemo config defaults set transcription.language fr
nemo config defaults set transcription.threads 4
nemo config defaults set extract.ocr true
nemo config defaults set extract.ocr_languages fra+eng
nemo config defaults reset extract.ocr
nemo config defaults reset                 # efface tous les defaults
```

Clés actuellement appliquées :

| Clé | Effet |
|---|---|
| `digest.provider` | Référence d'un profil de `nemo config providers` |
| `digest.model` | Modèle utilisé pour un digest, sauf surcharge `--model` |
| `digest.temperature` | Température LLM pour les digests (0 à 2, sinon profil fournisseur) |
| `digest.max_output_tokens` | Plafond de sortie (1 à 32768, sinon profil fournisseur) |
| `digest.timeout_seconds` | Timeout HTTP du digest (1 à 600 secondes, sinon profil fournisseur) |
| `transcription.model` | Chemin du modèle Whisper local |
| `transcription.language` | Langue Whisper (défaut intégré : `auto`) |
| `transcription.threads` | Nombre de threads (défaut intégré : `4`) |
| `extract.ocr` | Active/désactive l'OCR par défaut (défaut intégré : `false`) |
| `extract.ocr_languages` | Langues Tesseract (défaut intégré : `fra+eng`) |

Résolution d'un choix de fournisseur de digest :

1. valeur explicitement donnée à la commande (`--provider`) ;
2. référence `digest.provider` dans les defaults ;
3. ancienne sélection explicite via `nemo config providers use` ;
4. s'il ne reste qu'un profil, il est automatiquement retenu ;
5. s'il existe plusieurs profils sans choix par défaut, Nemo refuse de deviner et affiche les références possibles.

Les mêmes règles de priorité s'appliquent aux autres clés : argument explicite, default configuré, puis valeur intégrée sûre ou absence explicite de configuration. Les clés non encore raccordées à une fonctionnalité ne sont pas publiées dans la liste des clés prises en charge.

## 2. Contexte courant : sur quel objet académique travailler ?

Le contexte courant est un état de navigation propre à chaque vault, enregistré dans SQLite. Il contient l'année académique, le cours et la séance courants. Il ne choisit jamais un fournisseur, un modèle ou une option de traitement.

```bash
nemo use <course-ref>
nemo use <session-ref>
nemo context show
nemo context clear
```

`nemo year new` et `nemo year use` activent l'année choisie et effacent les niveaux cours/séance précédents. `nemo course new` et `nemo session new` sélectionnent l'objet créé. Les opérations réussies explicitement ciblées (`ingest add`, `doc add`, capture/récupération, `digest prepare/run`, `review <run-ref>`) sélectionnent leur séance ou cours cible ; une revue de run sélectionne la séance propriétaire du run. `doc link` ne change le contexte que lorsqu'une seule séance est ciblée ; un lot ne choisit pas arbitrairement. Une résolution implicite n'altère jamais le contexte. `nemo context clear` efface l'année, le cours et la séance actifs mais conserve l'historique des sélections récentes.

Une commande qui attend une séance résout sa cible selon cet ordre :

1. référence explicite de la commande ;
2. séance actuellement sélectionnée ;
3. si seul un cours est courant, séance unique non archivée de ce cours ;
4. à défaut, séance unique dans l'année active ou dans le vault ;
5. en cas d'absence ou d'ambiguïté, Nemo s'arrête et demande une référence explicite ou une sélection avec `nemo use`.

Une résolution implicite n'altère pas le contexte. Cela évite qu'une commande de lecture ou de génération change silencieusement ce sur quoi l'utilisateur travaille.

## 3. Exemples de CLI sans références répétées

```bash
nemo year new 2026-2027
nemo course new "Apprentissage automatique"
nemo session new --date 2026-11-11 --title "Régression"
nemo ingest add ~/Cours/support.pdf --source professor_material
nemo digest prepare
nemo digest run
nemo review <run-ref>
```

Les références explicites restent toujours prioritaires et disponibles pour les scripts, les traitements ciblés ou les contextes ambigus. `nemo config defaults show` décrit les choix de configuration effectifs ; `nemo context show` décrit uniquement l'objet académique courant. Changer un default ne change jamais le contexte, et sélectionner un cours/séance ne modifie jamais les defaults.
