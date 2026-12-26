# Prompts livrés avec Nemo

Chaque fichier de ce dossier est inclus dans le binaire à la compilation. Le nom
porte la version : un prompt publié n'est jamais modifié, une nouvelle version
reçoit un nouveau nom. Un prompt que plus aucun code ne charge est supprimé ; l'historique
Git le conserve. Un run ancien reste lisible, car il enregistre seulement le nom de
la version qu'il a utilisée (par exemple `digest-v2`), jamais le texte du prompt.

## Versions actives

| Opération | Prompt actif | Fichier |
| --- | --- | --- |
| Digest, génération en une passe | `digest-v6` | `digest-v6.md` |
| Digest, étape Map | `digest-map-fragment-v4` | `digest-map-fragment-v4.md` |
| Digest, étape Reduce | `digest-reduce-fragment-v5` | `digest-reduce-fragment-v5.md` |
| Digest, enrichissement hors sources | `digest-enrich-v2` | `digest-enrich-v2.md` |
| Questions de révision | `question-drafts-v4` | `question-drafts-v4.md` |
| Questions déjà présentes dans les sources | `source-questions-v2` | `source-questions-v2.md` |
| Compaction IA des sources | `source-compaction-v1` | `source-compaction-v1.md` |
| Suggestions de topics | `topic-assistant-v2` | `topic-assistant-v2.md` |

Les schémas JSON associés sont dans `../schemas/`.
