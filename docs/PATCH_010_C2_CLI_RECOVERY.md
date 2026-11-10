# Patch 010-C2 — CLI interactive et récupération des captures

**Base :** patch 010-C1 (orchestration app/job/vault).
**Portée :** commandes CLI, découverte d'artefacts et import explicite après interruption.

## Commandes

```bash
nemo audio devices
nemo ingest record --session <SESSION_REF> [--source professor_lecture] [--device <DEVICE_ID>]
nemo ingest recover [--session <SESSION_REF>] [--import <CAPTURE_ID>]
```

`record` demande `source_kind` si `--source` est absent, affiche d’abord la séance, le cours, le périphérique et son format, puis exige une confirmation dans un terminal interactif avant d’ouvrir le microphone. En l’absence de périphérique par défaut, l’utilisateur peut choisir une entrée qui expose un identifiant stable. `--json`, `--no-interactive`, stdin redirigé ou stdout redirigé sont refusés, car cette commande n'a pas de durée implicite ni d'arrêt automatique. Les touches suivies d'Entrée sont `p` (pause), `r` (reprise) et `s` (arrêt). EOF demande un arrêt normal. Une interruption du processus laisse le `.partial.wav` et son manifeste pour récupération ultérieure.

`recover` commence par inspecter les manifestes versionnés sous `.nemo/captures`. Les captures abandonnées en état `paused` sont traitées comme interrompues, au même titre que `recording`. Un import abandonné en état `importing` revient à `ready` après vérification que le processus créateur est terminé ; l'import est ensuite idempotent. Il refuse les chemins inattendus, liens symboliques, formats non PCM16 ou WAV incohérents. Un run `running` dont le processus Nemo créateur n'est plus actif est marqué `interrupted`; le run d'origine reste dans cet état après import.

Un fichier partiel est récupéré jusqu'au dernier checkpoint WAV cohérent. Les octets ajoutés après ce checkpoint sont tronqués avant publication `ready`. Un fichier ready est vérifié contre l'empreinte du manifeste quand elle est disponible. Aucun import n'est fait par la seule découverte : l'identifiant exact doit être saisi à l'invite ou passé avec `--import`.

L'import réutilise `ingest_add`, donc la SHA-256 et la déduplication par cours protègent contre les doublons. Le staging n'est supprimé qu'après la mise à jour atomique du manifeste à l'état `imported`. En cas d'échec, le fichier `ready` est conservé pour une nouvelle tentative.

## Validation requise sur Fedora

```bash
cargo test -p nemo-app orphaned_partial_capture_is_listed_imported_and_keeps_original_run_interrupted
cargo test -p nemo-app orphaned_paused_capture_is_recoverable_without_reopening_its_run
cargo test -p nemo-app abandoned_importing_capture_returns_to_ready_and_remains_idempotently_recoverable
cargo test -p nemo-cli ingest_record_and_recover_parse_explicit_contract_options
cargo test -p nemo-cli ingest_record_source_validation_uses_known_provenance_values
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
./scripts/patch-report.sh
```

Le test microphone réel (capture courte, pause/reprise/arrêt, puis interruption contrôlée) reste une validation manuelle distincte des tests synthétiques. La détection de liveness Linux vérifie `/proc/<pid>/cmdline` et le nom exécutable `nemo` ; les autres plateformes utilisent le contrôle de processus natif disponible. Le niveau audio n'est pas affiché car le port CPAL actuel ne publie pas encore de mesure normalisée.
