#!/usr/bin/env bash
# Audit dynamique de l'API Gemini : découverte paginée, tests réels, détails d'erreur,
# classement des modèles et rapport JSON/Markdown exploitable par gemini-nemo-config.sh.
set -Eeuo pipefail

API_ROOT="https://generativelanguage.googleapis.com/v1beta"
PRICING_URL="https://ai.google.dev/gemini-api/docs/pricing"
MODELS_DOC_URL="https://ai.google.dev/api/models"
TIMEOUT=45
MAX_PROBES=0
PAUSE=0.4
MAX_RETRIES=3
MAX_RETRY_WAIT=60
DO_PROBE=1
OUT_DIR=""
API_KEY_ENV_NAME="API_KEY"

usage() {
  cat <<'EOF'
Usage: gemini-audit.sh [options]

Options:
  -o, --out DIR          Répertoire du rapport (défaut: ./gemini-audit-DATE)
  -t, --timeout SEC      Timeout par appel de génération (défaut: 45)
      --max-probes N     Limite le nombre de modèles testés (0 = tous)
      --pause SEC        Pause entre les sondes (défaut: 0.4)
      --no-probe          Liste les modèles sans appeler generateContent
      --api-key-env NAME  Variable d'environnement à lire si la clé n'est pas saisie
  -h, --help             Affiche cette aide

La clé API est demandée sans affichage. Elle n'est jamais placée dans l'URL,
ni dans les arguments de curl. Les réponses API brutes sont conservées.
Les erreurs HTTP 429 et 503 déclenchent jusqu'à 3 nouvelles tentatives avec cooldown.
Dépendances : bash, curl, jq.
EOF
}

while (($#)); do
  case "$1" in
    -o|--out) OUT_DIR="${2:?Répertoire manquant}"; shift 2 ;;
    -t|--timeout) TIMEOUT="${2:?Timeout manquant}"; shift 2 ;;
    --max-probes) MAX_PROBES="${2:?Nombre manquant}"; shift 2 ;;
    --pause) PAUSE="${2:?Durée manquante}"; shift 2 ;;
    --no-probe) DO_PROBE=0; shift ;;
    --api-key-env) API_KEY_ENV_NAME="${2:?Nom de variable manquant}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Option inconnue : $1" >&2; usage >&2; exit 2 ;;
  esac
done

for bin in curl jq; do
  command -v "$bin" >/dev/null 2>&1 || { echo "Dépendance manquante : $bin" >&2; exit 1; }
