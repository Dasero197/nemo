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

/// Valeur que Nemo 0.5.2 livrait pour les deux clés audio retirées : la
/// retrouver ne dit pas que l'utilisateur l'a choisie.
const RETIRED_AUDIO_SHIPPED_VALUE: &str = "speech";

/// Profil audio choisi dans un ancien `defaults.json`, par ses clés retirées,
/// tel qu'il y est écrit (`minimal`, `passthrough`, `speech`, `lecture_room` ou
/// `broadcast` en 0.5.2). Seules les valeurs différentes de celle que 0.5.2
/// livrait sont retenues : vide, rien n'a été personnalisé.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetiredAudioProfile {
    /// `audio.normalization.enhancement` : profil de la transcription.
    pub transcription: Option<String>,
    /// `cli.audio_enhancement` : profil de `nemo audio normalize`.
    pub normalize: Option<String>,
}

impl RetiredAudioProfile {
    /// Ancienne clé de [`Self::transcription`].
    pub const TRANSCRIPTION_KEY: &'static str = "audio.normalization.enhancement";
    /// Ancienne clé de [`Self::normalize`].
    pub const NORMALIZE_KEY: &'static str = "cli.audio_enhancement";
}

/// Profil audio par défaut retiré du fichier livré : il est désormais la
/// préférence `audio.profile` (`nemo config audio`). Un `defaults.json` installé
/// par une version antérieure contient encore `cli.audio_enhancement` et
/// `audio.normalization.enhancement` : ils sont retirés à la lecture, et leurs
/// valeurs personnalisées rendues pour être reprises une fois dans
/// `audio.profile`.
pub(crate) fn strip_retired_audio_defaults(value: &mut serde_json::Value) -> RetiredAudioProfile {
    let mut take = |pointer: &str, key: &str| {
        let removed =
            value.pointer_mut(pointer).and_then(serde_json::Value::as_object_mut)?.remove(key)?;
        removed.as_str().filter(|raw| *raw != RETIRED_AUDIO_SHIPPED_VALUE).map(str::to_owned)
    };
    let normalize = take("/cli", "audio_enhancement");
    let transcription = take("/audio/normalization", "enhancement");
    RetiredAudioProfile { transcription, normalize }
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

/// Anciens noms de clés encore acceptés dans un `defaults.json` installé :
/// `(chemin du bloc, ancien nom, nom actuel)`. Ils sont renommés avant de
/// compléter le fichier, sans quoi l'ancien et le nouveau nom coexisteraient.
const RENAMED_KEYS: [(&str, &str, &str); 3] = [
    ("/cli", "find_limit", "search_limit"),
    ("/ai/token_budget", "reduce_output_group_balance_divisor", "reduce_fan_in_multiplier"),
    ("/llm/digest_budget", "reduce_output_group_balance_divisor", "reduce_fan_in_multiplier"),
];

pub(crate) fn rename_legacy_keys(value: &mut serde_json::Value) -> Result<(), DefaultsError> {
    for (block, old, new) in RENAMED_KEYS {
        let Some(fields) = value.pointer_mut(block).and_then(serde_json::Value::as_object_mut)
        else {
            continue;
        };
        let Some(old_value) = fields.remove(old) else {
            continue;
        };
        if fields.contains_key(new) {
            return Err(DefaultsError::Invalid(format!(
                "`{block}` déclare à la fois `{old}` et son nouveau nom `{new}`"
            )));
        }
        fields.insert(new.to_owned(), old_value);
    }
    Ok(())
}

/// Complète un `defaults.json` installé par une version antérieure avec les
/// clés qu'il ne connaît pas encore, prises dans le fichier embarqué : le
/// fichier livré reste la seule source des valeurs par défaut. Une valeur
/// présente n'est jamais remplacée.
pub(crate) fn fill_missing_keys(installed: &mut serde_json::Value, embedded: &serde_json::Value) {
    let (Some(installed), Some(embedded)) = (installed.as_object_mut(), embedded.as_object())
    else {
        return;
    };
    for (key, shipped) in embedded {
        match installed.get_mut(key) {
            Some(present) => fill_missing_keys(present, shipped),
            None => {
                installed.insert(key.clone(), shipped.clone());
            }
        }
    }
}
