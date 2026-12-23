//! Présentation française des états de la configuration ASR et des résultats de
//! `nemo deps asr-models`. Chaque vue part du même document JSON que `--json`, qui
//! reste inchangé : seul le rendu humain change (libellés, oui/non, jetons traduits).

use nemo_core::{KeyValueGroup, PresentationBadge, PresentationModel};
use serde_json::Value;

use super::*;

fn text(value: &Value, key: &str) -> Option<String> {
    match value.get(key)? {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

fn text_or_dash(value: &Value, key: &str) -> String {
    text(value, key).unwrap_or_else(|| "—".to_owned())
}

fn yes_no(value: &Value, key: &str) -> String {
    match value.get(key).and_then(Value::as_bool) {
        Some(true) => "oui",
        Some(false) => "non",
        None => "—",
    }
    .to_owned()
}

/// Nom d'un moteur tel que l'utilisateur le tape ; le moteur distant se dit en français.
fn engine_name(token: &str) -> String {
    match token {
        "remote" => "distant".to_owned(),
        other => other.to_owned(),
    }
}

fn engine_text(value: &Value, key: &str) -> String {
    text(value, key).map_or_else(|| "—".to_owned(), |token| engine_name(&token))
}

pub(super) fn format_name(token: &str) -> String {
    match token {
        "ctranslate2_directory" => "dossier CTranslate2".to_owned(),
        "ggml_file" => "fichier GGML".to_owned(),
        other => other.replace('_', " "),
    }
}

fn qualification_name(token: &str) -> String {
    match token {
        "download_ready" => "prêt au téléchargement".to_owned(),
        "catalogued_only" => "catalogué, pas encore qualifié".to_owned(),
        other => other.replace('_', " "),
    }
}

fn set_status_name(token: &str) -> String {
    match token {
        "valid" | "compatible" => "compatible".to_owned(),
        "incompatible" => "incompatible avec le moteur".to_owned(),
        "invalid_or_missing" | "missing_or_invalid" => "introuvable ou invalide".to_owned(),
        other => other.replace('_', " "),
    }
}

fn integrity_name(token: &str) -> String {
    match token {
        "verified" => "vérifiée".to_owned(),
        "altered" => "altérée".to_owned(),
        "unverified" => "non vérifiée (lance la vérification)".to_owned(),
        "missing" => "absent".to_owned(),
        "incomplete" => "incomplète (dossier à retirer puis à télécharger de nouveau)".to_owned(),
        other => other.replace('_', " "),
    }
}

fn size_text(bytes: u64) -> String {
    if bytes < 1_048_576 {
        return nemo_app::human_bytes(bytes);
    }
    // Les modèles s'affichent toujours en Mio, même au-delà de 1 Gio, comme le CHANGELOG.
    #[allow(clippy::cast_precision_loss)]
    let mebibytes = bytes as f64 / 1_048_576.0;
    format!("{mebibytes:.1} Mio").replace('.', ",")
}

fn size_of(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_u64).map_or_else(|| "—".to_owned(), size_text)
}

fn model_from(title: String, badge: Option<PresentationBadge>, data: &Value) -> PresentationModel {
    let mut model = PresentationModel::with_title(title).with_data(data.clone());
    if let Some(badge) = badge {
        model = model.with_badge(badge);
    }
    model
}

/// Groupes des moteurs locaux : réglages communs, puis un groupe par moteur.
fn local_groups(state: &Value) -> Vec<KeyValueGroup> {
    let mut settings = KeyValueGroup::with_title("Moteurs locaux");
    settings.add("Moteur local", engine_text(state, "engine"));
    settings.add("Modèle par défaut", text_or_dash(state, "default_model"));
    settings.add("Profil technique par défaut", text_or_dash(state, "default_transcribe_set"));
    if let Some(active) = state.get("active_transcribe_set") {
        let mut line = set_status_name(&text_or_dash(active, "status"));
        if let Some(threads) = text(active, "threads") {
            line = format!("{line}, {threads} threads");
        }
        if let Some(error) = text(active, "error") {
            line = format!("{line} : {error}");
        }
        settings.add("État du profil technique", line);
    }
    settings.add("Délai maximal (s)", text_or_dash(state, "timeout_seconds"));
    settings.add("Programme whisper.cpp", text_or_dash(state, "whisper_cpp_program"));
    settings.add("Dossier des modèles", text_or_dash(state, "model_cache_directory"));
    // Un dossier refusé n'est pas « sans modèle » : la cause et la réparation d'abord.
    let refused = text(state, "model_cache_directory_problem");
    if let Some(problem) = &refused {
        settings.add("Dossier des modèles refusé", problem.clone());
    }
    if let Some(directory) = text(state, "transcribe_sets_directory") {
        settings.add("Dossier des profils techniques", directory);
    }
    let mut groups = vec![settings];
    for engine in state.get("engines").and_then(Value::as_array).into_iter().flatten() {
        let active = engine.get("active").and_then(Value::as_bool) == Some(true);
        let mut group = KeyValueGroup::with_title(format!(
            "Moteur {}{}",
            engine_text(engine, "engine"),
            if active { " (par défaut)" } else { "" }
        ));
        group.add("Modèle", text_or_dash(engine, "model"));
        group.add("Format", format_name(&text_or_dash(engine, "format")));
        if refused.is_some() {
            group.add("Installé", "illisible : dossier des modèles refusé");
        } else {
            group.add("Installé", yes_no(engine, "installed"));
            if let Some(repair) = text(engine, "repair") {
                group.add("Dossier du modèle", format!("incomplet : {repair}"));
            }
        }
        group.add("Qualification", qualification_name(&text_or_dash(engine, "qualification")));
        group.add("Chemin", text_or_dash(engine, "path"));
        groups.push(group);
    }
    groups
}

fn remote_group(state: &Value) -> KeyValueGroup {
    let mut group = KeyValueGroup::with_title("Moteur distant");
    if state.get("active").is_some() {
        group.add("Moteur par défaut", yes_no(state, "active"));
    }
    let resolved = text(state, "status").as_deref() == Some("resolved");
    group.add("Profil de transcription", if resolved { "résolu" } else { "non résolu" });
    for (label, key) in [
        ("Profil fournisseur", "provider_profile"),
        ("Type de fournisseur", "provider_kind"),
        ("Modèle", "model"),
    ] {
        if let Some(value) = text(state, key) {
            group.add(label, value);
        }
    }
    group.add("Durée d'un segment (s)", text_or_dash(state, "segment_seconds"));
    if let Some(error) = text(state, "error") {
        group.add("Problème", error);
    }
    if let Some(guidance) = text(state, "guidance") {
        group.add("Pour le corriger", guidance);
    }
    group
}

/// `nemo config asr local show`.
pub(super) fn local(state: &Value) -> PresentationModel {
    let mut model = model_from("Moteurs locaux de transcription".to_owned(), None, state);
    for group in local_groups(state) {
        model.add_key_values(group);
    }
    model
}

/// `nemo config asr remote show`.
pub(super) fn remote(state: &Value) -> PresentationModel {
    let resolved = text(state, "status").as_deref() == Some("resolved");
    let badge = if resolved {
        PresentationBadge::success("PRÊT")
    } else {
        PresentationBadge::warning("À CONFIGURER")
    };
    let mut model = model_from("Moteur distant de transcription".to_owned(), Some(badge), state);
    model.add_key_values(remote_group(state));
    model
}

/// `nemo config asr engine show`.
pub(super) fn engine(state: &Value) -> PresentationModel {
    let mut model = model_from("Moteur de transcription par défaut".to_owned(), None, state);
    let mut group = KeyValueGroup::new();
    group.add("Moteur par défaut", engine_text(state, "engine"));
    group.add("Modèle par défaut", text_or_dash(state, "model"));
    if let Some(set) = state.get("transcribe_set") {
        let mut line = format!(
            "{} ({})",
            text_or_dash(set, "id"),
            set_status_name(&text_or_dash(set, "status"))
        );
        if let Some(error) = text(set, "error") {
            line = format!("{line} : {error}");
        }
        group.add("Profil technique", line);
    }
    model.add_key_values(group);
    model
}

/// `nemo config asr show`.
pub(super) fn overview(state: &Value) -> PresentationModel {
    let mut model = model_from("Configuration de la transcription".to_owned(), None, state);
    let mut general = KeyValueGroup::with_title("Général");
    general.add("Moteur par défaut", engine_text(state, "engine"));
    let language = text_or_dash(state, "language");
    general.add(
        "Langue",
        if language == "auto" { "détection automatique".to_owned() } else { language },
    );
    general.add("Fichier de configuration", text_or_dash(state, "configuration_file"));
    model.add_key_values(general);
    if let Some(local) = state.get("local") {
        for group in local_groups(local) {
            model.add_key_values(group);
        }
    }
    if let Some(remote) = state.get("remote") {
        model.add_key_values(remote_group(remote));
    }
    if text(state, "legacy_model_reference").is_some() {
        model.add_paragraph(format!(
            "Ancienne référence de modèle inactive : {}.",
            text_or_dash(state, "migration_guidance")
        ));
    }
    if let Some(upgrades) = state.get("legacy_set_upgrades") {
        let count = |key: &str| upgrades.get(key).and_then(Value::as_array).map_or(0, Vec::len);
        let (upgraded, skipped) = (count("upgraded"), count("skipped"));
        if upgraded + skipped > 0 {
            model.add_paragraph(format!(
                "Profils techniques anciens : {upgraded} mis à jour, {skipped} ignoré(s)."
            ));
        }
    }
    model
}

/// `nemo deps asr-models show <modèle>`.
pub(super) fn model_show(state: &Value) -> PresentationModel {
    let descriptor = state.get("descriptor").cloned().unwrap_or(Value::Null);
    let installed = state.get("installed").and_then(Value::as_bool) == Some(true);
    let badge = if installed {
        PresentationBadge::success("INSTALLÉ")
    } else if text(state, "repair").is_some() {
        PresentationBadge::warning("INCOMPLET")
    } else {
        PresentationBadge::warning("À TÉLÉCHARGER")
    };
    let title = format!(
        "Modèle {} · {}",
        engine_text(&descriptor, "engine"),
        text_or_dash(&descriptor, "model")
    );
    let mut model = model_from(title, Some(badge), state);
    let mut group = KeyValueGroup::new();
    group.add("Moteur", engine_text(&descriptor, "engine"));
    group.add("Modèle", text_or_dash(&descriptor, "model"));
    group.add("Format", format_name(&text_or_dash(&descriptor, "format")));
    group.add("Qualification", qualification_name(&text_or_dash(&descriptor, "qualification")));
    group.add("Installé", yes_no(state, "installed"));
    group.add("Modèle par défaut", yes_no(state, "is_default"));
    group.add("Intégrité", integrity_name(&text_or_dash(state, "integrity")));
    if let Some(repository) = text(&descriptor, "repository") {
        group.add("Dépôt", repository);
    }
    if let Some(revision) = text(&descriptor, "revision") {
        group.add("Révision", revision);
    }
    group.add("Chemin", text_or_dash(state, "path"));
    model.add_key_values(group);
    if let Some(repair) = text(state, "repair") {
        model.add_paragraph(format!(
            "Le dossier du modèle est incomplet. Pour le réparer : {repair}."
        ));
    }
    model
}

fn files_count(state: &Value) -> usize {
    state.get("files").and_then(Value::as_array).map_or(0, Vec::len)
}

/// `nemo deps asr-models download <modèle>`.
pub(super) fn model_download(state: &Value) -> PresentationModel {
    let downloaded = text(state, "status").as_deref() == Some("downloaded");
    let title =
        format!("Modèle {} · {}", engine_text(state, "engine"), text_or_dash(state, "model"));
    let badge =
        PresentationBadge::success(if downloaded { "TÉLÉCHARGÉ" } else { "DÉJÀ INSTALLÉ" });
    let mut model = model_from(title, Some(badge), state);
    model.add_paragraph(format!(
        "{} fichier(s), {}, intégrité {}.",
        files_count(state),
        size_of(state, "size_bytes"),
        if state.get("integrity_verified").and_then(Value::as_bool) == Some(true) {
            "vérifiée"
        } else {
            "non vérifiée"
        }
    ));
    model.add_paragraph(format!("Chemin : {}.", text_or_dash(state, "path")));
    if let Some(vad) = state.get("vad_model").filter(|vad| !vad.is_null()) {
        model.add_paragraph(format!(
            "Modèle VAD associé : {} ({}).",
            text_or_dash(vad, "id"),
            text_or_dash(vad, "path")
        ));
    }
    model
}

/// `nemo deps asr-models verify <modèle>`.
pub(super) fn model_verify(state: &Value) -> PresentationModel {
    let title =
        format!("Modèle {} · {}", engine_text(state, "engine"), text_or_dash(state, "model"));
    let mut model = model_from(title, Some(PresentationBadge::success("INTÈGRE")), state);
    model.add_paragraph(format!(
        "Les {} fichier(s) correspondent à la révision épinglée ({}).",
        files_count(state),
        size_of(state, "size_bytes")
    ));
    if state.get("recorded").and_then(Value::as_bool) == Some(true) {
        model.add_paragraph(
            "Ce modèle n'était pas encore connu de Nemo : il est maintenant enregistré.",
        );
    }
    model.add_paragraph(format!("Chemin : {}.", text_or_dash(state, "path")));
    for artifact in state.get("auxiliary_artifacts").and_then(Value::as_array).into_iter().flatten()
    {
        model.add_paragraph(format!(
            "Artefact associé {} : {}.",
            text_or_dash(artifact, "id"),
            text(artifact, "state")
                .map_or_else(|| "vérifiée".to_owned(), |state| integrity_name(&state))
        ));
    }
    if let Some(warning) = text(state, "warning") {
        model.add_paragraph(capitalized_sentence(&warning));
    }
    model
}

/// `nemo deps asr-models remove <modèle>` (modèle ou artefact auxiliaire).
pub(super) fn removal(state: &Value) -> PresentationModel {
    let removed = text(state, "status").as_deref() == Some("removed");
    let name = text(state, "model").or_else(|| text(state, "id")).unwrap_or_default();
    let title = format!("Retrait · {} · {name}", engine_text(state, "engine"));
    let badge = if removed {
        PresentationBadge::success("RETIRÉ")
    } else {
        PresentationBadge::muted("DÉJÀ ABSENT")
    };
    let mut model = model_from(title, Some(badge), state);
    model.add_paragraph(if removed {
        format!("Retiré de {}.", text_or_dash(state, "path"))
    } else {
        format!("Rien à retirer : rien n'est installé dans {}.", text_or_dash(state, "path"))
    });
    for companion in state.get("companions_removed").and_then(Value::as_array).into_iter().flatten()
    {
        if let Some(id) = companion.as_str() {
            model.add_paragraph(format!("Artefact associé retiré : {id}."));
        }
    }
    if let Some(warning) = text(state, "warning") {
        model.add_paragraph(capitalized_sentence(&warning));
    }
    model
}

/// `nemo deps asr-models show silero-vad`.
pub(super) fn auxiliary_show(state: &Value) -> PresentationModel {
    let artifact = state.get("artifact").cloned().unwrap_or(Value::Null);
    let installed = state.get("installed").and_then(Value::as_bool) == Some(true);
    let badge = if installed {
        PresentationBadge::success("INSTALLÉ")
    } else {
        PresentationBadge::warning("ABSENT")
    };
    let mut model =
        model_from(format!("Artefact {}", text_or_dash(&artifact, "id")), Some(badge), state);
    let mut group = KeyValueGroup::new();
    group.add("Moteur", engine_text(&artifact, "engine"));
    group.add("Description", text_or_dash(&artifact, "description"));
    group.add("Installé", yes_no(state, "installed"));
    group.add("Intégrité", integrity_name(&text_or_dash(state, "integrity")));
    if let Some(problem) = text(state, "problem") {
        group.add("Problème", problem);
    }
    let required = state
        .get("required_by")
        .and_then(Value::as_array)
        .map(|sets| sets.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
        .filter(|sets| !sets.is_empty());
    group.add("Requis par les profils", required.unwrap_or_else(|| "aucun".to_owned()));
    group.add("Chemin", text_or_dash(state, "path"));
    model.add_key_values(group);
    model
}

/// `nemo deps asr-models download silero-vad`.
pub(super) fn auxiliary_download(state: &Value) -> PresentationModel {
    let downloaded = text(state, "status").as_deref() == Some("downloaded");
    let mut model = model_from(
        format!("Artefact {}", text_or_dash(state, "id")),
        Some(PresentationBadge::success(if downloaded {
            "TÉLÉCHARGÉ"
        } else {
            "DÉJÀ INSTALLÉ"
        })),
        state,
    );
    model.add_paragraph(format!(
        "{}, intégrité vérifiée. Chemin : {}.",
        size_of(state, "size_bytes"),
        text_or_dash(state, "path")
    ));
    model
}

/// `nemo deps asr-models verify silero-vad`.
pub(super) fn auxiliary_verify(state: &Value) -> PresentationModel {
    let mut model = model_from(
        format!("Artefact {}", text_or_dash(state, "id")),
        Some(PresentationBadge::success("INTÈGRE")),
        state,
    );
    model.add_paragraph(format!(
        "Le fichier correspond à la révision épinglée ({}). Chemin : {}.",
        size_of(state, "size_bytes"),
        text_or_dash(state, "path")
    ));
    model
}

/// `nemo config audio rnnoise` sans valeur : réglages effectifs.
pub(in crate::cli::configuration) fn rnnoise(state: &Value) -> PresentationModel {
    let mut model = model_from("Réglages RNNoise".to_owned(), None, state);
    let mut group = KeyValueGroup::new();
    group.add("Modèle", text_or_dash(state, "model"));
    group.add("Mélange (%)", text_or_dash(state, "mix_percent"));
    model.add_key_values(group);
    model
}

/// `nemo config audio deep-filter` sans valeur : réglages effectifs.
pub(in crate::cli::configuration) fn deep_filter(state: &Value) -> PresentationModel {
    let mut model = model_from("Réglages DeepFilterNet3".to_owned(), None, state);
    let mut group = KeyValueGroup::new();
    group.add("Atténuation maximale (dB)", text_or_dash(state, "attenuation_limit_db"));
    group.add("Post-filtre", yes_no(state, "post_filter"));
    model.add_key_values(group);
    model
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn model_verify_translates_associated_artifact_states() {
        let state = json!({
            "engine": "whisper",
            "model": "base",
            "auxiliary_artifacts": [
                {"id": "silero-vad", "state": "verified"},
                {"id": "autre", "state": "altered"}
            ]
        });
        let rendered = format!("{:?}", model_verify(&state).sections);
        assert!(rendered.contains("Artefact associé silero-vad : vérifiée."), "{rendered}");
        assert!(rendered.contains("Artefact associé autre : altérée."), "{rendered}");
        assert!(!rendered.contains("verified"), "{rendered}");
    }

    #[test]
    fn sizes_use_the_binary_french_unit_and_formats_are_translated() {
        assert_eq!(size_text(466_000_000), "444,4 Mio");
        assert_eq!(size_text(2048), "2 Kio");
        assert_eq!(format_name("ctranslate2_directory"), "dossier CTranslate2");
    }
}
