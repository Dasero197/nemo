//! Regroupement des unités et des résultats en requêtes tenant dans les fenêtres du modèle.
use super::*;

/// Place minimale (en jetons) qu'une unité Map doit laisser au contenu au-delà
/// de ses consignes fixes ; en dessous, le plan dégénère en milliers d'unités
/// de quelques octets.
const MIN_USEFUL_UNIT_CONTENT_TOKENS: u64 = 128;

/// Nombre maximal de regroupements d'essai pour vérifier la fenêtre suggérée.
const MAX_WINDOW_PROBES: u32 = 12;

/// Empreinte du contenu d'un élément (charge utile et provenance), pour
/// distinguer deux éléments de même identifiant.
fn work_item_content_hash(item: &AiWorkItem) -> Result<u64, AiError> {
    use std::hash::{Hash, Hasher};
    let serialized = serde_json::to_vec(&(&item.payload, &item.provenance)).map_err(|error| {
        AiError::Strategy(format!(
            "impossible de mesurer le contenu de l'unité `{}` : {error}",
            item.id
        ))
    })?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serialized.hash(&mut hasher);
    Ok(hasher.finish())
}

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
        self.pack_map_items_suggesting(
            profile,
            strategy,
            source,
            input_budget,
            output_budget,
            Some(source),
        )
    }

    /// Regroupe les unités Map. `suggest_for` porte les éléments sur lesquels une
    /// fenêtre de remplacement est vérifiée quand la fenêtre actuelle est
    /// refusée ; `None` désactive la suggestion (vérification d'une candidate).
    fn pack_map_items_suggesting(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiWorkItem],
        input_budget: u32,
        output_budget: u32,
        suggest_for: Option<&[AiWorkItem]>,
    ) -> Result<Vec<Vec<AiWorkItem>>, AiError> {
        let mut batches = Vec::new();
        let mut current: Vec<AiWorkItem> = Vec::new();
        let mut tokenizer = LocalTokenizer::new();
        let mut reserved_ids = HashMap::<String, u64>::with_capacity(source.len());
        for item in source {
            if item.id.trim().is_empty()
                || reserved_ids.insert(item.id.clone(), work_item_content_hash(item)?).is_some()
            {
                return Err(AiError::Strategy(
                    "les unités Map doivent avoir des identifiants non vides et uniques".to_owned(),
                ));
            }
        }
        // Les consignes fixes sont les mêmes pour toutes les unités : une fenêtre
        // qui ne laisse pas de place au contenu est refusée avant de planifier
        // des milliers d'unités, quelle que soit la taille des éléments.
        if !source.is_empty() {
            self.ensure_fixed_prompt_fits(
                profile,
                strategy,
                input_budget,
                output_budget,
                suggest_for,
            )?;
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
                let mut kept = Vec::with_capacity(split.len());
                for part in split {
                    if part.id.trim().is_empty() || part.id == item.id {
                        return Err(Self::split_identifier_error(&item));
                    }
                    let part_content_size = work_item_content_size(&part)?;
                    if part_content_size >= original_content_size {
                        // Un élément déjà plus petit que le budget de contenu qui
                        // ne tient pas : ce sont les consignes fixes qui
                        // remplissent la fenêtre, pas la stratégie qui se trompe.
                        // La taille en octets surestime les jetons : un élément plus
                        // gros que le budget en octets peut être minuscule en jetons.
                        // Si une fenêtre plus grande le contient, la fenêtre est la
                        // cause, pas la stratégie.
                        let fits_input = original_content_size
                            <= usize::try_from(input_budget).unwrap_or(usize::MAX);
                        // L'élément tient en entrée : seule la sortie peut manquer.
                        if fits_input
                            && let Some(error) = self.output_capacity_refusal(
                                profile,
                                strategy,
                                output_budget,
                                suggest_for,
                            )
                        {
                            return Err(error);
                        }
                        if fits_input
                            || suggest_for.is_some_and(|source| {
                                self.smallest_workable_window(profile, strategy, source)
                                    .is_some_and(|window| {
                                        profile
                                            .max_context_tokens
                                            .is_none_or(|current| window > current)
                                    })
                            })
                        {
                            return Err(self.window_too_small(
                                profile,
                                strategy,
                                input_budget,
                                output_budget,
                                suggest_for,
                            )?);
                        }
                        if let Some(error) = self.output_capacity_refusal(
                            profile,
                            strategy,
                            output_budget,
                            suggest_for,
                        ) {
                            return Err(error);
                        }
                        // Ni la fenêtre ni la capacité de sortie ne sont en cause : le
                        // découpage lui-même ne progresse pas. L'erreur le dit avec
                        // les limites déclarées et ce que l'utilisateur peut essayer.
                        let declared = |limit: Option<u32>| {
                            limit.map_or_else(
                                || "non déclaré".to_owned(),
                                |tokens| tokens.to_string(),
                            )
                        };
                        return Err(AiError::Strategy(format!(
                            "le découpage métier de `{}` ne réduit pas strictement la taille du contenu ; la subdivision doit progresser à chaque niveau. Les limites déclarées du profil `{}` (fenêtre : {} jetons, capacité de sortie : {} jetons) ne sont pas en cause : un agrandissement de la fenêtre ne l'aide pas. Choisis un autre profil avec `--provider`, ou retire ce contenu de la sélection, puis relance",
                            item.id,
                            profile.id,
                            declared(profile.max_context_tokens),
                            declared(profile.max_supported_output_tokens),
                        )));
                    }
                    // Deux éléments aux plages qui se chevauchent peuvent se
                    // découper en une même moitié : une partie identique (même
                    // identifiant, même contenu) à une partie déjà réservée est
                    // déjà couverte, elle n'est pas replanifiée.
                    let hash = work_item_content_hash(&part)?;
                    match reserved_ids.get(&part.id) {
                        Some(existing) if *existing == hash => {}
                        Some(_) => return Err(Self::split_identifier_error(&item)),
                        None => {
                            reserved_ids.insert(part.id.clone(), hash);
                            kept.push(part);
                        }
                    }
                }
                split = kept;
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
            if let Some(error) =
                self.output_capacity_refusal(profile, strategy, output_budget, suggest_for)
            {
                return Err(error);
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

    fn split_identifier_error(item: &AiWorkItem) -> AiError {
        AiError::Strategy(format!(
            "le découpage métier de `{}` doit produire des identifiants non vides, uniques et nouveaux",
            item.id
        ))
    }

    /// Vérifie qu'une unité vide (consignes et schéma seuls) tient dans la
    /// fenêtre du modèle et y laisse assez de place pour du contenu utile.
    /// Sinon aucun découpage ne peut aider : l'erreur nomme la taille minimale
    /// et les commandes qui corrigent.
    fn ensure_fixed_prompt_fits(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        input_budget: u32,
        output_budget: u32,
        suggest_for: Option<&[AiWorkItem]>,
    ) -> Result<(), AiError> {
        match Self::fixed_prompt_refusal(profile, strategy, input_budget, output_budget)? {
            Some(planned) => Err(self.window_too_small_error(
                profile,
                strategy,
                &planned,
                output_budget,
                suggest_for,
            )),
            None => Ok(()),
        }
    }

    /// Unité vide qui ne laisse pas assez de place au contenu, ou `None` si la
    /// fenêtre convient (ou si la stratégie ne sait pas bâtir d'unité vide).
    fn fixed_prompt_refusal(
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        input_budget: u32,
        output_budget: u32,
    ) -> Result<Option<planning::AiPlannedRequest>, AiError> {
        let Some(planned) = Self::plan_empty_unit(profile, strategy, input_budget, output_budget)?
        else {
            return Ok(None);
        };
        let headroom =
            u64::from(planned.input_budget).saturating_sub(planned.input_tokens_upper_bound);
        let useful = (u64::from(input_budget) / 4).max(MIN_USEFUL_UNIT_CONTENT_TOKENS);
        Ok((!planned.fits() || headroom < useful).then_some(planned))
    }

    /// Fenêtre (multiple de 1 024 jetons) vérifiée pour ces éléments : à sortie
    /// maximale et réserves du profil inchangées, le même regroupement que la
    /// planification réelle y réussit. Le test n'est pas monotone en la fenêtre
    /// (les budgets dérivent de réserves et de plafonds) : la dichotomie ne
    /// garantit donc pas le minimum, mais la valeur rendue est toujours
    /// vérifiée. `None` si aucune fenêtre raisonnable ne convient. Chaque
    /// vérification regroupe la vraie source : le nombre d'essais est borné
    /// par `MAX_WINDOW_PROBES`, la dichotomie s'arrêtant alors sur la
    /// dernière valeur vérifiée.
    fn smallest_workable_window(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiWorkItem],
    ) -> Option<u32> {
        self.smallest_workable_window_counted(profile, strategy, source, MAX_WINDOW_PROBES).0
    }

    /// Comme `smallest_workable_window`, avec un plafond d'essais explicite ;
    /// rend aussi le nombre de regroupements d'essai effectués.
    pub(super) fn smallest_workable_window_counted(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiWorkItem],
        max_probes: u32,
    ) -> (Option<u32>, u32) {
        const STEP: u32 = 1_024;
        const CEILING: u32 = 4_194_304;
        let probes = std::cell::Cell::new(0_u32);
        let found = (|| {
            let current = profile.max_context_tokens?;
            let workable = |window: u32| -> bool {
                probes.set(probes.get() + 1);
                let mut candidate = profile.clone();
                candidate.max_context_tokens = Some(window);
                if candidate.max_input_tokens.is_some_and(|input| input >= current) {
                    candidate.max_input_tokens = Some(window);
                }
                let Ok(budgets) = candidate.token_budgets() else {
                    return false;
                };
                self.pack_map_items_suggesting(
                    &candidate,
                    strategy,
                    source,
                    budgets.map_input_tokens,
                    budgets.map_output_tokens,
                    None,
                )
                .is_ok()
            };
            let mut low = current.div_ceil(STEP).max(1).saturating_mul(STEP);
            let mut high = low;
            while !workable(high) {
                if probes.get() >= max_probes {
                    return None;
                }
                low = high;
                high = high.checked_mul(2).filter(|next| *next <= CEILING)?;
            }
            // `low` ne convient pas (ou vaut `high`), `high` convient : dichotomie.
            while high.saturating_sub(low) > STEP && probes.get() < max_probes {
                let middle = low + ((high - low) / 2).div_ceil(STEP) * STEP;
                if middle >= high {
                    break;
                }
                if workable(middle) {
                    high = middle;
                } else {
                    low = middle;
                }
            }
            Some(high)
        })();
        (found, probes.get())
    }

    /// Capacité de sortie déclarée (multiple de 256 jetons) vérifiée pour ces
    /// éléments : à fenêtre et réserves inchangées, le même regroupement que la
    /// planification réelle y réussit. `None` si aucune capacité raisonnable ne
    /// convient ou si le profil ne déclare pas de capacité.
    fn smallest_workable_output_capacity(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        source: &[AiWorkItem],
    ) -> Option<u32> {
        const STEP: u32 = 256;
        const CEILING: u32 = 262_144;
        let probes = std::cell::Cell::new(0_u32);
        let current = profile.max_supported_output_tokens?;
        let workable = |capacity: u32| -> bool {
            probes.set(probes.get() + 1);
            let mut candidate = profile.clone();
            candidate.max_supported_output_tokens = Some(capacity);
            let Ok(budgets) = candidate.token_budgets() else {
                return false;
            };
            self.pack_map_items_suggesting(
                &candidate,
                strategy,
                source,
                budgets.map_input_tokens,
                budgets.map_output_tokens,
                None,
            )
            .is_ok()
        };
        let mut low = current.div_ceil(STEP).max(1).saturating_mul(STEP);
        let mut high = low.checked_mul(2)?;
        while !workable(high) {
            if probes.get() >= MAX_WINDOW_PROBES {
                return None;
            }
            low = high;
            high = high.checked_mul(2).filter(|next| *next <= CEILING)?;
        }
        while high.saturating_sub(low) > STEP && probes.get() < MAX_WINDOW_PROBES {
            let middle = low + ((high - low) / 2).div_ceil(STEP) * STEP;
            if middle >= high {
                break;
            }
            if workable(middle) {
                high = middle;
            } else {
                low = middle;
            }
        }
        Some(high)
    }

    /// Quand le contenu ne tient pas faute de capacité de sortie (et non de
    /// fenêtre), l'erreur qui le dit et nomme la commande qui la corrige.
    /// `None` si une capacité plus grande ne suffit pas non plus.
    fn output_capacity_refusal(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        output_budget: u32,
        suggest_for: Option<&[AiWorkItem]>,
    ) -> Option<AiError> {
        let source = suggest_for?;
        let current = profile.max_supported_output_tokens?;
        let needed = self
            .smallest_workable_output_capacity(profile, strategy, source)
            .filter(|capacity| *capacity > current)?;
        Some(AiError::CannotReduce(format!(
            "la capacité de sortie déclarée du modèle `{}` ({current} jetons) est trop petite pour cette opération : le budget de sortie d'une unité ({output_budget} jetons) ne suffit pas à la réponse attendue, même pour le plus petit morceau de contenu. Une capacité de sortie de {needed} jetons suffit pour ce contenu (vérifié par un regroupement d'essai) : déclare la vraie capacité du modèle avec `nemo config providers set-model-limits <profil> --max-output-capacity-tokens N` (profil `{}`), en remplaçant N par cette valeur ou par la valeur publiée par le fournisseur, ou choisis un autre profil avec `--provider`",
            profile.model, profile.id
        )))
    }

    /// Erreur « fenêtre trop petite » construite depuis l'unité vide.
    fn window_too_small(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        input_budget: u32,
        output_budget: u32,
        suggest_for: Option<&[AiWorkItem]>,
    ) -> Result<AiError, AiError> {
        match Self::plan_empty_unit(profile, strategy, input_budget, output_budget)? {
            Some(planned) => Ok(self.window_too_small_error(
                profile,
                strategy,
                &planned,
                output_budget,
                suggest_for,
            )),
            None => Ok(AiError::CannotReduce(format!(
                "la fenêtre du modèle `{}` est trop petite pour cette opération. Déclare la vraie fenêtre avec `nemo config providers set-model-limits <profil> --max-context-tokens N` (profil `{}`), ou choisis un autre profil avec `--provider`",
                profile.model, profile.id
            ))),
        }
    }

    fn plan_empty_unit(
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        input_budget: u32,
        output_budget: u32,
    ) -> Result<Option<planning::AiPlannedRequest>, AiError> {
        let Ok(template) = strategy.build_map(&[]) else {
            return Ok(None);
        };
        let mut tokenizer = LocalTokenizer::new();
        let unit_content = template.user_prompt.clone();
        let request = template.into_request(profile, output_budget);
        planning::plan_content_stage_request(
            profile,
            &request,
            &mut tokenizer,
            &unit_content,
            input_budget,
            0,
        )
        .map(Some)
    }

    fn window_too_small_error(
        &self,
        profile: &ProviderProfile,
        strategy: &dyn AiOperationStrategy,
        planned: &planning::AiPlannedRequest,
        output_budget: u32,
        suggest_for: Option<&[AiWorkItem]>,
    ) -> AiError {
        let required = suggest_for
            .and_then(|source| self.smallest_workable_window(profile, strategy, source))
            .filter(|window| profile.max_context_tokens.is_none_or(|current| *window > current));
        if required.is_none()
            && let Some(error) =
                self.output_capacity_refusal(profile, strategy, output_budget, suggest_for)
        {
            return error;
        }
        let need = required.map_or_else(String::new, |window| {
            format!(
                " Une fenêtre de {window} jetons suffit pour ce contenu (vérifié par un regroupement d'essai) : remplace N par cette valeur."
            )
        });
        AiError::CannotReduce(format!(
            "la fenêtre du modèle `{}` est trop petite pour cette opération : les consignes fixes (environ {fixed} jetons) occupent presque tout le budget d'entrée d'une unité ({unit} jetons, sortie de {output_budget} jetons réservée) et ne laissent pas assez de place pour le contenu.{need} Déclare la vraie fenêtre avec `nemo config providers set-model-limits <profil> --max-context-tokens N` (profil `{}`), ou choisis un autre profil avec `--provider`",
            profile.model,
            profile.id,
            fixed = planned.input_tokens_upper_bound,
            unit = planned.input_budget
        ))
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
