//! Plan à blanc d'une opération : mêmes décisions que [`AiExecutionEngine::execute`]
//! (calibration, choix One-Shot/Map-Reduce, regroupement et découpage des unités
//! Map), sans appel fournisseur, sans verrou et sans écriture.

use super::*;
use crate::ProviderTokenBudgets;

/// Raison du choix du mode d'exécution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiPlanDecision {
    /// Le prompt complet et la sortie estimée tiennent dans les budgets One-Shot.
    OneShotFits,
    /// Le prompt complet dépasse le budget d'entrée One-Shot ou la fenêtre sûre.
    InputExceedsOneShot,
    /// Le prompt tient, mais la sortie estimée dépasse le budget One-Shot.
    OutputExceedsOneShot,
}

/// Estimation locale d'une requête d'étape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPlannedRequest {
    /// Borne haute des jetons d'entrée (prompt, schéma et enveloppe).
    pub input_tokens_upper_bound: u64,
    pub input_budget: u32,
    /// Sortie estimée, marge d'erreur du contrat modèle incluse.
    pub expected_output_tokens: u64,
    pub output_budget: u32,
    /// Entrée et sortie maximale tiennent dans la fenêtre de contexte sûre.
    pub within_context: bool,
    /// Part de l'entrée payée par les consignes fixes de l'étape (prompt système,
    /// schéma, enveloppe), renvoyées à chaque requête quelle que soit la taille
    /// du contenu. Zéro quand l'étape n'a pas de contenu séparable.
    #[serde(default)]
    pub fixed_overhead_tokens: u64,
}

impl AiPlannedRequest {
    /// La requête respecte la fenêtre sûre et les budgets de l'étape.
    #[must_use]
    pub fn fits(&self) -> bool {
        self.within_context
            && self.input_tokens_upper_bound <= u64::from(self.input_budget)
            && self.expected_output_tokens <= u64::from(self.output_budget)
    }
}

/// Unité Map planifiée, identifiée comme à l'exécution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPlannedMapUnit {
    pub unit_id: String,
    /// Éléments métier regroupés, après découpage éventuel des éléments trop grands.
    pub item_ids: Vec<String>,
    pub request: AiPlannedRequest,
}

/// Estimation de la consolidation. Les groupes Reduce réels sont formés à
/// l'exécution à partir des sorties Map effectivement produites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPlannedReduce {
    pub reduction: AiReduction,
    /// Somme des sorties Map estimées, entrée de la consolidation.
    pub estimated_input_tokens: u64,
    pub input_budget: u32,
    pub max_children: u32,
    /// Nombre minimal de niveaux Reduce modèle au fan-in théorique.
    pub minimum_levels: u32,
}

/// Plan d'exécution calculé sans appel fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiExecutionPlan {
    pub operation_type: String,
    pub semantic_version: String,
    pub provider_profile_id: String,
    pub model: String,
    pub tokenizer_id: String,
    pub tokenizer_uncertainty_percent: u8,
    pub mode: AiExecutionMode,
    pub decision: AiPlanDecision,
    /// Budgets du profil, calibration de sortie comprise.
    pub budgets: ProviderTokenBudgets,
    /// Pourcentage de sortie calibré sur l'usage observé, s'il s'applique.
    pub calibrated_output_percent: Option<u8>,
    pub one_shot: AiPlannedRequest,
    /// Vide en One-Shot.
    pub map_units: Vec<AiPlannedMapUnit>,
    /// Absent en One-Shot.
    pub reduce: Option<AiPlannedReduce>,
}

/// Estime une requête d'étape ; source unique de la décision « tient / ne tient pas ».
pub(super) fn plan_stage_request(
    profile: &ProviderProfile,
    request: &StructuredRequest,
    tokenizer: &mut LocalTokenizer,
    input_budget: u32,
    expected_output_tokens: u64,
) -> Result<AiPlannedRequest, AiError> {
    let (within_context, accounting, _) =
        BudgetEngine::safe_structured_request_with_tokenizer(profile, request, tokenizer)
            .map_err(AiError::Configuration)?;
    Ok(AiPlannedRequest {
        input_tokens_upper_bound: accounting.upper_bound_total_tokens,
        input_budget,
        expected_output_tokens,
        output_budget: request.max_output_tokens,
        within_context,
        fixed_overhead_tokens: 0,
    })
}

