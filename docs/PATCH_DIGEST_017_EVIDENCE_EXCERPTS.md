# Patch Digest 017 — Validation des extraits de preuve Map

## Symptôme

Pendant la reprise d'un run Map-Reduce, la validation pouvait rejeter une preuve en regroupant trois causes sous le même message : extrait blanc, extrait de plus de 4 000 caractères ou caractère de contrôle. Les extraits exacts issus de PDF peuvent légitimement contenir des retours à la ligne et des tabulations.

## Corrections

- Les retours à la ligne (`\n`), retours chariot (`\r`) et tabulations (`\t`) sont autorisés dans les citations. Les autres caractères de contrôle restent interdits.
- Une chaîne optionnelle vide ou composée d'espaces est normalisée en absence de citation. Les preuves de fichiers texte restent obligatoirement accompagnées d'un extrait exact non vide.
- Un extrait optionnel trop long ou contenant un contrôle non textuel est écarté uniquement pour une preuve PDF/audio munie d'un localisateur stable (page ou intervalle temporel complet). Il n'est jamais tronqué. Pour les sources sans localisateur, l'erreur est conservée.
- Les erreurs de longueur et de caractères de contrôle donnent désormais un diagnostic distinct et indiquent l'élément et le chunk concernés.
- Map valide désormais qu'une citation est une sous-chaîne exacte d'une plage effectivement transmise au modèle, et non d'une autre partie du même chunk.
- La validation finale existante contre le paquet source reste en place. Aucun extrait n'est tronqué ou réécrit.

## Compatibilité de reprise

Le prompt Map et sa version ne changent pas. Les plans et checkpoints déjà réussis restent réutilisables. La modification rend le parseur permissif pour `null`/chaînes blanches optionnelles, sans relâcher l'exigence de citation pour les fichiers texte.

## Vérification

```bash
NEMO_SKIP_FORMAT=1 cargo test -p nemo-llm digest_fragment::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::map::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```
