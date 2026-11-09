# Révisions de transcription

La commande `nemo transcript edit <JOB_REF> <RUN_REF>` ouvre les segments d'un
run Whisper réussi dans l'éditeur défini par `--editor`, `VISUAL` ou `EDITOR`.
L'éditeur reçoit un tableau JSON d'objets comportant `start_ms`, `end_ms` et
`text` ; seuls les champs `text` sont modifiables. Le nombre et l'ordre des
segments, leurs bornes temporelles et leurs métadonnées de locuteur/confiance
doivent rester inchangés. `VISUAL`/`EDITOR` acceptent un exécutable suivi d'arguments
simples séparés par des espaces (ex. `EDITOR="zed --wait"`).

À l'enregistrement, Nemo :

- revalide le run et l'empreinte SHA-256 du transcript brut ;
- refuse un brouillon devenu obsolète si une autre révision a été créée entre-temps ;
- conserve les métadonnées de segment non éditables et valide à nouveau la transcription ;
- crée `revisions/revision-<uuid-v7>.json` sans modifier `transcript.json` ni les
  révisions précédentes ;
- chaîne la nouvelle révision à la précédente et marque la correction manuelle
  `review_state: approved` ;
- remplace l'entrée FTS5 du même run par le contenu humain approuvé.

Une nouvelle exécution Whisper crée un autre run et un autre document de recherche :
elle ne remplace donc pas les corrections du run antérieur. Les fichiers temporaires
d'édition résident dans le dossier temporaire système et sont supprimés à la fin
de la commande.

Exemple :

```bash
nemo jobs show <JOB_REF>
nemo transcript edit <JOB_REF> <RUN_REF>
# ou
nemo transcript edit <JOB_REF> <RUN_REF> --editor /usr/bin/nano
```

Le fichier d'édition est du JSON valide. Ne supprime pas les objets, ne change pas
les timestamps et ne laisse aucun texte vide. Chaque enregistrement crée une
nouvelle révision ; il ne réécrit jamais une révision existante.
