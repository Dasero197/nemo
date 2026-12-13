//! Regroupement des unités et des résultats en requêtes tenant dans les fenêtres du modèle.
use super::*;

pub(super) fn work_item_content_size(item: &AiWorkItem) -> Result<usize, AiError> {
    serde_json::to_vec(&(&item.payload, &item.provenance))
        .map(|serialized| serialized.len())
        .map_err(|error| {
            AiError::Strategy(format!(
                "impossible de mesurer le contenu de l'unité `{}` : {error}",
                item.id
            ))
        })
}

/// Calcule un fan-in strictement plus petit après une troncature Reduce.
/// Deux enfants constituent le minimum permettant de réduire l'arbre ; une
/// paire qui reste tronquée produit donc une erreur explicite plutôt qu'une
/// boucle de replanification sans progrès.
pub(super) fn shrink_reduce_fan_in(
    current_max_children: usize,
    failed_group_size: usize,
    shrink_percent: u8,
) -> Option<usize> {
    if shrink_percent == 0 || failed_group_size <= 2 {
        return None;
    }
    let shrink_count =
        failed_group_size.saturating_mul(usize::from(shrink_percent)).div_ceil(100).max(1);
    let next_max_children = failed_group_size.saturating_sub(shrink_count).max(2);
    (next_max_children < failed_group_size && next_max_children < current_max_children)
        .then_some(next_max_children)
}

/// Identifiant d'unité dérivé des identifiants de ses entrées : un lot inchangé
/// garde le même identifiant (et donc son checkpoint) même si des unités sont
/// insérées ou retirées ailleurs dans l'opération.
pub(super) fn content_unit_id<'a>(
    prefix: &str,
    ids: impl Iterator<Item = &'a str>,
) -> Result<String, AiError> {
    let ids = ids.collect::<Vec<_>>();
    let digest = fingerprint(&ids)?;
    let short = digest.get(..16).unwrap_or(&digest);
    Ok(format!("{prefix}-{short}"))
}