/// Estime une requête d'unité Map ou Reduce. Le ratio du profil dimensionne le
/// **contenu** de l'unité (`content` : le prompt utilisateur) ; les instructions
/// fixes de l'étape (prompt système, schéma, enveloppe), payées par chaque unité
/// quelle que soit sa taille, s'ajoutent au budget. Sans cela, un prompt fixe plus grand que le budget
/// rendrait toute unité impossible, même réduite à quelques mots. Le budget
/// d'une unité ne dépasse celui d'une requête One-Shot que si les instructions
/// fixes l'exigent, et jamais la fenêtre d'entrée sûre du modèle.
pub(super) fn plan_content_stage_request(
    profile: &ProviderProfile,
    request: &StructuredRequest,
    tokenizer: &mut LocalTokenizer,
    content: &str,
    content_budget: u32,
    expected_output_tokens: u64,
) -> Result<AiPlannedRequest, AiError> {
    let planned =
        plan_stage_request(profile, request, tokenizer, content_budget, expected_output_tokens)?;
    let content_tokens =
        tokenizer.count_text(profile, content).map_err(AiError::Configuration)?.upper_bound;
    let fixed_overhead = planned.input_tokens_upper_bound.saturating_sub(content_tokens);
    let one_shot = profile
        .token_budgets()
        .map_err(|error| AiError::Configuration(error.to_string()))?
        .single_shot_input_tokens
        .max(content_budget);
    // Quand les consignes fixes dépassent à elles seules le budget One-Shot, la
    // vraie limite d'une unité est la fenêtre d'entrée sûre du modèle.
    let safe_window = BudgetEngine::usable(profile)
        .map_err(AiError::Configuration)?
        .safe_input_tokens
        .saturating_sub(request.max_output_tokens);
    let ceiling = one_shot.max(safe_window);
    let budget = u64::from(content_budget).saturating_add(fixed_overhead).min(u64::from(ceiling));
    Ok(AiPlannedRequest {
        input_budget: u32::try_from(budget).unwrap_or(ceiling),
        fixed_overhead_tokens: fixed_overhead,
        ..planned
    })
}

/// Appels Reduce minimaux pour consolider `units` résultats par groupes de
/// `max_children` au plus : somme, sur chaque niveau, des groupes à former
/// jusqu'à ce qu'il ne reste qu'un résultat. Zéro pour zéro ou une unité.
fn minimum_reduce_calls(units: usize, max_children: u32) -> u64 {
    let fan_in = usize::try_from(max_children.max(2)).unwrap_or(usize::MAX);
    let mut remaining = units;
    let mut calls = 0_u64;
    while remaining > 1 {
        remaining = remaining.div_ceil(fan_in);
        calls = calls.saturating_add(u64::try_from(remaining).unwrap_or(u64::MAX));
    }
    calls
}

/// Niveaux Reduce minimaux pour consolider `units` résultats par groupes de
/// `max_children` au plus.
fn minimum_reduce_levels(units: usize, max_children: u32) -> u32 {
    let fan_in = usize::try_from(max_children.max(2)).unwrap_or(usize::MAX);
    let mut remaining = units;
    let mut levels = 0_u32;
    while remaining > 1 {
        remaining = remaining.div_ceil(fan_in);
        levels = levels.saturating_add(1);
    }
    levels
}

impl AiExecutionPlan {
    /// Nombre d'appels fournisseur planifiés : un en One-Shot ; en Map/Reduce,
    /// une requête par unité Map plus, si la consolidation passe par le modèle,
    /// le nombre minimal d'appels Reduce. Borne basse : les nouvelles tentatives
    /// et les profils de secours ne sont pas comptés.
    #[must_use]
    pub fn planned_calls(&self) -> u64 {
        let (map, reduce) = self.map_and_reduce_calls();
        map.saturating_add(reduce).max(1)
    }

