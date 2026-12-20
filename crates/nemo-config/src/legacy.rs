//! Normalisation des anciens `defaults.json` (bloc `llm`, réglages retirés).

use crate::DefaultsError;

/// Normalise les anciens fichiers de defaults qui ne déclarent que `llm`.
///
/// `AiDefaults` reprend la structure historique `LlmDefaults`, à l'exception
/// du nom du budget (`digest_budget` devient `token_budget`). Il faut copier
/// toutes les valeurs personnalisées plutôt que désérialiser `ai` avec ses
/// valeurs par défaut, ce qui masquerait les réglages installés par l'utilisateur.
/// Réglages fournisseur retirés car aucun calcul ne les lisait. Un `defaults.json`
/// installé par une version antérieure les contient encore : ils sont ignorés à la
/// lecture au lieu d'empêcher le démarrage.
const RETIRED_PROVIDER_DEFAULTS: [(&str, &str); 4] = [
    ("request_accounting", "multimodal_accounting"),
    ("output_estimation", "map_overlap_percent"),
    ("token_budget", "map_overlap_divisor"),
    ("token_budget", "output_escalation_multiplier"),
];

pub(crate) fn strip_retired_provider_defaults(value: &mut serde_json::Value) {
    for (section, budget_name) in [("ai", "token_budget"), ("llm", "digest_budget")] {
        let Some(block) = value.get_mut(section).and_then(serde_json::Value::as_object_mut) else {
            continue;
        };
        for (group, key) in RETIRED_PROVIDER_DEFAULTS {
            let group = if group == "token_budget" { budget_name } else { group };
            if let Some(fields) = block.get_mut(group).and_then(serde_json::Value::as_object_mut) {
                fields.remove(key);
            }
        }
    }
}

/// Profil audio par défaut retiré du fichier livré : il est désormais la
/// préférence `audio.profile` (`nemo config audio`). Un `defaults.json` installé
/// par une version antérieure contient encore `cli.audio_enhancement` et
/// `audio.normalization.enhancement` : ils sont ignorés à la lecture.
pub(crate) fn strip_retired_audio_defaults(value: &mut serde_json::Value) {
    if let Some(cli) = value.get_mut("cli").and_then(serde_json::Value::as_object_mut) {
        cli.remove("audio_enhancement");
    }
    if let Some(normalization) =
        value.pointer_mut("/audio/normalization").and_then(serde_json::Value::as_object_mut)
    {
        normalization.remove("enhancement");
    }
}

pub(crate) fn migrate_legacy_llm_defaults(
    value: &mut serde_json::Value,
) -> Result<(), DefaultsError> {
    let Some(root) = value.as_object_mut() else {
        return Err(DefaultsError::Invalid(
            "la racine des valeurs par défaut doit être un objet JSON".to_owned(),
        ));
    };
    if root.contains_key("ai") {
        return Ok(());
    }

    let legacy = root.get("llm").ok_or_else(|| {
        DefaultsError::Invalid(
            "les valeurs par défaut historiques doivent déclarer le bloc `llm`".to_owned(),
        )
    })?;
    let mut migrated = legacy.as_object().cloned().ok_or_else(|| {
        DefaultsError::Invalid("le bloc historique `llm` doit être un objet JSON".to_owned())
    })?;
    let token_budget = migrated.remove("digest_budget").ok_or_else(|| {
        DefaultsError::Invalid(
            "le bloc historique `llm` ne contient pas `digest_budget`".to_owned(),
        )
    })?;
    migrated.insert("token_budget".to_owned(), token_budget);
    root.insert("ai".to_owned(), serde_json::Value::Object(migrated));
    Ok(())
}
