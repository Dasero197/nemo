# Patch Digest 015 — Budget de sortie Map/Reduce et réponses tronquées

## Constat

L'orchestrateur imposait un plafond global de 4 096 tokens, même lorsque le profil effectif configurait un budget supérieur. Avec une unité Map de 3 000 tokens, le modèle ne recevait donc que 1 000 tokens de sortie. L'enveloppe JSON d'un fragment (identifiants, éléments pédagogiques, présentations et preuves) pouvait dépasser ce budget et être interrompue au milieu d'une chaîne.

Le parseur ne distinguait pas cette interruption d'une réponse JSON simplement malformée.

## Corrections

- Les étapes Map et Reduce utilisent le plafond `max_output_tokens` du profil effectif, sans plafond Nemo supplémentaire. Ce paramètre est configurable via le profil ou `digest.max_output_tokens` dans les defaults.
- Le plafond de sortie n'est plus réduit artificiellement en fonction du budget d'entrée.
- Les adaptateurs reconnaissent les raisons de fin qui signalent une limite de sortie (`MAX_TOKENS`, `max_tokens`, `length`) pour Gemini, Anthropic, OpenAI-compatible, Llama.cpp et Ollama.
- Une réponse JSON qui finit prématurément est signalée comme potentiellement tronquée, avec le plafond demandé et des pistes de correction ; son contenu brut n'est pas recopié dans le message d'erreur.
- Les tests vérifient le budget appliqué, la reconnaissance des terminaisons de limite et le diagnostic d'un JSON Map interrompu.

## Compatibilité et reprise

Le schéma des fragments et la version du prompt Map ne changent pas. Les checkpoints déjà validés restent réutilisables. Les unités Map échouées peuvent être retentées lors d'une reprise explicite, avec le nouveau plafond de sortie. Le budget de sortie du profil peut être modifié lors d’une reprise Map-Reduce pour retenter une unité tronquée ; le plan source et les checkpoints déjà validés restent conservés et vérifiés.

## Vérification

```bash
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::orchestration::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::map::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-llm adapters::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest_context_tests::digest_run_selects_map_reduce_for_large_packets_and_persists_all_stages
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```