done
[[ "$TIMEOUT" =~ ^[0-9]+$ ]] && ((TIMEOUT >= 5 && TIMEOUT <= 600)) || { echo "--timeout doit être entre 5 et 600." >&2; exit 2; }
[[ "$MAX_PROBES" =~ ^[0-9]+$ ]] || { echo "--max-probes doit être un entier positif." >&2; exit 2; }
[[ "$PAUSE" =~ ^[0-9]+([.][0-9]+)?$ ]] || { echo "--pause doit être une durée numérique." >&2; exit 2; }
[[ "$API_KEY_ENV_NAME" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || { echo "Nom de variable API invalide." >&2; exit 2; }

if [[ -z "$OUT_DIR" ]]; then
  OUT_DIR="$(pwd)/gemini-audit-$(date +%Y%m%d-%H%M%S)"
fi
mkdir -p "$OUT_DIR/responses"
chmod 700 "$OUT_DIR" "$OUT_DIR/responses"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

TMP_DIR="$(mktemp -d)"
AUTH_CONFIG="$TMP_DIR/curl-auth.conf"
REQUEST_FILE="$TMP_DIR/probe-request.json"
PAGE_BODY="$TMP_DIR/page.json"
trap 'rm -rf "$TMP_DIR"; unset API_KEY' EXIT INT TERM

API_KEY="${!API_KEY_ENV_NAME:-}"
if [[ -z "$API_KEY" ]]; then
  read -r -s -p "Clé API Gemini (saisie masquée) : " API_KEY
  printf '\n'
fi
[[ -n "$API_KEY" ]] || { echo "Clé API vide : arrêt." >&2; exit 1; }
# Les clés Google sont composées de caractères URL-safe ; le secret reste dans un fichier privé temporaire.
escaped_key="${API_KEY//\\/\\\\}"
escaped_key="${escaped_key//\"/\\\"}"
printf 'header = "x-goog-api-key: %s"\n' "$escaped_key" > "$AUTH_CONFIG"
chmod 600 "$AUTH_CONFIG"

jq -n '{contents:[{role:"user",parts:[{text:"Reply with exactly this word: OK"}]}],generationConfig:{maxOutputTokens:128}}' > "$REQUEST_FILE"
chmod 600 "$REQUEST_FILE"

urlencode() { jq -nr --arg value "$1" '$value|@uri'; }

# Date HTTP (en-tête Retry-After) en secondes Unix, ou rien si elle est illisible.
# `date -d` est propre à GNU : sous macOS (BSD), python3 prend le relais.
http_date_epoch() {
  local value="$1" epoch
  epoch="$(date -d "$value" +%s 2>/dev/null || true)"
  if [[ ! "$epoch" =~ ^[0-9]+$ ]] && command -v python3 >/dev/null 2>&1; then
    epoch="$(python3 -I -c 'import sys, email.utils as u; print(int(u.parsedate_to_datetime(sys.argv[1]).timestamp()))' "$value" 2>/dev/null || true)"
  fi
  [[ "$epoch" =~ ^[0-9]+$ ]] && printf '%s' "$epoch"
  return 0
}

# Pagination ListModels. Chaque page est conservée séparément dans le répertoire temporaire.
page_token=""
page_count=0
while :; do
  url="$API_ROOT/models?pageSize=1000"
  [[ -n "$page_token" ]] && url+="&pageToken=$(urlencode "$page_token")"
  page_count=$((page_count + 1))
  set +e
  http_code="$(curl --config "$AUTH_CONFIG" --connect-timeout 15 --max-time 60 -sS -o "$PAGE_BODY" -w '%{http_code}' "$url" 2>"$TMP_DIR/list-curl-error.txt")"
  curl_rc=$?
  set -e
  if ((curl_rc != 0)) || [[ "$http_code" != 2* ]] || ! jq -e '.models | type == "array"' "$PAGE_BODY" >/dev/null 2>&1; then
    cp "$PAGE_BODY" "$OUT_DIR/models-list-error.json" 2>/dev/null || true
    list_curl_error="$(cat "$TMP_DIR/list-curl-error.txt" 2>/dev/null || true)"
    echo "Échec ListModels (HTTP ${http_code:-000}, curl=$curl_rc). $list_curl_error Réponse brute : $OUT_DIR/models-list-error.json" >&2
    jq -n --arg date "$(date -Iseconds)" --arg status "list_models_failed" --arg http "${http_code:-000}" --arg raw "$OUT_DIR/models-list-error.json" --arg curl_error "$list_curl_error" '{generated_at:$date,status:$status,http_status:$http,raw_response_file:$raw,curl_error:(if $curl_error=="" then null else $curl_error end)}' > "$OUT_DIR/audit.json"
    exit 1
  fi
  cp "$PAGE_BODY" "$TMP_DIR/page-$page_count.json"
  page_token="$(jq -r '.nextPageToken // empty' "$PAGE_BODY")"
  [[ -n "$page_token" ]] || break
  ((page_count < 100)) || { echo "Pagination interrompue après 100 pages (garde-fou)." >&2; break; }
done

jq -s '[.[] | .models[]?]' "$TMP_DIR"/page-*.json > "$OUT_DIR/models-list.json"
total_models="$(jq 'length' "$OUT_DIR/models-list.json")"
printf 'Découverte : %s modèle(s), %s page(s).\n' "$total_models" "$page_count"

: > "$TMP_DIR/results.ndjson"
probe_count=0
index=0
while IFS= read -r model_json; do
  index=$((index + 1))
  model="$(jq -r '.baseModelId // (.name // "" | sub("^models/";""))' <<<"$model_json")"
  resource="$(jq -r '.name // empty' <<<"$model_json")"
  display="$(jq -r '.displayName // .baseModelId // .name // "(sans nom)"' <<<"$model_json")"
  context="$(jq -r '.inputTokenLimit // empty' <<<"$model_json")"
  output="$(jq -r '.outputTokenLimit // empty' <<<"$model_json")"
  methods="$(jq -c '.supportedGenerationMethods // []' <<<"$model_json")"
  description="$(jq -r '.description // empty' <<<"$model_json")"
  thinking="$(jq -r 'if has("thinking") then (.thinking|tostring) else "" end' <<<"$model_json")"
  slug="$(printf '%s' "$model" | sed -E 's/[^A-Za-z0-9._-]+/-/g')"
  raw_file="responses/$(printf '%04d' "$index")-${slug}.json"
  raw_abs="$OUT_DIR/$raw_file"
  test_status="not_supported"
  http_status=""
  curl_exit=0
  duration_ms=""
  probe_attempts=0
  error_message=""
  curl_error=""
  quota_json='[]'
  retry_delay=""
  sample_text=""
  finish_reason=""

  supports_generate="$(jq -r 'index("generateContent") != null' <<<"$methods")"
  if [[ "$supports_generate" == "true" ]]; then
    if ((DO_PROBE == 0)); then
      test_status="not_tested"
    elif ((MAX_PROBES > 0 && probe_count >= MAX_PROBES)); then
      test_status="skipped_max_probes"
    else
      probe_count=$((probe_count + 1))
      printf '[%d/%d] Test %-38s ' "$probe_count" "$total_models" "$model"
      start_ms="$(date +%s%3N 2>/dev/null || date +%s000)"
      retry_count=0
      while :; do
        probe_attempts=$((probe_attempts + 1))
        headers_file="$TMP_DIR/probe-headers-$index.txt"
        set +e
        http_status="$(curl --config "$AUTH_CONFIG" --connect-timeout 15 --max-time "$TIMEOUT" -sS \
          -H 'Content-Type: application/json' --data-binary "@$REQUEST_FILE" \
          -D "$headers_file" -o "$raw_abs" -w '%{http_code}' \
          "$API_ROOT/models/$model:generateContent" 2>"$TMP_DIR/curl-error-$index.txt")"
        curl_exit=$?
        set -e
        if ((curl_exit != 0)) || [[ "$http_status" != "429" && "$http_status" != "503" ]] || ((retry_count >= MAX_RETRIES)); then
          break
        fi

        retry_after="$(awk 'tolower($1) == "retry-after:" {gsub("\r", "", $2); print $2; exit}' "$headers_file" 2>/dev/null || true)"
        api_retry_delay="$(jq -r '[.error.details[]? | select((."@type" // "") | test("RetryInfo")) | .retryDelay] | map(select(. != null)) | first // empty' "$raw_abs" 2>/dev/null || true)"
        if [[ "$retry_after" =~ ^[0-9]+([.][0-9]+)?$ ]]; then
          cooldown="$retry_after"
        elif [[ "$api_retry_delay" =~ ^([0-9]+([.][0-9]+)?)s$ ]]; then
          cooldown="${BASH_REMATCH[1]}"
        elif [[ -n "$retry_after" ]]; then
          retry_epoch="$(http_date_epoch "$retry_after")"
          now_epoch="$(date +%s)"
          if [[ "$retry_epoch" =~ ^[0-9]+$ ]] && ((retry_epoch > now_epoch)); then
            cooldown=$((retry_epoch - now_epoch))
          else
            cooldown=$((2 ** retry_count))
          fi
        else
          cooldown=$((2 ** retry_count))
        fi
        if awk -v delay="$cooldown" -v maximum="$MAX_RETRY_WAIT" 'BEGIN { exit !(delay > maximum) }'; then
          cooldown="$MAX_RETRY_WAIT"
        fi
        retry_count=$((retry_count + 1))
        printf 'HTTP %s, nouvelle tentative %d/%d après %ss\n' "$http_status" "$retry_count" "$MAX_RETRIES" "$cooldown"
        sleep "$cooldown"
      done
      end_ms="$(date +%s%3N 2>/dev/null || date +%s000)"
      duration_ms=$((end_ms - start_ms))
      [[ -s "$raw_abs" ]] || printf '{}' > "$raw_abs"
      curl_error="$(cat "$TMP_DIR/curl-error-$index.txt" 2>/dev/null || true)"
      error_message="$(jq -r '.error.message // empty' "$raw_abs" 2>/dev/null || true)"
      finish_reason="$(jq -r '.candidates[0].finishReason // empty' "$raw_abs" 2>/dev/null || true)"
      sample_text="$(jq -r '[.candidates[]?.content.parts[]?.text? // empty] | join("\\n")' "$raw_abs" 2>/dev/null || true)"
      quota_json="$(jq -c '[.error.details[]? | select((."@type" // "") | test("QuotaFailure")) | .violations[]? | {quotaMetric,quotaId,quotaDimensions,quotaValue,description}]' "$raw_abs" 2>/dev/null || printf '[]')"
      retry_delay="$(jq -r '[.error.details[]? | select((."@type" // "") | test("RetryInfo")) | .retryDelay] | map(select(. != null)) | first // empty' "$raw_abs" 2>/dev/null || true)"
      if ((curl_exit != 0)); then
        if ((curl_exit == 28)); then test_status="timeout"; else test_status="network_error"; fi
      elif [[ "$http_status" == 2* ]]; then
        if [[ -n "$sample_text" ]]; then test_status="success_text"; else test_status="success_no_text"; fi
      elif [[ "$http_status" == "429" ]] || grep -Eqi 'RESOURCE_EXHAUSTED|quota|rate.?limit' <<<"$error_message"; then
        test_status="rate_limited"
      elif [[ "$http_status" == "400" ]]; then
        if grep -Eqi 'Developer instruction is not enabled|not supported for this model|does not support' <<<"$error_message"; then
          test_status="request_incompatible"
        else
          test_status="bad_request"
        fi
      elif [[ "$http_status" == "401" || "$http_status" == "403" ]]; then test_status="access_denied"
      elif [[ "$http_status" == "404" ]]; then test_status="not_found_or_deprecated"
      elif [[ "$http_status" == "503" ]]; then test_status="provider_unavailable"
      elif [[ "$http_status" == 5* ]]; then test_status="provider_error"
      else test_status="http_error"; fi
      printf '%s (HTTP %s, %s ms)\n' "$test_status" "${http_status:-000}" "${duration_ms:-?}"
      sleep "$PAUSE"
    fi
  fi

  # Le statut tarifaire ne signifie pas que la clé a forcément accès au quota Free.
  case "$model" in
    gemini-3.8-flash|gemini-3.5-flash-lite|gemini-3.1-flash-lite) free_status="confirmed_free_tier" ;;
    gemini-4-carbon|gemini-4-neon|gemini-4-argon|gemini-3-pro-image|gemini-3.1-flash-image|gemini-3.1-flash-lite-image) free_status="not_free" ;;
    *) free_status="unknown" ;;
  esac
  priority=50
  case "$model" in
    gemini-3.8-flash) priority=300 ;;
    gemini-3.5-flash-lite) priority=200 ;;
    gemini-3.1-flash-lite) priority=190 ;;
  esac

  jq -cn \
    --arg model "$model" --arg resource "$resource" --arg display "$display" --arg description "$description" \
    --argjson context "${context:-null}" --argjson output "${output:-null}" --argjson methods "$methods" \
    --arg thinking "$thinking" --arg status "$test_status" --arg http "$http_status" \
    --argjson curl_exit "$curl_exit" --argjson duration "${duration_ms:-null}" --argjson attempts "$probe_attempts" \
    --arg err "$error_message" --arg curlerr "$curl_error" --arg finish "$finish_reason" --arg sample "$sample_text" \
    --argjson quota "$quota_json" --arg retry "$retry_delay" --arg free "$free_status" \
    --arg raw "$raw_file" --argjson priority "$priority" \
    '{model:$model,resource_name:$resource,display_name:$display,description:$description,
      input_token_limit:$context,output_token_limit:$output,supported_generation_methods:$methods,
      thinking:(if $thinking=="" then null else ($thinking=="true") end),
      test_status:$status,http_status:(if $http=="" then null else ($http|tonumber? // $http) end),
      curl_exit_code:$curl_exit,duration_ms:$duration,probe_attempts:$attempts,
      error_message:(if $err=="" then null else $err end),
      curl_error:(if $curlerr=="" then null else $curlerr end),
      finish_reason:(if $finish=="" then null else $finish end),sample_text:(if $sample=="" then null else $sample end),
      quota_violations:$quota,retry_delay:(if $retry=="" then null else $retry end),
      free_tier_status:$free,raw_response_file:$raw,nemo_priority:$priority}' >> "$TMP_DIR/results.ndjson"
done < <(jq -c '.[]' "$OUT_DIR/models-list.json")

jq -s 'sort_by(.model)' "$TMP_DIR/results.ndjson" > "$TMP_DIR/all-results.json"
jq '[.[] | select(.test_status=="success_text") | . + {nemo_id:("gemini-" + (.model | sub("^gemini-";"") | gsub("[^A-Za-z0-9]+";"-" ) | ascii_downcase))}] | sort_by(-.nemo_priority, .model)' "$TMP_DIR/all-results.json" > "$TMP_DIR/nemo-candidates.json"

jq -n \
  --arg generated "$(date -Iseconds)" --arg api "$API_ROOT" --arg pricing "$PRICING_URL" --arg docs "$MODELS_DOC_URL" \
  --argjson pages "$page_count" --argjson total "$total_models" --argjson tested "$probe_count" \
  --slurpfile models "$TMP_DIR/all-results.json" --slurpfile candidates "$TMP_DIR/nemo-candidates.json" \
  '{schema_version:2,generated_at:$generated,status:"complete",api_root:$api,
    source_documentation:{models:$docs,pricing:$pricing},
    pricing_catalog_snapshot_date:"2026-11-22",
    pricing_catalog_note:"Free tier status is a catalog-level classification; API access and remaining quota are verified separately by test_status.",
    nemo_capability_notes:{tokenizer:"not_inferred_from_ListModels",request_accounting:"not_inferred_from_ListModels",digest_ratios:"not_inferred_from_ListModels",rpm_tpm:"not_inferred_without_explicit_quota_metadata"},
    pagination:{pages:$pages,total_models:$total},probe_count:$tested,
    summary:($models[0] | group_by(.test_status) | map({status:.[0].test_status,count:length}) | sort_by(.status)),
    models:$models[0],nemo_candidates:$candidates[0]}' > "$OUT_DIR/audit.json"

