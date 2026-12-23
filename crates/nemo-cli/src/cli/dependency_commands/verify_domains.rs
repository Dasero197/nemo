//! Collecte de `nemo deps verify` : une ligne par ressource installée par
//! Nemo, rangée par domaine. Tout se lit hors ligne.
//!
//! Trois sources se recoupent sur les mêmes clés : les reçus du magasin
//! (recalcul de chaque fichier), l'état des modèles ASR (un modèle complet
//! mais jamais vérifié n'a pas de reçu) et les contrôles propres aux
//! débruiteurs (empreintes figées dans Nemo). Les lignes d'une même clé sont
//! fusionnées et le pire état l'emporte.

use nemo_fs::ReadablePath;
use std::collections::BTreeMap;
use std::path::Path;

use nemo_app::voice_enhancement::{
    RNNOISE_STORE_KEY, VoiceEnhancementCheck, voice_enhancement_of_resource,
};
use nemo_asr::{AUXILIARY_ARTIFACTS, AuxiliaryState, InstalledModelState, MODEL_ARTIFACTS};
use nemo_deps::{RESOURCE_CATALOG, ResourceStore, VerifyReport};
use serde::Serialize;

use super::verify::repair_hint;
use super::*;

/// Domaine d'une ressource installée, dans l'ordre d'affichage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum VerifyDomain {
    Tools,
    AsrModels,
    VoiceEnhancement,
}

impl VerifyDomain {
    pub(super) const ALL: [Self; 3] = [Self::Tools, Self::AsrModels, Self::VoiceEnhancement];

    pub(super) const fn heading(self) -> &'static str {
        match self {
            Self::Tools => "Outils",
            Self::AsrModels => "Modèles ASR",
            Self::VoiceEnhancement => "Débruiteurs vocaux",
        }
    }

    pub(super) const fn none_installed(self) -> &'static str {
        match self {
            Self::Tools => "Aucun outil installé par Nemo.",
            Self::AsrModels => "Aucun modèle ASR installé.",
            Self::VoiceEnhancement => "Aucun débruiteur vocal installé par Nemo.",
        }
    }
}

/// Résultat du contrôle d'une ressource ; le pire état l'emporte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum VerifyState {
    Intact,
    Warning,
    Damaged,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct VerifyRow {
    pub(super) domain: VerifyDomain,
    pub(super) key: String,
    pub(super) version: Option<String>,
    pub(super) checked_files: usize,
    pub(super) state: VerifyState,
    /// Anomalies (état altéré) ou avertissements.
    pub(super) problems: Vec<String>,
    /// Commande qui répare ou complète la vérification.
    pub(super) repair: Option<String>,
}

fn domain_of(key: &str) -> VerifyDomain {
    let models = format!("{}/", nemo_asr::resources::MODELS_DIRECTORY);
    let is_voice_enhancement = key == RNNOISE_STORE_KEY
        || RESOURCE_CATALOG.iter().any(|spec| {
            resource_key(spec.id).as_str() == key
                && voice_enhancement_of_resource(spec.id).is_some()
        });
    if key.starts_with(&models) || key == nemo_asr::resources::MODELS_DIRECTORY {
        VerifyDomain::AsrModels
    } else if is_voice_enhancement {
        VerifyDomain::VoiceEnhancement
    } else {
        VerifyDomain::Tools
    }
}

#[derive(Default)]
struct Rows(BTreeMap<String, VerifyRow>);

impl Rows {
    /// Ajoute une constatation : une ligne par clé, pire état conservé.
    fn record(
        &mut self,
        key: &str,
        version: Option<String>,
        checked_files: usize,
        state: VerifyState,
        problems: Vec<String>,
        repair: Option<String>,
    ) {
        let row = self.0.entry(key.to_owned()).or_insert_with(|| VerifyRow {
            domain: domain_of(key),
            key: key.to_owned(),
            version: None,
            checked_files: 0,
            state: VerifyState::Intact,
            problems: Vec::new(),
            repair: None,
        });
        row.version = row.version.take().or(version);
        row.checked_files = row.checked_files.max(checked_files);
        for problem in problems {
            if !row.problems.contains(&problem) {
                row.problems.push(problem);
            }
        }
        // Un avertissement ne remplace pas la commande d'une réparation.
        if state >= row.state && repair.is_some() {
            row.repair = repair;
        }
        row.state = row.state.max(state);
    }
}

