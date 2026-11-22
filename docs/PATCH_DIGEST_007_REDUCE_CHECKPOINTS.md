# Patch 007 — Reprise des niveaux Reduce

Ce patch ajoute des checkpoints immuables indépendants pour chaque niveau et
chaque unité Reduce.

## Artefacts

```text
.nemo/digests/runs/<session>/run-<id>/pipeline/
└── reduce/
    └── level-001/
        ├── plan.json
        ├── manifest.json
        └── reduce-l001-000001/
            └── attempt-000001/
                ├── request.json
                ├── response.json
                └── result.json
```

Chaque unité suit les états `pending`, `running`, `failed` et `succeeded`.
Les transitions du manifeste sont atomiques. Les artefacts de tentative sont
créés sans écrasement et leurs empreintes SHA-256 sont vérifiées à la reprise.

## Reprise

- Le plan Map existant est rouvert uniquement si son contenu correspond
  exactement au plan recalculé depuis le paquet préparé.
- Les unités Map déjà réussies sont réutilisées ; les unités inachevées reçoivent
  une nouvelle tentative.
- Chaque niveau Reduce est rouvert uniquement si son plan recalculé est
  strictement identique au plan immuable existant.
- Les unités Reduce réussies sont rechargées et validées ; les unités pending,
  failed ou interrompues sont relancées avec un nouveau numéro de tentative.
- Les niveaux déjà terminés sont reconstruits à partir de leurs résultats
  persistés avant de planifier le niveau suivant.

La reprise reste attachée au même répertoire de run. L'interface CLI permettant
à l'utilisateur de sélectionner explicitement un run interrompu sera traitée
séparément ; `run_digest` crée encore un nouveau run à chaque nouvelle demande.