{
  echo "# Gemini API audit"
  echo
  echo "- Généré : $(date -Iseconds)"
  echo "- Modèles découverts : $total_models"
  echo "- Modèles testés : $probe_count"
  echo "- Source modèles : $MODELS_DOC_URL"
  echo "- Source tarifaire : $PRICING_URL"
  echo
  echo "> \`confirmed_free_tier\` = le catalogue officiel annonce un Free Tier ; cela ne garantit ni accès de la clé ni quota restant."
  echo "> Tokenizer local, surcoûts de requête et ratios digest : non déduits des métadonnées ListModels."
  echo
  echo "## Synthèse"
  echo
  echo '| Statut | Nombre |'
  echo '|---|---:|' 
  jq -r '.summary[] | "| `\(.status)` | \(.count) |"' "$OUT_DIR/audit.json"
  echo
  echo "## Modèles testés"
  echo
  echo '| Modèle | Test | HTTP | Contexte | Sortie | Free Tier |'
  echo '|---|---|---:|---:|---:|---|'
  jq -r '.models[] | "| `\(.model)` | `\(.test_status)` | \(.http_status // "-") | \(.input_token_limit // "-") | \(.output_token_limit // "-") | \(.free_tier_status) |"' "$OUT_DIR/audit.json"
  echo
  echo "## Candidats Nemo (réponse texte vérifiée)"
  echo
  if [[ "$(jq '.nemo_candidates | length' "$OUT_DIR/audit.json")" -eq 0 ]]; then
    echo "Aucun modèle n'a retourné de texte exploitable lors du test."
  else
    echo '| Priorité | Modèle | Contexte | Sortie | Free Tier |'
    echo '|---:|---|---:|---:|---|'
    jq -r '.nemo_candidates[] | "| \(.nemo_priority) | `\(.model)` | \(.input_token_limit // "-") | \(.output_token_limit // "-") | \(.free_tier_status) |"' "$OUT_DIR/audit.json"
  fi
  echo
  echo '## Détails des erreurs'
  echo
  jq -r '.models[] | select(.error_message != null or .curl_error != null) | "### `\(.model)` — `\(.test_status)` (HTTP \(.http_status // "-") )\n\(.error_message // .curl_error)\nQuota : \(.quota_violations|tojson) ; retry : \(.retry_delay // "n/a")\n\nRéponse brute : `\(.raw_response_file)`\n"' "$OUT_DIR/audit.json"
} > "$OUT_DIR/audit.md"

chmod 600 "$OUT_DIR/audit.json" "$OUT_DIR/audit.md" "$OUT_DIR/models-list.json" "$OUT_DIR"/responses/*.json 2>/dev/null || true
printf '\nAudit terminé.\nJSON : %s/audit.json\nMarkdown : %s/audit.md\nModèles bruts : %s/models-list.json\nRéponses brutes : %s/responses/\n' "$OUT_DIR" "$OUT_DIR" "$OUT_DIR" "$OUT_DIR"
printf 'Candidats Nemo testés avec texte : %s\n' "$(jq '.nemo_candidates | length' "$OUT_DIR/audit.json")"