/// Ce que `deps verify` a relevé.
pub(super) struct Collected {
    /// Une ligne par ressource, triées par domaine puis par clé.
    pub(super) rows: Vec<VerifyRow>,
    /// Rapports des reçus du magasin, tels que la 0.5.2 les donnait.
    pub(super) reports: Vec<VerifyReport>,
}

/// Contrôle tout, hors ligne. `voice` vient des contrôles des débruiteurs
/// (`check_installed_voice_enhancement`).
pub(super) fn collect(
    store: &ResourceStore,
    models_root: &Path,
    voice: &[VoiceEnhancementCheck],
) -> Result<Collected> {
    use crate::cli::hints;
    let mut rows = Rows::default();
    let mut reports = Vec::new();
    let (listed, unreadable) = store.list_with_problems();
    // Un pointeur ou un reçu illisible est une ressource abîmée à signaler,
    // pas une raison de ne rien diagnostiquer.
    for (key, error) in unreadable {
        rows.record(
            key.as_str(),
            None,
            0,
            VerifyState::Damaged,
            vec![error.to_string()],
            Some(repair_hint(key.as_str())),
        );
    }
    for installed in listed {
        let report = match store.verify(&installed.key) {
            Ok(report) => report,
            Err(error) => {
                rows.record(
                    installed.key.as_str(),
                    Some(installed.version.clone()),
                    0,
                    VerifyState::Damaged,
                    vec![error.to_string()],
                    Some(repair_hint(installed.key.as_str())),
                );
                continue;
            }
        };
        if let Some(report) = report {
            let damaged = !report.problems.is_empty();
            rows.record(
                report.key.as_str(),
                Some(report.version.clone()),
                report.checked_files,
                if damaged { VerifyState::Damaged } else { VerifyState::Intact },
                report.problems.clone(),
                damaged.then(|| repair_hint(installed.key.as_str())),
            );
            reports.push(report);
        }
    }
    let models = nemo_asr::resources::MODELS_DIRECTORY;
    // Un dossier des modèles refusé (lien symbolique, fichier) ne se lit pas :
    // le dire, au lieu de le laisser passer pour « aucun modèle installé ».
    let models_refused = nemo_asr::models_root_refusal(models_root);
    if let Some(problem) = &models_refused {
        rows.record(
            models,
            None,
            0,
            VerifyState::Damaged,
            vec![problem.clone()],
            Some(format!(
                "remplace {} par un vrai dossier (déplace-y le contenu) ou monte le disque à cet emplacement",
                models_root.readable()
            )),
        );
    }
    for descriptor in MODEL_ARTIFACTS.iter().copied().filter(|_| models_refused.is_none()) {
        let (model, engine) = (descriptor.model.as_str(), descriptor.engine.as_str());
        let key = format!("{models}/{engine}/{model}");
        match nemo_asr::inspect_installed_model(descriptor, models_root) {
            Ok(InstalledModelState::Altered { problems }) => {
                rows.record(&key, None, 0, VerifyState::Damaged, problems, Some(repair_hint(&key)));
            }
            Ok(InstalledModelState::Unverified) if descriptor.revision.is_some() => {
                rows.record(
                    &key,
                    None,
                    0,
                    VerifyState::Warning,
                    vec![
                        "jamais vérifié par Nemo (copie manuelle ou ancien cache) ; \
                         le contrôle se fait en ligne"
                            .to_owned(),
                    ],
                    Some(format!("`{}`", hints::asr_model_verify(model, Some(engine)))),
                );
            }
            Err(error) => rows.record(
                &key,
                None,
                0,
                VerifyState::Damaged,
                vec![error.to_string()],
                Some(repair_hint(&key)),
            ),
            Ok(_) => {}
        }
    }
    for artifact in AUXILIARY_ARTIFACTS.iter().copied().filter(|_| models_refused.is_none()) {
        let key = format!("{models}/{}/{}", artifact.engine.as_str(), artifact.id);
        match nemo_asr::inspect_auxiliary(models_root, &artifact) {
            AuxiliaryState::Altered { problem } => rows.record(
                &key,
                None,
                0,
                VerifyState::Damaged,
                vec![problem],
                Some(repair_hint(&key)),
            ),
            AuxiliaryState::Verified { .. } => {
                rows.record(&key, None, 0, VerifyState::Intact, Vec::new(), None);
            }
            AuxiliaryState::Missing => {}
        }
    }
    for check in voice {
        let damaged = !check.problems.is_empty();
        rows.record(
            &check.key,
            check.version.clone(),
            0,
            if damaged { VerifyState::Damaged } else { VerifyState::Intact },
            check.problems.clone(),
            damaged.then(|| repair_hint(&check.key)),
        );
    }
    let mut rows = rows.0.into_values().collect::<Vec<_>>();
    rows.sort_by(|left, right| (left.domain, &left.key).cmp(&(right.domain, &right.key)));
    Ok(Collected { rows, reports })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nemo_core::AsrEngineId;
    use nemo_deps::store::ReceiptSource;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Magasin temporaire : `resources/` et son sous-dossier des modèles ASR.
    fn roots() -> Result<(tempfile::TempDir, ResourceStore, std::path::PathBuf), std::io::Error> {
        let directory = tempfile::tempdir()?;
        let store = ResourceStore::new(directory.path());
        let models = directory.path().join(nemo_asr::resources::MODELS_DIRECTORY);
        Ok((directory, store, models))
    }

    fn publish_typst(store: &ResourceStore, bytes: &[u8]) -> TestResult {
        let lock = store.lock(&resource_key(ResourceId::Typst))?;
        let staging = store.staging(&lock)?;
        std::fs::create_dir(staging.path().join("bin"))?;
        std::fs::write(staging.path().join("bin/typst"), bytes)?;
        let source = ReceiptSource {
            kind: "download".to_owned(),
            location: "test".to_owned(),
            digest: None,
        };
        store.publish(&lock, staging, "0.0.0", "linux", source, Some("bin/typst"))?;
        Ok(())
    }

    fn row<'a>(collected: &'a Collected, key: &str) -> Result<&'a VerifyRow, String> {
        collected
            .rows
            .iter()
            .find(|row| row.key == key)
            .ok_or_else(|| format!("{key} absent de {:?}", collected.rows))
    }

    fn assert_runnable(text: &str) {
        use crate::cli::Cli;
        use clap::Parser;
        let commands = text.split('`').skip(1).step_by(2).collect::<Vec<_>>();
        assert!(!commands.is_empty(), "aucune commande dans : {text}");
        for command in commands {
            let arguments = command.split_whitespace().collect::<Vec<_>>();
            assert!(Cli::try_parse_from(&arguments).is_ok(), "commande refusée : {command}");
        }
    }

    #[test]
    fn a_clean_store_has_no_row() -> TestResult {
        let (_directory, store, models) = roots()?;
        let collected = collect(&store, &models, &[])?;
        assert!(collected.rows.is_empty() && collected.reports.is_empty());
        Ok(())
    }

    #[test]
    fn an_unreadable_pointer_is_reported_without_hiding_the_other_resources() -> TestResult {
        let (directory, store, models) = roots()?;
        publish_typst(&store, b"binaire")?;
        let key = resource_key(ResourceId::DeepFilter);
        std::fs::create_dir_all(directory.path().join(key.as_str()))?;
        std::fs::write(directory.path().join(key.as_str()).join("current.json"), b"{tronqu")?;
        let collected = collect(&store, &models, &[])?;
        assert_eq!(row(&collected, "typst")?.state, VerifyState::Intact);
        let broken = row(&collected, key.as_str())?;
        assert_eq!(broken.state, VerifyState::Damaged);
        assert!(broken.repair.is_some());
        Ok(())
    }

    #[test]
    fn a_damaged_tool_receipt_is_reported_in_the_tools_domain() -> TestResult {
        let (_directory, store, models) = roots()?;
        publish_typst(&store, b"binaire")?;
        let clean = collect(&store, &models, &[])?;
        assert_eq!(row(&clean, "typst")?.state, VerifyState::Intact);

        let entry = store
            .current(&resource_key(ResourceId::Typst))?
            .and_then(|installed| installed.entry_point)
            .ok_or("point d'entrée absent")?;
        std::fs::write(entry, b"autre chose")?;
        let collected = collect(&store, &models, &[])?;
        let typst = row(&collected, "typst")?;
        assert_eq!((typst.domain, typst.state), (VerifyDomain::Tools, VerifyState::Damaged));
        let repair = typst.repair.as_deref().ok_or("réparation absente")?;
        assert!(repair.starts_with("`nemo deps tools remove typst"), "{repair}");
        assert_runnable(repair);
        assert_eq!(collected.reports.len(), 1);
        Ok(())
    }

    #[test]
    fn an_unverified_asr_model_is_a_warning_naming_the_online_check() -> TestResult {
        let (_directory, store, models) = roots()?;
        let descriptor = MODEL_ARTIFACTS
            .iter()
            .find(|descriptor| descriptor.engine == AsrEngineId::WhisperCpp)
            .copied()
            .ok_or("aucun modèle whisper.cpp")?;
        let nemo_core::ResolvedModelArtifact::File { path, .. } = descriptor.resolve_path(&models)
        else {
            return Err("un modèle whisper.cpp est un fichier".into());
        };
        std::fs::create_dir_all(path.parent().ok_or("sans dossier parent")?)?;
        std::fs::write(&path, b"poids")?;
        let collected = collect(&store, &models, &[])?;
        let key = format!(
            "{}/{}/{}",
            nemo_asr::resources::MODELS_DIRECTORY,
            descriptor.engine.as_str(),
            descriptor.model.as_str()
        );
        let model = row(&collected, &key)?;
        assert_eq!((model.domain, model.state), (VerifyDomain::AsrModels, VerifyState::Warning));
        assert!(model.problems[0].contains("en ligne"), "{:?}", model.problems);
        let repair = model.repair.as_deref().ok_or("commande absente")?;
        assert!(repair.contains("nemo deps asr-models verify"), "{repair}");
        assert_runnable(repair);
        assert!(collected.rows.iter().all(|row| row.state != VerifyState::Damaged));
        Ok(())
    }

    #[test]
    fn an_altered_vad_without_receipt_is_damaged() -> TestResult {
        let (_directory, store, models) = roots()?;
        let artifact = AUXILIARY_ARTIFACTS[0];
        let path = artifact.path(&models);
        std::fs::create_dir_all(path.parent().ok_or("sans dossier parent")?)?;
        std::fs::write(&path, b"pas le bon fichier")?;
        let collected = collect(&store, &models, &[])?;
        let key = format!(
            "{}/{}/{}",
            nemo_asr::resources::MODELS_DIRECTORY,
            artifact.engine.as_str(),
            artifact.id
        );
        let vad = row(&collected, &key)?;
        assert_eq!((vad.domain, vad.state), (VerifyDomain::AsrModels, VerifyState::Damaged));
        let repair = vad.repair.as_deref().ok_or("réparation absente")?;
        assert_eq!(repair, "`nemo deps asr-models download silero-vad`");
        assert_runnable(repair);
        Ok(())
    }

    #[test]
    fn voice_enhancement_checks_become_rows_of_their_own_domain() -> TestResult {
        let (_directory, store, models) = roots()?;
        let checks = [
            VoiceEnhancementCheck {
                method: nemo_core::VoiceEnhancementMethod::Rnnoise,
                key: RNNOISE_STORE_KEY.to_owned(),
                version: None,
                problems: vec!["bd.rnnn : empreinte différente".to_owned()],
            },
            VoiceEnhancementCheck {
                method: nemo_core::VoiceEnhancementMethod::DeepFilter,
                key: "deep_filter".to_owned(),
                version: Some("0.5.6".to_owned()),
                problems: Vec::new(),
            },
        ];
        let collected = collect(&store, &models, &checks)?;
        let rnnoise = row(&collected, RNNOISE_STORE_KEY)?;
        assert_eq!(rnnoise.domain, VerifyDomain::VoiceEnhancement);
        assert_eq!(rnnoise.state, VerifyState::Damaged);
        assert_eq!(
            rnnoise.repair.as_deref(),
            Some("`nemo deps voice-enhancement install rnnoise`")
        );
        let deep_filter = row(&collected, "deep_filter")?;
        assert_eq!(deep_filter.state, VerifyState::Intact);
        assert_eq!(deep_filter.version.as_deref(), Some("0.5.6"));
        // Les deux lignes tombent dans le domaine des débruiteurs vocaux.
        assert!(collected.rows.iter().all(|row| row.domain == VerifyDomain::VoiceEnhancement));
        Ok(())
    }

    #[test]
    fn rows_for_the_same_key_are_merged_with_the_worst_state() {
        let mut rows = Rows::default();
        rows.record("typst", Some("1".to_owned()), 3, VerifyState::Intact, Vec::new(), None);
        rows.record(
            "typst",
            None,
            0,
            VerifyState::Damaged,
            vec!["abîmé".to_owned()],
            Some("`nemo deps tools install typst`".to_owned()),
        );
        rows.record("typst", None, 0, VerifyState::Warning, vec!["abîmé".to_owned()], None);
        assert_eq!(rows.0.len(), 1);
        let merged = &rows.0["typst"];
        assert_eq!(merged.state, VerifyState::Damaged);
        assert_eq!(merged.version.as_deref(), Some("1"));
        assert_eq!(merged.checked_files, 3);
        assert_eq!(merged.problems, ["abîmé"]);
        assert!(merged.repair.is_some());
    }
}
