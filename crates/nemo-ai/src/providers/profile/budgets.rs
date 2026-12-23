//! Calcul des budgets de tokens d'un profil à partir de son contrat de modèle.
use super::*;

impl ProviderProfile {
    /// Conseil de la commande qui déclare les limites manquantes, selon le type : `refresh` ne
    /// sert que là où le fournisseur publie ses limites, et Ollama déclare sa fenêtre à part.
    ///
    /// Les commandes citées portent l'identifiant de ce profil : elles se copient telles quelles.
    #[must_use]
    pub fn declare_limits_advice(&self) -> String {
        const DECLARE: &str = "`nemo config providers set-model-limits <profil> --max-context-tokens <n> --max-output-capacity-tokens <n>`";
        let advice = if self.kind.publishes_refreshable_limits() {
            format!(
                "lis-le avec `nemo config providers refresh --profile <profil> --no-probe` ou déclare-le avec {DECLARE}"
            )
        } else if self.kind == ProviderKind::Ollama {
            format!(
                "déclare la fenêtre de contexte avec `nemo config providers set-context-limit <profil> --tokens <n>` et les autres limites avec {DECLARE}"
            )
        } else {
            format!("déclare-le avec {DECLARE}")
        };
        // Un identifiant sûr pour un shell se copie tel quel ; sinon le conseil garde son
        // emplacement `<profil>` plutôt que de citer une commande mal formée.
        let safe = !self.id.is_empty()
            && self.id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
        if safe { advice.replace("<profil>", &self.id) } else { advice }
    }

    /// Erreur d'une limite que le profil ne déclare pas (`max_context_tokens`…), avec la
    /// commande qui la déclare.
    pub(crate) fn missing_limit_error(&self, field: &str) -> String {
        format!(
            "le profil `{}` doit déclarer {field} pour utiliser le moteur IA ; {}",
            self.id,
            self.declare_limits_advice()
        )
    }

    #[must_use]
    pub fn tokenizer_id(&self) -> String {
        let tokenizer = &self.model_contract.tokenizer;
        match tokenizer.backend {
            ProviderTokenizerBackend::ProviderEstimate
            | ProviderTokenizerBackend::ProviderReported => {
                self.token_budget_ratios.token_estimator_id()
            }
            ProviderTokenizerBackend::Tiktoken => {
                format!("tiktoken_v1:{}", tokenizer.encoding.as_deref().unwrap_or("unknown"))
            }
            ProviderTokenizerBackend::HuggingFace => {
                format!("huggingface_v1:{}", tokenizer.sha256.as_deref().unwrap_or("unknown"))
            }
            ProviderTokenizerBackend::SentencePiece => {
                format!("sentencepiece_v1:{}", tokenizer.sha256.as_deref().unwrap_or("unknown"))
            }
        }
    }

    /// Les limites en cause dans un refus de budget, chacune avec l'option qui la règle.
    fn limits_summary(&self, context: u32, output: u32) -> String {
        let contract = &self.model_contract;
        format!(
            "--max-context-tokens {context}, --max-output-capacity-tokens {output}, --context-utilization-percent {}, --output-utilization-percent {}, --context-safety-reserve-tokens {}, --output-safety-reserve-tokens {}",
            contract.context_utilization_percent,
            contract.output_utilization_percent,
            contract.context_safety_reserve_tokens,
            contract.output_safety_reserve_tokens
        )
    }

