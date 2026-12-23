#!/usr/bin/env bash
# Configure Nemo depuis gemini-audit.sh. Les paramètres non observables ne sont jamais inventés.
set -Eeuo pipefail

on_error() {
  local rc=$?
  printf 'ERREUR : commande échouée (code %s). Des profils peuvent déjà avoir été mis à jour. Le profil par défaut n’est sélectionné qu’à la fin.\n' "$rc" >&2
  exit "$rc"
}
trap on_error ERR

REPORT=""
DRY_RUN=0
ALLOW_UNKNOWN=0
ALLOW_PAID=0
API_KEY_ENV="API_KEY"
VAULT=""
MAX_FALLBACKS=4
REMOVE_PROFILE_IDS=()
CONCURRENCY=1
TIMEOUT=180
INSPECT_DIR=""

# Options tokenizer, fournies explicitement par l'utilisateur.
TOKENIZER_BACKEND=""
TOKENIZER_ENCODING=""
TOKENIZER_FILE=""
TOKENIZER_REVISION=""
TOKENIZER_SHA256=""
TOKENIZER_COUNTING_SCOPE=""
TOKENIZER_ALLOW_ESTIMATOR_FALLBACK=""
TOKENIZER_UNCERTAINTY_PERCENT=""

# Surcoûts/compteurs de requête : volontairement non déduits de ListModels.
FIXED_OVERHEAD_TOKENS=""
PER_MESSAGE_OVERHEAD_TOKENS=""
PER_TOOL_OVERHEAD_TOKENS=""
MULTIMODAL_ACCOUNTING=""

usage() {
  cat <<'EOF_HELP'
Usage: gemini-nemo-config.sh [options]

Rapport et sélection :
  -r, --report FILE                audit.json à utiliser (défaut : dernier ./gemini-audit-*/audit.json)
      --dry-run                    Affiche le plan sans exécuter de commande Nemo
      --allow-unknown-cost          Autorise les modèles dont le statut tarifaire est inconnu
      --allow-paid                  Autorise aussi les modèles explicitement marqués non gratuits
      --max-fallbacks N             Nombre maximum de fallbacks (défaut : 4)
      --remove-profile ID           Supprime un ancien profil redondant après configuration (répétable)

Nemo :
      --vault DIR                   Vault Nemo à utiliser (défaut : vault utilisateur)
      --api-key-env NAME            Variable contenant la clé (défaut : API_KEY)
      --concurrency N               Concurrence par profil (défaut : 1)
      --timeout SEC                 Timeout des profils (défaut : 180)
      --inspect-dir DIR              Répertoire des sorties providers inspect --json

Tokenizer (aucune valeur automatique n'est supposée) :
      --tokenizer-backend VALUE
      --tokenizer-encoding VALUE
      --tokenizer-file FILE
      --tokenizer-revision VALUE
      --tokenizer-sha256 HEX64
      --tokenizer-counting-scope VALUE
      --tokenizer-allow-estimator-fallback true|false
      --tokenizer-uncertainty-percent NUMBER

Comptage/coût des requêtes (aucune valeur automatique n'est supposée) :
      --fixed-overhead-tokens N
      --per-message-overhead-tokens N
      --per-tool-overhead-tokens N
      --multimodal-accounting VALUE

  -h, --help                       Affiche cette aide

Le rapport Gemini fournit les limites techniques du modèle, pas le backend tokenizer
local, sa révision, ni les surcoûts du protocole Nemo. Ces derniers ne sont configurés
que lorsqu'ils sont fournis explicitement ici. Après application, chaque profil est
inspecté et la sortie JSON de Nemo est conservée dans --inspect-dir.
EOF_HELP
}

while (($#)); do
  case "$1" in
    -r|--report) REPORT="${2:?Rapport manquant}"; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    --allow-unknown-cost) ALLOW_UNKNOWN=1; shift ;;
    --allow-paid) ALLOW_PAID=1; shift ;;
    --api-key-env) API_KEY_ENV="${2:?Nom de variable manquant}"; shift 2 ;;
    --vault) VAULT="${2:?Chemin de vault manquant}"; shift 2 ;;
    --max-fallbacks) MAX_FALLBACKS="${2:?Nombre manquant}"; shift 2 ;;
    --remove-profile) REMOVE_PROFILE_IDS+=("${2:?Identifiant de profil manquant}"); shift 2 ;;
    --concurrency) CONCURRENCY="${2:?Valeur manquante}"; shift 2 ;;
    --timeout) TIMEOUT="${2:?Valeur manquante}"; shift 2 ;;
    --inspect-dir) INSPECT_DIR="${2:?Répertoire manquant}"; shift 2 ;;
    --tokenizer-backend) TOKENIZER_BACKEND="${2:?Valeur manquante}"; shift 2 ;;
    --tokenizer-encoding) TOKENIZER_ENCODING="${2:?Valeur manquante}"; shift 2 ;;
    --tokenizer-file) TOKENIZER_FILE="${2:?Fichier manquant}"; shift 2 ;;
    --tokenizer-revision) TOKENIZER_REVISION="${2:?Révision manquante}"; shift 2 ;;
    --tokenizer-sha256) TOKENIZER_SHA256="${2:?SHA-256 manquant}"; shift 2 ;;
    --tokenizer-counting-scope) TOKENIZER_COUNTING_SCOPE="${2:?Valeur manquante}"; shift 2 ;;
    --tokenizer-allow-estimator-fallback) TOKENIZER_ALLOW_ESTIMATOR_FALLBACK="${2:?true|false requis}"; shift 2 ;;
    --tokenizer-uncertainty-percent) TOKENIZER_UNCERTAINTY_PERCENT="${2:?Pourcentage manquant}"; shift 2 ;;
    --fixed-overhead-tokens) FIXED_OVERHEAD_TOKENS="${2:?Valeur manquante}"; shift 2 ;;
    --per-message-overhead-tokens) PER_MESSAGE_OVERHEAD_TOKENS="${2:?Valeur manquante}"; shift 2 ;;
    --per-tool-overhead-tokens) PER_TOOL_OVERHEAD_TOKENS="${2:?Valeur manquante}"; shift 2 ;;
    --multimodal-accounting) MULTIMODAL_ACCOUNTING="${2:?Valeur manquante}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'Option inconnue : %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