    /// Appels des unités Map et appels Reduce planifiés ; `(1, 0)` en One-Shot.
    #[must_use]
    pub fn map_and_reduce_calls(&self) -> (u64, u64) {
        if self.mode == AiExecutionMode::OneShot {
            return (1, 0);
        }
        let map = u64::try_from(self.map_units.len()).unwrap_or(u64::MAX);
        let reduce = match &self.reduce {
            Some(reduce) if reduce.reduction == AiReduction::Model => {
                minimum_reduce_calls(self.map_units.len(), reduce.max_children)
            }
            _ => 0,
        };
        (map, reduce)
    }

    /// Jetons d'entrée planifiés (bornes hautes) : la requête One-Shot, ou les
    /// unités Map plus, pour une consolidation par le modèle, la sortie Map
    /// estimée renvoyée à chaque niveau Reduce.
    #[must_use]
    pub fn planned_input_tokens(&self) -> u64 {
        if self.mode == AiExecutionMode::OneShot {
            return self.one_shot.input_tokens_upper_bound;
        }
        let map = self
            .map_units
            .iter()
            .fold(0_u64, |total, unit| total.saturating_add(unit.request.input_tokens_upper_bound));
        let reduce = match &self.reduce {
            Some(reduce) if reduce.reduction == AiReduction::Model => reduce
                .estimated_input_tokens
                .saturating_mul(u64::from(reduce.minimum_levels.max(1)))
                .saturating_mul(u64::from(self.map_units.len() > 1)),
            _ => 0,
        };
        map.saturating_add(reduce)
    }

    /// Part, en pourcents, des consignes fixes dans la plus grande requête Map ;
    /// `None` en One-Shot. Une part élevée signifie que chaque appel renvoie
    /// surtout les consignes de Nemo et peu de sources.
    #[must_use]
    pub fn fixed_instruction_percent(&self) -> Option<u8> {
        let largest = self
            .map_units
            .iter()
            .map(|unit| unit.request)
            .max_by_key(|request| request.input_tokens_upper_bound)?;
        if largest.input_tokens_upper_bound == 0 {
            return None;
        }
        let percent = largest
            .fixed_overhead_tokens
            .saturating_mul(100)
            .checked_div(largest.input_tokens_upper_bound)?
            .min(100);
        u8::try_from(percent).ok()
    }
}