    /// Calcule les budgets de tous les modes depuis les capacités et ratios du profil.
    /// La même fonction est utilisée quel que soit le fournisseur ou protocole.
    pub fn token_budgets(&self) -> Result<ProviderTokenBudgets, ProviderConfigError> {
        self.token_budget_ratios.validate()?;
        self.model_contract.validate()?;
        let context = self.max_context_tokens.ok_or_else(|| {
            ProviderConfigError::Invalid(self.missing_limit_error("max_context_tokens"))
        })?;
        let output = self.max_supported_output_tokens.ok_or_else(|| {
            ProviderConfigError::Invalid(self.missing_limit_error("max_supported_output_tokens"))
        })?;
        let ratios = &self.token_budget_ratios;
        let contract = &self.model_contract;
        let input_capacity = self.max_input_tokens.unwrap_or(context).min(context);
        let context_overhead = context / ratios.context_overhead_divisor;
        let context_window_usable = percent_of(context, contract.context_utilization_percent)
            .saturating_sub(contract.context_safety_reserve_tokens)
            .saturating_sub(context_overhead);
        let input_usable = percent_of(input_capacity, contract.context_utilization_percent)
            .min(context_window_usable);
        let output_usable = percent_of(output, contract.output_utilization_percent)
            .saturating_sub(contract.output_safety_reserve_tokens);
        let accounting = &contract.request_accounting;
        let request_overhead = accounting
            .fixed_overhead_tokens
            .saturating_add(accounting.per_message_overhead_tokens)
            .saturating_add(accounting.per_tool_overhead_tokens);
        let output_policy = &contract.output_estimation;

        // Les pourcentages du contrat modèle et les diviseurs du profil sont deux
        // plafonds indépendants : le budget actif retient toujours le plus prudent.
        let output_budget = |percentage: u8, divisor: u32| {
            percent_of(output_usable, percentage).min(output_usable / divisor).max(1)
        };
        let single_output = output_budget(
            output_policy.single_shot_output_percent,
            ratios.single_shot_output_capacity_divisor,
        );
        let map_output =
            output_budget(output_policy.map_output_percent, ratios.map_output_capacity_divisor);
        let reduce_output = output_budget(
            output_policy.reduce_output_percent,
            ratios.reduce_output_capacity_divisor,
        );

        let shared_context = contract.context_accounting == ProviderContextAccounting::SharedWindow;
        let input_budget = |divisor: u32, reserved_output: u32| {
            let ratio_limit = input_usable.saturating_sub(request_overhead) / divisor;
            if shared_context {
                ratio_limit.min(
                    context_window_usable
                        .saturating_sub(request_overhead)
                        .saturating_sub(reserved_output),
                )
            } else {
                ratio_limit
            }
        };
        let single_input = input_budget(ratios.single_shot_input_context_divisor, single_output);
        let map_input = input_budget(ratios.map_input_context_divisor, map_output);
        let reduce_input = input_budget(ratios.reduce_input_context_divisor, reduce_output);

        if [single_input, single_output, map_input, map_output, reduce_input, reduce_output]
            .into_iter()
            .any(|budget| budget == 0)
        {
            return Err(ProviderConfigError::Invalid(format!(
                "les limites du profil `{}` produisent un budget nul ({}) ; augmente --max-context-tokens ou --max-output-capacity-tokens, ou baisse les réserves et les ratios, avec `nemo config providers set-model-limits` ou `nemo config providers set-budget-ratios`",
                self.id,
                self.limits_summary(context, output)
            )));
        }

        // Le plafond de retry est borné par la sortie exploitable et, lorsque
        // entrée/sortie partagent la fenêtre, par le contexte restant après l'entrée.
        let output_retry_cap = |input: u32| {
            if shared_context {
                output_usable.min(
                    context_window_usable.saturating_sub(request_overhead).saturating_sub(input),
                )
            } else {
                output_usable
            }
        };
        let single_shot_output_retry_cap = output_retry_cap(single_input);
        let map_output_retry_cap = output_retry_cap(map_input);
        let reduce_output_retry_cap = output_retry_cap(reduce_input);
        if single_output > single_shot_output_retry_cap
            || map_output > map_output_retry_cap
            || reduce_output > reduce_output_retry_cap
        {
            return Err(ProviderConfigError::Invalid(format!(
                "les limites du profil `{}` ne permettent pas de respecter les budgets d'entrée et de sortie configurés ({}) ; augmente --max-output-capacity-tokens ou --max-context-tokens, ou baisse les réserves, avec `nemo config providers set-model-limits`",
                self.id,
                self.limits_summary(context, output)
            )));
        }
        // Le fan-in théorique compare la profondeur d'entrée Reduce à celle de
        // Map, puis applique les facteurs d'équilibrage configurés. Les ratios
        // sont évalués en u64 pour éviter tout débordement avant conversion.
        let reduce_fan_in = u64::from(ratios.map_input_context_divisor)
            .saturating_mul(u64::from(ratios.reduce_fan_in_multiplier))
            / u64::from(ratios.reduce_input_context_divisor)
            / u64::from(ratios.reduce_fan_in_divisor);
        let reduce_max_children = u32::try_from(reduce_fan_in).unwrap_or(u32::MAX).max(2);

        Ok(ProviderTokenBudgets {
            single_shot_input_tokens: single_input,
            single_shot_output_tokens: single_output,
            single_shot_output_retry_cap,
            map_input_tokens: map_input,
            map_output_tokens: map_output,
            reduce_input_tokens: reduce_input,
            reduce_output_tokens: reduce_output,
            max_supported_output_tokens: output,
            map_output_retry_cap,
            reduce_output_retry_cap,
            reduce_max_children,
            output_escalation_multiplier: output_policy.output_escalation_multiplier,
        })
    }
}