for bin in jq nemo; do
  command -v "$bin" >/dev/null 2>&1 || { printf 'Dépendance manquante : %s\n' "$bin" >&2; exit 1; }
done
[[ "$MAX_FALLBACKS" =~ ^[0-9]+$ ]] && ((MAX_FALLBACKS <= 20)) || { echo '--max-fallbacks doit être entre 0 et 20.' >&2; exit 2; }
[[ "$CONCURRENCY" =~ ^[0-9]+$ ]] && ((CONCURRENCY >= 1 && CONCURRENCY <= 100)) || { echo '--concurrency doit être entre 1 et 100.' >&2; exit 2; }
[[ "$TIMEOUT" =~ ^[0-9]+$ ]] && ((TIMEOUT >= 1 && TIMEOUT <= 600)) || { echo '--timeout doit être entre 1 et 600.' >&2; exit 2; }
[[ "$API_KEY_ENV" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || { echo 'Nom de variable API invalide.' >&2; exit 2; }

for pair in \
  "FIXED_OVERHEAD_TOKENS:$FIXED_OVERHEAD_TOKENS" \
  "PER_MESSAGE_OVERHEAD_TOKENS:$PER_MESSAGE_OVERHEAD_TOKENS" \
  "PER_TOOL_OVERHEAD_TOKENS:$PER_TOOL_OVERHEAD_TOKENS"; do
  key=${pair%%:*}; value=${pair#*:}
  [[ -z "$value" || "$value" =~ ^[0-9]+$ ]] || { printf '%s doit être un entier positif ou nul.\n' "$key" >&2; exit 2; }
done
if [[ -n "$TOKENIZER_ALLOW_ESTIMATOR_FALLBACK" && "$TOKENIZER_ALLOW_ESTIMATOR_FALLBACK" != true && "$TOKENIZER_ALLOW_ESTIMATOR_FALLBACK" != false ]]; then
  echo '--tokenizer-allow-estimator-fallback accepte uniquement true ou false.' >&2; exit 2
fi
if [[ -n "$TOKENIZER_UNCERTAINTY_PERCENT" ]]; then
  [[ "$TOKENIZER_UNCERTAINTY_PERCENT" =~ ^[0-9]+([.][0-9]+)?$ ]] || { echo '--tokenizer-uncertainty-percent doit être numérique.' >&2; exit 2; }
fi
if [[ -n "$TOKENIZER_SHA256" ]]; then
  [[ "$TOKENIZER_SHA256" =~ ^[A-Fa-f0-9]{64}$ ]] || { echo '--tokenizer-sha256 doit contenir 64 caractères hexadécimaux.' >&2; exit 2; }
fi
if [[ -n "$TOKENIZER_FILE" ]]; then
  [[ -f "$TOKENIZER_FILE" && -r "$TOKENIZER_FILE" ]] || { echo "Fichier tokenizer illisible : $TOKENIZER_FILE" >&2; exit 2; }
fi
TOKENIZER_CONFIGURED=0
for v in "$TOKENIZER_BACKEND" "$TOKENIZER_ENCODING" "$TOKENIZER_FILE" "$TOKENIZER_REVISION" "$TOKENIZER_SHA256" "$TOKENIZER_COUNTING_SCOPE" "$TOKENIZER_ALLOW_ESTIMATOR_FALLBACK" "$TOKENIZER_UNCERTAINTY_PERCENT"; do
  [[ -n "$v" ]] && TOKENIZER_CONFIGURED=1
done
if ((TOKENIZER_CONFIGURED)) && [[ -z "$TOKENIZER_BACKEND" ]]; then
  echo 'Pour configurer le tokenizer, --tokenizer-backend est obligatoire.' >&2; exit 2
fi
ACCOUNTING_CONFIGURED=0
for v in "$FIXED_OVERHEAD_TOKENS" "$PER_MESSAGE_OVERHEAD_TOKENS" "$PER_TOOL_OVERHEAD_TOKENS" "$MULTIMODAL_ACCOUNTING"; do
  [[ -n "$v" ]] && ACCOUNTING_CONFIGURED=1
done

if [[ -z "$REPORT" ]]; then
  REPORT="$(ls -t ./gemini-audit-*/audit.json 2>/dev/null | head -1 || true)"
fi
[[ -n "$REPORT" && -f "$REPORT" ]] || { echo 'Rapport audit.json introuvable. Utilise --report.' >&2; exit 1; }
jq -e '.schema_version >= 2 and (.models|type=="array")' "$REPORT" >/dev/null || { echo 'Format de rapport non reconnu (attendu schema_version >= 2).' >&2; exit 1; }

REPORT_DIR="$(cd "$(dirname "$REPORT")" && pwd)"
[[ -n "$INSPECT_DIR" ]] || INSPECT_DIR="$REPORT_DIR/nemo-inspections"

CANDIDATE_JSON="$(mktemp)"
trap 'rm -f "$CANDIDATE_JSON"' EXIT
jq --argjson unknown "$ALLOW_UNKNOWN" --argjson paid "$ALLOW_PAID" --argjson maxfb "$MAX_FALLBACKS" '
  [.models[]
   | select(.test_status == "success_text")
   | select((.supported_generation_methods // []) | index("generateContent") != null)
   | select(
       .free_tier_status == "confirmed_free_tier"
       or ($unknown == true and .free_tier_status == "unknown")
       or ($paid == true and .free_tier_status == "not_free")
     )
   | . + {nemo_id:("gemini-" + (.model | sub("^gemini-";"") | gsub("[^A-Za-z0-9]+";"-") | ascii_downcase))}
  ] | unique_by(.model) | sort_by(-.nemo_priority, .model) | .[0:(1+$maxfb)]' "$REPORT" > "$CANDIDATE_JSON"

candidate_count="$(jq 'length' "$CANDIDATE_JSON")"
if ((candidate_count == 0)); then
  echo 'Aucun modèle candidat selon les règles de sélection.' >&2
  echo 'Relance l’audit, ou ajoute --allow-unknown-cost si tu acceptes les modèles au tarif non confirmé.' >&2
  exit 1
fi
DUPLICATE_IDS="$(jq -r 'group_by(.nemo_id)[] | select(length > 1) | "\(.[0].nemo_id): " + (map(.model) | join(", "))' "$CANDIDATE_JSON")"
if [[ -n "$DUPLICATE_IDS" ]]; then
  printf 'Collision d’identifiants Nemo générés :\n%s\n' "$DUPLICATE_IDS" >&2
  echo 'Arrêt préventif : deux modèles ne doivent jamais écraser le même profil Nemo.' >&2
  exit 1
fi

MAIN_ID="$(jq -r '.[0].nemo_id' "$CANDIDATE_JSON")"
FALLBACK_IDS=()
while IFS= read -r id; do [[ -n "$id" ]] && FALLBACK_IDS+=("$id"); done < <(jq -r '.[1:][]?.nemo_id' "$CANDIDATE_JSON")

for remove_id in ${REMOVE_PROFILE_IDS[@]+"${REMOVE_PROFILE_IDS[@]}"}; do
  [[ "$remove_id" =~ ^[A-Za-z0-9._-]+$ ]] || { printf 'Identifiant de profil invalide à supprimer : %s\n' "$remove_id" >&2; exit 2; }
  if [[ "$remove_id" == "$MAIN_ID" ]] || printf '%s\n' ${FALLBACK_IDS[@]+"${FALLBACK_IDS[@]}"} | grep -Fxq -- "$remove_id"; then
    printf 'Refus de supprimer un profil retenu dans le plan : %s\n' "$remove_id" >&2
    exit 2
  fi
done

NEMO=(nemo config providers)
[[ -n "$VAULT" ]] && NEMO+=(--vault "$VAULT")

printf '\nPlan de configuration Nemo\n'
printf 'Rapport : %s\n' "$REPORT"
printf 'Variable de clé référencée : %s\n' "$API_KEY_ENV"
printf 'Vault : %s\n' "${VAULT:-vault utilisateur par défaut}"
printf 'Profils retenus : %d (principal + %d fallback(s))\n' "$candidate_count" "${#FALLBACK_IDS[@]}"
if ((${#REMOVE_PROFILE_IDS[@]})); then
  printf 'Profils redondants à retirer après configuration : %s\n' "${REMOVE_PROFILE_IDS[*]}"
else
  printf 'Nettoyage : aucun ancien profil ne sera supprimé (utilise --remove-profile ID si nécessaire).\n'
fi
printf '\n'
printf '%-30s %-32s %-20s %-12s %-12s %s\n' 'ID Nemo' 'Modèle' 'Test' 'Contexte' 'Sortie' 'Coût'
printf '%s\n' '--------------------------------------------------------------------------------------------------------------'
while IFS=$'\t' read -r id model status context output free; do
  printf '%-30s %-32s %-20s %-12s %-12s %s\n' "$id" "$model" "$status" "${context:--}" "${output:--}" "$free"
done < <(jq -r '.[] | [.nemo_id,.model,.test_status,(.input_token_limit//""|tostring),(.output_token_limit//""|tostring),.free_tier_status] | @tsv' "$CANDIDATE_JSON")

run_or_show() {
  local description="$1"; shift
  if ((DRY_RUN)); then
    printf '[DRY-RUN] %s :' "$description"
    printf ' %q' "$@"
    printf '\n'
  else
    printf -- '-> %s\n' "$description"
    "$@"
  fi
}

run_inspect() {
  local id="$1" output_file="$2" temporary_file
  temporary_file="${output_file}.tmp"
  if ((DRY_RUN)); then
    run_or_show "Inspecter le contrat de $id" "${NEMO[@]}" inspect "$id" --json --no-interactive --yes
    return 0
  fi
  printf -- '-> Inspecter le contrat de %s\n' "$id"
  mkdir -p "$INSPECT_DIR"
  if "${NEMO[@]}" inspect "$id" --json --no-interactive --yes > "$temporary_file"; then
    if jq -e . "$temporary_file" >/dev/null 2>&1; then
      mv "$temporary_file" "$output_file"
      printf '   JSON enregistré : %s\n' "$output_file"
    else
      local raw_file="${output_file%.json}.raw.txt"
      mv "$temporary_file" "$raw_file"
      printf '   Attention : sortie non JSON enregistrée : %s\n' "$raw_file" >&2
    fi
  else
    local rc=$?
    rm -f "$temporary_file"
    printf '   Échec inspect pour %s (code %s).\n' "$id" "$rc" >&2
    return "$rc"
  fi
}

printf '\nRéglages : température 0.2, timeout %ss, concurrence %s, cooldown 15s/300s.\n' "$TIMEOUT" "$CONCURRENCY"
printf 'Tokenizer : %s.\n' "$([[ $TOKENIZER_CONFIGURED == 1 ]] && echo 'paramètres explicites fournis' || echo 'inchangé ; aucune métadonnée locale supposée')"
printf 'Request accounting : %s.\n' "$([[ $ACCOUNTING_CONFIGURED == 1 ]] && echo 'paramètres explicites fournis' || echo 'inchangé ; les surcoûts ne sont pas déduits de l’API Gemini')"
printf 'Digest ratios : conservés tels quels. RPM/TPM : non fixés sans quota explicite exploitable.\n'
printf 'Inspections : %s\n\n' "$INSPECT_DIR"

if ((DRY_RUN)); then
  echo 'Aperçu uniquement : aucune commande Nemo ne sera exécutée.'
else
  echo 'Ces opérations vont créer/mettre à jour les profils sélectionnés.'
  read -r -p 'Confirmer les modifications ? [y/N] ' answer
  case "$answer" in y|Y|yes|YES|o|O|oui|OUI) ;; *) echo 'Annulé : aucun changement effectué.'; exit 0 ;; esac
fi

# Création et déclaration des capacités techniques.
while IFS=$'\t' read -r id model context output; do
  args=("${NEMO[@]}" add "$id" --kind gemini --model "$model" --api-key-env "$API_KEY_ENV" \
        --timeout-seconds "$TIMEOUT" --temperature 0.2 --no-interactive --yes)
  if [[ "$context" =~ ^[0-9]+$ ]]; then args+=(--max-context-tokens "$context"); fi
  if [[ "$output" =~ ^[0-9]+$ ]]; then args+=(--max-supported-output-tokens "$output"); fi
  run_or_show "Ajouter/mettre à jour $id" "${args[@]}"

  limits=("${NEMO[@]}" set-model-limits "$id" --no-interactive --yes)
  have_limits=0
  if [[ "$context" =~ ^[0-9]+$ ]]; then limits+=(--max-context-tokens "$context"); have_limits=1; fi
  if [[ "$output" =~ ^[0-9]+$ ]]; then limits+=(--max-output-capacity-tokens "$output"); have_limits=1; fi
  if ((have_limits)); then
    run_or_show "Déclarer les limites techniques de $id" "${limits[@]}"
  fi
  if [[ "$context" =~ ^[0-9]+$ ]]; then
    run_or_show "Définir le contexte opérationnel de $id" "${NEMO[@]}" set-context-limit "$id" --tokens "$context" --no-interactive --yes
  fi
  run_or_show "Définir le runtime de $id" "${NEMO[@]}" set-runtime "$id" \
    --concurrency "$CONCURRENCY" --cooldown-base-seconds 15 --cooldown-max-seconds 300 --no-interactive --yes

  if ((TOKENIZER_CONFIGURED)); then
    tokenizer=("${NEMO[@]}" set-tokenizer "$id" --backend "$TOKENIZER_BACKEND" --no-interactive --yes)
    [[ -n "$TOKENIZER_ENCODING" ]] && tokenizer+=(--encoding "$TOKENIZER_ENCODING")
    [[ -n "$TOKENIZER_FILE" ]] && tokenizer+=(--tokenizer-file "$TOKENIZER_FILE")
    [[ -n "$TOKENIZER_REVISION" ]] && tokenizer+=(--revision "$TOKENIZER_REVISION")
    [[ -n "$TOKENIZER_SHA256" ]] && tokenizer+=(--sha256 "$TOKENIZER_SHA256")
    [[ -n "$TOKENIZER_COUNTING_SCOPE" ]] && tokenizer+=(--counting-scope "$TOKENIZER_COUNTING_SCOPE")
    [[ -n "$TOKENIZER_ALLOW_ESTIMATOR_FALLBACK" ]] && tokenizer+=(--allow-estimator-fallback "$TOKENIZER_ALLOW_ESTIMATOR_FALLBACK")
    [[ -n "$TOKENIZER_UNCERTAINTY_PERCENT" ]] && tokenizer+=(--uncertainty-percent "$TOKENIZER_UNCERTAINTY_PERCENT")
    run_or_show "Configurer le tokenizer de $id" "${tokenizer[@]}"
  fi

  if ((ACCOUNTING_CONFIGURED)); then
    accounting=("${NEMO[@]}" set-request-accounting "$id" --no-interactive --yes)
    [[ -n "$FIXED_OVERHEAD_TOKENS" ]] && accounting+=(--fixed-overhead-tokens "$FIXED_OVERHEAD_TOKENS")
    [[ -n "$PER_MESSAGE_OVERHEAD_TOKENS" ]] && accounting+=(--per-message-overhead-tokens "$PER_MESSAGE_OVERHEAD_TOKENS")
    [[ -n "$PER_TOOL_OVERHEAD_TOKENS" ]] && accounting+=(--per-tool-overhead-tokens "$PER_TOOL_OVERHEAD_TOKENS")
    [[ -n "$MULTIMODAL_ACCOUNTING" ]] && accounting+=(--multimodal-accounting "$MULTIMODAL_ACCOUNTING")
    run_or_show "Configurer le request accounting de $id" "${accounting[@]}"
  fi
done < <(jq -r '.[] | [.nemo_id,.model,(.input_token_limit//""|tostring),(.output_token_limit//""|tostring)] | @tsv' "$CANDIDATE_JSON")

# Chaîne de fallback ordonnée.
if ((${#FALLBACK_IDS[@]} > 0)); then
  # L'option --fallback est répétable : un profil par occurrence, jamais une liste séparée par des virgules.
  fallback_args=()
  for fallback_id in ${FALLBACK_IDS[@]+"${FALLBACK_IDS[@]}"}; do fallback_args+=(--fallback "$fallback_id"); done
  run_or_show "Définir les fallbacks de $MAIN_ID" "${NEMO[@]}" set-fallbacks "$MAIN_ID" "${fallback_args[@]}" --no-interactive --yes
  for ((i=0; i<${#FALLBACK_IDS[@]}; i++)); do
    remaining=("${FALLBACK_IDS[@]:i+1}")
    if ((${#remaining[@]} > 0)); then
      tail_args=()
      for fallback_id in "${remaining[@]}"; do tail_args+=(--fallback "$fallback_id"); done
      run_or_show "Définir les fallbacks de ${FALLBACK_IDS[$i]}" "${NEMO[@]}" set-fallbacks "${FALLBACK_IDS[$i]}" "${tail_args[@]}" --no-interactive --yes
    fi
  done
fi
run_or_show "Sélectionner le profil par défaut $MAIN_ID" "${NEMO[@]}" defaults set text_generation "$MAIN_ID" --no-interactive --yes

# Retrait explicite des profils alias redondants, seulement après configuration réussie.
for remove_id in ${REMOVE_PROFILE_IDS[@]+"${REMOVE_PROFILE_IDS[@]}"}; do
  run_or_show "Supprimer le profil redondant $remove_id" "${NEMO[@]}" remove "$remove_id" --no-interactive --yes
done

# Vérification finale du contrat complet pour chacun des profils sélectionnés.
while IFS= read -r id; do
  [[ -n "$id" ]] || continue
  run_inspect "$id" "$INSPECT_DIR/$id.json"
done < <(jq -r '.[].nemo_id' "$CANDIDATE_JSON")

if ((DRY_RUN)); then
  printf '\nPour appliquer ce plan, relance sans --dry-run.\n'
else
  printf '\nConfiguration terminée.\nProfil par défaut : %s\n' "$MAIN_ID"
  printf 'Contrats inspectés : %s\n' "$INSPECT_DIR"
  printf 'Vérification complémentaire : %s list\n' "${NEMO[*]}"
  printf 'La clé pourra ensuite être enregistrée dans le trousseau avec : nemo config providers set-credential <ID>.\n'
  printf 'La variable %s ne sera plus nécessaire une fois les credentials enregistrées.\n' "$API_KEY_ENV"
fi