impl AiExecutionEngine {
    pub(super) fn pack_map_items(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiWorkItem],
        input_budget: u32,
        output_budget: u32,
    ) -> Result<Vec<Vec<AiWorkItem>>, AiError> {
        let mut batches = Vec::new();
        let mut current: Vec<AiWorkItem> = Vec::new();
        let mut tokenizer = LocalTokenizer::new();
        let mut reserved_ids = HashSet::with_capacity(source.len());
        for item in source {
            if item.id.trim().is_empty() || !reserved_ids.insert(item.id.clone()) {
                return Err(AiError::Strategy(
                    "les unités Map doivent avoir des identifiants non vides et uniques".to_owned(),
                ));
            }
        }
        let mut pending: Vec<AiWorkItem> = source.to_vec();
        let mut cursor = 0;
        while cursor < pending.len() {
            let item = pending[cursor].clone();
            let mut candidate = current.clone();
            candidate.push(item.clone());
            let template = strategy.build_map(&candidate)?;
            let estimation_input = output_estimation_input(&template).to_owned();
            let unit_content = template.user_prompt.clone();
            let request = template.into_request(profile, output_budget);
            let expected_output =
                estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
            if planning::plan_content_stage_request(
                profile,
                &request,
                &mut tokenizer,
                &unit_content,
                input_budget,
                expected_output,
            )?
            .fits()
            {
                current = candidate;
                cursor += 1;
                continue;
            }
            if !current.is_empty() {
                batches.push(std::mem::take(&mut current));
                continue;
            }
            if let Some(mut split) = strategy.split_oversized_item(&item)? {
                let original_content_size = work_item_content_size(&item)?;
                reserved_ids.remove(&item.id);
                if split.len() < 2 {
                    return Err(AiError::Strategy(format!(
                        "le découpage métier de `{}` doit produire au moins deux éléments",
                        item.id
                    )));
                }
                for part in &split {
                    if part.id.trim().is_empty()
                        || part.id == item.id
                        || !reserved_ids.insert(part.id.clone())
                    {
                        return Err(AiError::Strategy(format!(
                            "le découpage métier de `{}` doit produire des identifiants non vides, uniques et nouveaux",
                            item.id
                        )));
                    }
                    let part_content_size = work_item_content_size(part)?;
                    if part_content_size >= original_content_size {
                        return Err(AiError::Strategy(format!(
                            "le découpage métier de `{}` ne réduit pas strictement la taille du contenu ; la subdivision doit progresser à chaque niveau",
                            item.id
                        )));
                    }
                }
                drop(pending.splice(cursor..=cursor, split.drain(..)));
                continue;
            }
            // Élément indivisible trop gros pour le budget nominal : il passe seul
            // dans une unité si la fenêtre sûre du modèle le contient (entrée,
            // et sortie jusqu'au plafond que l'escalade atteint de toute façon).
            if self.fits_alone_in_safe_window(
                profile,
                strategy,
                &item,
                input_budget,
                output_budget,
            )? {
                tracing::info!(
                    item = %item.id,
                    nominal_input_budget = input_budget,
                    "Map : élément indivisible hors budget nominal ; unité seule dans la fenêtre sûre du modèle"
                );
                batches.push(vec![item]);
                cursor += 1;
                continue;
            }
            return Err(AiError::CannotReduce(format!(
                "l'élément `{}` ne tient pas dans la fenêtre sûre du modèle et la stratégie métier ne sait pas le subdiviser",
                item.id
            )));
        }
        if !current.is_empty() {
            batches.push(current);
        }
        Ok(batches)
    }

    pub(super) fn fits_alone_in_safe_window(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        item: &AiWorkItem,
        input_budget: u32,
        output_budget: u32,
    ) -> Result<bool, AiError> {
        let usable =
            crate::adaptive::BudgetEngine::usable(profile).map_err(AiError::Configuration)?;
        let relaxed_input = usable.safe_input_tokens.max(input_budget);
        let relaxed_output = usable.safe_output_tokens.max(output_budget);
        let mut tokenizer = LocalTokenizer::new();
        let template = strategy.build_map(std::slice::from_ref(item))?;
        let estimation_input = output_estimation_input(&template).to_owned();
        let unit_content = template.user_prompt.clone();
        let request = template.into_request(profile, relaxed_output);
        let expected_output =
            estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
        Ok(planning::plan_content_stage_request(
            profile,
            &request,
            &mut tokenizer,
            &unit_content,
            relaxed_input,
            expected_output,
        )?
        .fits())
    }

    /// Regroupe un niveau Reduce au budget nominal. Si aucun regroupement ne
    /// réduit le nombre de résultats (sorties Reduce peu compressées, niveau de
    /// détail élevé), le niveau est replanifié dans la fenêtre d'entrée sûre du
    /// modèle, qui reste la vraie limite ; l'appelant échoue seulement si elle
    /// ne suffit pas non plus.
    pub(super) fn pack_reduce_level(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        children: &[AiStageResult],
        input_budget: u32,
        output_budget: u32,
        max_children: usize,
    ) -> Result<Vec<Vec<AiStageResult>>, AiError> {
        // Au budget nominal, un résultat trop gros pour tenir seul est une impasse
        // au même titre qu'un niveau qui ne regroupe rien : on retente dans la
        // fenêtre sûre du modèle avant d'abandonner.
        let strict = match self.pack_reduce_children(
            profile,
            strategy,
            children,
            input_budget,
            output_budget,
            max_children,
        ) {
            Ok(groups) if groups.len() < children.len() => return Ok(groups),
            Ok(groups) => Ok(groups),
            Err(AiError::CannotReduce(reason)) => Err(AiError::CannotReduce(reason)),
            Err(other) => return Err(other),
        };
        // Relâchement sur les deux axes : l'entrée jusqu'à la fenêtre sûre du
        // modèle, la sortie jusqu'au plafond que l'escalade atteint de toute façon
        // à l'exécution. Une Reduce détaillée rend presque autant qu'elle reçoit :
        // sans le second, la sortie attendue bloque même quand l'entrée tient.
        let usable =
            crate::adaptive::BudgetEngine::usable(profile).map_err(AiError::Configuration)?;
        let relaxed_input = usable.safe_input_tokens.max(input_budget);
        let relaxed_output = usable.safe_output_tokens.max(output_budget);
        if relaxed_input == input_budget && relaxed_output == output_budget {
            return strict;
        }
        tracing::info!(
            nominal_input_budget = input_budget,
            relaxed_input_budget = relaxed_input,
            nominal_output_budget = output_budget,
            relaxed_output_budget = relaxed_output,
            "Reduce : regroupement impossible au budget nominal ; fenêtre sûre du modèle utilisée"
        );
        self.pack_reduce_children(
            profile,
            strategy,
            children,
            relaxed_input,
            relaxed_output,
            max_children,
        )
    }

    pub(super) fn pack_reduce_children(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiStageResult],
        input_budget: u32,
        output_budget: u32,
        max_children: usize,
    ) -> Result<Vec<Vec<AiStageResult>>, AiError> {
        let mut groups = Vec::new();
        let mut current: Vec<AiStageResult> = Vec::new();
        let mut tokenizer = LocalTokenizer::new();
        for child in source {
            let mut candidate = current.clone();
            candidate.push(child.clone());
            let within_fan_in = candidate.len() <= max_children;
            let template = strategy.build_reduce(&candidate)?;
            let estimation_input = output_estimation_input(&template).to_owned();
            let unit_content = template.user_prompt.clone();
            let request = template.into_request(profile, output_budget);
            let expected_output =
                estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
            if within_fan_in
                && planning::plan_content_stage_request(
                    profile,
                    &request,
                    &mut tokenizer,
                    &unit_content,
                    input_budget,
                    expected_output,
                )?
                .fits()
            {
                current = candidate;
            } else if current.is_empty() {
                return Err(AiError::CannotReduce(format!(
                    "le résultat `{}` ne tient pas dans le budget Reduce",
                    child.id
                )));
            } else {
                groups.push(std::mem::take(&mut current));
                let single = vec![child.clone()];
                let template = strategy.build_reduce(&single)?;
                let estimation_input = output_estimation_input(&template).to_owned();
                let unit_content = template.user_prompt.clone();
                let request = template.into_request(profile, output_budget);
                let expected_output =
                    estimate_output_by_percent(profile, &estimation_input, &mut tokenizer)?;
                if !planning::plan_content_stage_request(
                    profile,
                    &request,
                    &mut tokenizer,
                    &unit_content,
                    input_budget,
                    expected_output,
                )?
                .fits()
                {
                    return Err(AiError::CannotReduce(format!(
                        "le résultat `{}` ne tient pas seul dans le budget Reduce",
                        child.id
                    )));
                }
                current = single;
            }
        }
        if !current.is_empty() {
            groups.push(current);
        }
        Ok(groups)
    }
}
