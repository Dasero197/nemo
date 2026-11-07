# Patch 004 — Processing Jobs

## Périmètre

Ce patch ajoute l'infrastructure commune aux traitements :

- modèles métier `ProcessingJob` et `ProcessingRun` ;
- états de job et de run, étapes, erreurs normalisées et métadonnées reproductibles ;
- progression bornée et monotone dans une tentative ;
- nombre de tentatives borné (3 par défaut, configurable lors de la création du job) ;
- un run distinct par tentative, conservé lors d'un retry ;
- port de persistance, migrations SQLite et transactions pour le démarrage/finalisation ;
- commandes `nemo jobs list|show|retry|cancel` ;
- tests unitaires, tests d'intégration de persistance et tests de parsing CLI.

Ce patch ne lance aucun moteur Whisper, FFmpeg, OCR ou LLM et n'ajoute pas de daemon. Les opérations qui créent réellement des jobs seront raccordées aux commandes de traitement dans leurs incréments respectifs.

## Contrat de cycle de vie

```text
queued -> running -> succeeded
                  -> failed -> queued (retry si tentatives restantes)
                  -> cancelled
                  -> interrupted -> queued (retry si tentatives restantes)
queued -> cancelled
```

- Une tentative est comptabilisée au démarrage, pas au moment du retry.
- Chaque démarrage crée atomiquement un `processing_runs` avec un `attempt_number` unique pour le job.
- Le retry ne modifie pas un run antérieur ; il remet uniquement le job en `queued`.
- Une progression doit être finie, appartenir à `[0, 1]` et ne pas diminuer pendant une tentative.
- Une réussite porte la progression à `1.0`.
- La finalisation du job et de son run actif s'effectue dans une transaction SQLite.
- Les jobs `succeeded` et `cancelled` ne peuvent pas être relancés.

## Migration 0004

La migration est strictement additive. Elle ajoute au job `attempt_count`, `max_attempts` et `updated_at`. Elle complète chaque run par son numéro de tentative, son état terminal, son horodatage de fin et ses éventuelles erreurs.

Les anciens runs ne possèdent pas d'issue enregistrée. Ils sont conservés avec l'état `unknown` et le code `legacy_run_state_unknown`, au lieu d'être déclarés arbitrairement réussis, échoués ou interrompus. Les numéros de tentatives historiques sont reconstruits selon `(created_at, id)`. Les jobs qui étaient encore `running` sous l'ancien schéma deviennent `interrupted`, car aucune exécution active ne peut être reprise de façon sûre ; leur limite de tentatives est relevée au minimum à leur nombre de runs historiques, sans supprimer l'historique.

## CLI livrée

```bash
nemo jobs list [--state queued|running|succeeded|failed|cancelled|interrupted] [--limit 20]
nemo jobs show <job-ref>
nemo jobs retry <job-ref>
nemo jobs cancel <job-ref>
```

Les références acceptent l'UUID complet ou un préfixe hexadécimal court non ambigu. `list` accepte 1 à 100 éléments.

## Vérification locale

Le patch ne change aucune dépendance et ne nécessite pas de réécriture de `Cargo.lock`.

```bash
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
./scripts/patch-report.sh "$HOME/Téléchargements/nemo-phase2-patch004-report.txt"
```

Puis, après lecture des résultats :

```bash
./scripts/git-finish-patch.sh "feat(jobs): add persistent processing jobs and runs"
```

Aucun appel automatique à `cargo fmt` n'est effectué par le script de clôture. Le formatage reste à faire explicitement par l'équipe selon le workflow choisi.

## Hors périmètre et points à connecter ensuite

- Les workers de traitement et leurs signaux d'annulation coopérative ne sont pas encore raccordés.
- Les cas d'usage `process`, `transcribe`, `extract`, `digest` créeront des jobs avec leurs cibles et `RunMetadata`.
- La récupération automatique des jobs `running` après arrêt du processus sera traitée avec l'exécuteur foreground ; ce patch expose déjà l'état `interrupted` et son mécanisme de retry.