impl AiExecutionEngine {
    /// Calcule le plan qu'appliquerait [`Self::execute`] à ces entrées : aucun
    /// appel fournisseur, aucune opération créée, aucune écriture.
    pub fn plan(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        input: &Value,
    ) -> Result<AiExecutionPlan, AiError> {
        if strategy.operation_type().trim().is_empty() {
            return Err(AiError::Strategy("operation_type ne peut pas être vide".to_owned()));
        }
        if strategy.semantic_version().trim().is_empty() {
            return Err(AiError::Strategy("semantic_version ne peut pas être vide".to_owned()));
        }
        // Même calibration qu'une nouvelle opération.
        let calibrated_output_percent = self.calibrated_output_percent(profile, strategy)?;
        let calibrated_profile = calibrated_output_percent.map(|percent| {
            let mut calibrated = profile.clone();
            let estimation = &mut calibrated.model_contract.output_estimation;
            estimation.expected_output_percent_of_input =
                estimation.expected_output_percent_of_input.max(percent);
            calibrated
        });
        let profile = calibrated_profile.as_ref().unwrap_or(profile);
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let mut tokenizer = LocalTokenizer::new();

        let one_shot_template = strategy.build_one_shot(input)?;
        let expected_one_shot_output = estimate_one_shot_output(
            profile,
            strategy,
            output_estimation_input(&one_shot_template),
            &mut tokenizer,
        )?;
        let one_shot_request =
            one_shot_template.into_request(profile, budgets.single_shot_output_tokens);
        let one_shot = plan_stage_request(
            profile,
            &one_shot_request,
            &mut tokenizer,
            budgets.single_shot_input_tokens,
            expected_one_shot_output,
        )?;
        let mut plan = AiExecutionPlan {
            operation_type: strategy.operation_type().to_owned(),
            semantic_version: strategy.semantic_version().to_owned(),
            provider_profile_id: profile.id.clone(),
            model: profile.model.clone(),
            tokenizer_id: profile.tokenizer_id(),
            tokenizer_uncertainty_percent: profile.model_contract.tokenizer.uncertainty_percent,
            mode: AiExecutionMode::OneShot,
            decision: AiPlanDecision::OneShotFits,
            budgets,
            calibrated_output_percent,
            one_shot,
            map_units: Vec::new(),
            reduce: None,
        };
        if one_shot.fits() {
            return Ok(plan);
        }
        plan.mode = AiExecutionMode::MapReduce;
        plan.decision = if !one_shot.within_context
            || one_shot.input_tokens_upper_bound > u64::from(one_shot.input_budget)
        {
            AiPlanDecision::InputExceedsOneShot
        } else {
            AiPlanDecision::OutputExceedsOneShot
        };
        let items = strategy.map_items(input)?;
        if items.is_empty() {
            return Err(AiError::Strategy(
                "map_items doit retourner au moins un élément lorsque le One-Shot ne tient pas"
                    .to_owned(),
            ));
        }
        let batches = self.pack_map_items(
            profile,
            strategy,
            &items,
            budgets.map_input_tokens,
            budgets.map_output_tokens,
        )?;
        let mut estimated_map_output = 0_u64;
        for batch in &batches {
            let unit_id = content_unit_id("map", batch.iter().map(|item| item.id.as_str()))?;
            let template = strategy.build_map(batch)?;
            let estimation_input = output_estimation_input(&template).to_owned();
            let unit_content = template.user_prompt.clone();
            let request = template.into_request(profile, budgets.map_output_tokens);
            let expected_output =
                estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
            estimated_map_output = estimated_map_output.saturating_add(expected_output);
            plan.map_units.push(AiPlannedMapUnit {
                unit_id,
                item_ids: batch.iter().map(|item| item.id.clone()).collect(),
                request: plan_content_stage_request(
                    profile,
                    &request,
                    &mut tokenizer,
                    &unit_content,
                    budgets.map_input_tokens,
                    expected_output,
                )?,
            });
        }
        let reduction = strategy.reduction();
        plan.reduce = Some(AiPlannedReduce {
            reduction,
            estimated_input_tokens: estimated_map_output,
            input_budget: budgets.reduce_input_tokens,
            max_children: budgets.reduce_max_children,
            minimum_levels: match reduction {
                AiReduction::Model => {
                    minimum_reduce_levels(plan.map_units.len(), budgets.reduce_max_children)
                }
                AiReduction::Local => 0,
            },
        });
        Ok(plan)
    }
}

impl AiRoute<'_> {
    /// Plan à blanc de la route : profil principal et calibration du moteur.
    pub fn plan(
        &self,
        strategy: &dyn AiOperationStrategy,
        input: &Value,
    ) -> Result<AiExecutionPlan, AiError> {
        self.execution.plan(self.profile, strategy, input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimum_reduce_levels_follow_the_fan_in() {
        assert_eq!(minimum_reduce_levels(0, 4), 0);
        assert_eq!(minimum_reduce_levels(1, 4), 0);
        assert_eq!(minimum_reduce_levels(2, 4), 1);
        assert_eq!(minimum_reduce_levels(4, 4), 1);
        assert_eq!(minimum_reduce_levels(5, 4), 2);
        assert_eq!(minimum_reduce_levels(17, 4), 3);
        // Un fan-in inférieur à deux ne peut pas converger : il est relevé à deux.
        assert_eq!(minimum_reduce_levels(4, 1), 2);
    }

    #[test]
    fn minimum_reduce_calls_sum_the_groups_of_every_level() {
        assert_eq!(minimum_reduce_calls(0, 4), 0);
        assert_eq!(minimum_reduce_calls(1, 4), 0);
        assert_eq!(minimum_reduce_calls(2, 4), 1);
        assert_eq!(minimum_reduce_calls(5, 4), 3);
        // 17 résultats : 5 groupes, puis 2, puis 1.
        assert_eq!(minimum_reduce_calls(17, 4), 8);
        assert_eq!(minimum_reduce_calls(4, 1), minimum_reduce_calls(4, 2));
    }

    fn request(input: u64, fixed: u64) -> AiPlannedRequest {
        AiPlannedRequest {
            input_tokens_upper_bound: input,
            input_budget: 1_000,
            expected_output_tokens: 100,
            output_budget: 400,
            within_context: true,
            fixed_overhead_tokens: fixed,
        }
    }

    fn plan(units: usize, reduction: AiReduction) -> Result<AiExecutionPlan, AiError> {
        let mut profile = ProviderProfile::new(
            "plan".to_owned(),
            crate::ProviderKind::Ollama,
            "model".to_owned(),
        );
        profile.max_context_tokens = Some(32_768);
        profile.max_supported_output_tokens = Some(4_096);
        let budgets =
            profile.token_budgets().map_err(|error| AiError::Configuration(error.to_string()))?;
        let one_shot = request(5_000, 0);
        Ok(AiExecutionPlan {
            operation_type: "digest".to_owned(),
            semantic_version: "v1".to_owned(),
            provider_profile_id: "plan".to_owned(),
            model: "model".to_owned(),
            tokenizer_id: "t".to_owned(),
            tokenizer_uncertainty_percent: 10,
            mode: if units == 0 { AiExecutionMode::OneShot } else { AiExecutionMode::MapReduce },
            decision: AiPlanDecision::InputExceedsOneShot,
            budgets,
            calibrated_output_percent: None,
            one_shot,
            map_units: (0..units)
                .map(|index| AiPlannedMapUnit {
                    unit_id: format!("map-{index}"),
                    item_ids: vec![format!("item-{index}")],
                    request: request(800, 300),
                })
                .collect(),
            reduce: (units > 0).then_some(AiPlannedReduce {
                reduction,
                estimated_input_tokens: 2_000,
                input_budget: 4_000,
                max_children: 4,
                minimum_levels: minimum_reduce_levels(units, 4),
            }),
        })
    }

    #[test]
    fn a_one_shot_plan_is_one_call_over_its_request() -> Result<(), AiError> {
        let plan = plan(0, AiReduction::Model)?;
        assert_eq!(plan.planned_calls(), 1);
        assert_eq!(plan.planned_input_tokens(), 5_000);
        assert_eq!(plan.fixed_instruction_percent(), None);
        Ok(())
    }

    #[test]
    fn a_model_reduction_adds_its_calls_and_input() -> Result<(), AiError> {
        let plan = plan(17, AiReduction::Model)?;
        assert_eq!(plan.map_and_reduce_calls(), (17, 8));
        assert_eq!(plan.planned_calls(), 25);
        // 17 unités de 800 jetons, puis 3 niveaux relisant 2 000 jetons.
        assert_eq!(plan.planned_input_tokens(), 17 * 800 + 3 * 2_000);
        Ok(())
    }

    #[test]
    fn a_local_reduction_costs_no_call_and_no_input() -> Result<(), AiError> {
        let plan = plan(17, AiReduction::Local)?;
        assert_eq!(plan.map_and_reduce_calls(), (17, 0));
        assert_eq!(plan.planned_input_tokens(), 17 * 800);
        Ok(())
    }

    #[test]
    fn a_single_map_unit_has_no_reduce_call() -> Result<(), AiError> {
        let plan = plan(1, AiReduction::Model)?;
        assert_eq!(plan.planned_calls(), 1);
        assert_eq!(plan.planned_input_tokens(), 800);
        Ok(())
    }

    #[test]
    fn the_fixed_instruction_share_is_read_on_the_largest_request() -> Result<(), AiError> {
        let mut plan = plan(3, AiReduction::Local)?;
        // 300 jetons fixes sur 800 : 37 %.
        assert_eq!(plan.fixed_instruction_percent(), Some(37));
        plan.map_units[1].request = request(1_000, 510);
        assert_eq!(plan.fixed_instruction_percent(), Some(51));
        plan.map_units[1].request = request(1_000, 490);
        assert_eq!(plan.fixed_instruction_percent(), Some(49));
        Ok(())
    }
}
