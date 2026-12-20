//! Débruiteurs vocaux neuronaux : état et installation de leurs ressources.
//!
//! Ces opérations ne touchent aucun vault : les modèles vivent dans le magasin
//! de ressources de l'utilisateur. Le débruitage lui-même passe par la
//! normalisation audio, à la demande explicite de l'utilisateur.

use std::path::PathBuf;

use nemo_core::{CoreError, ProgressCallback, VoiceEnhancementMethod};
use nemo_media::voice_enhancement::{
    RNNOISE_INSTALL_COMMAND, RNNOISE_MODELS_REPOSITORY, RNNOISE_MODELS_REVISION,
    install_rnnoise_models, rnnoise_models_directory, rnnoise_models_present, user_resources_root,
    verify_rnnoise_models,
};
use serde::Serialize;

use crate::AppError;

pub use nemo_media::voice_enhancement::RnnoiseModelsReport;

/// Méthodes de débruitage vocal disponibles.
pub const VOICE_ENHANCEMENT_METHODS: [VoiceEnhancementMethod; 1] =
    [VoiceEnhancementMethod::Rnnoise];

/// État des ressources d'un débruiteur vocal.
#[derive(Debug, Clone, Serialize)]
pub struct VoiceEnhancementStatus {
    pub method: VoiceEnhancementMethod,
    /// `installed`, `missing` ou `damaged`.
    pub state: &'static str,
    /// Source épinglée des ressources.
    pub source: String,
    pub directory: PathBuf,
    pub detail: String,
}

/// Résultat d'une installation.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum VoiceEnhancementInstallReport {
    Rnnoise(RnnoiseModelsReport),
}

/// État de chaque débruiteur vocal, en lecture seule.
pub fn voice_enhancement_status() -> Result<Vec<VoiceEnhancementStatus>, AppError> {
    let root = user_resources_root()?;
    Ok(VOICE_ENHANCEMENT_METHODS
        .into_iter()
        .map(|method| match method {
            VoiceEnhancementMethod::Rnnoise => {
                let directory = rnnoise_models_directory(&root);
                let source = format!("{RNNOISE_MODELS_REPOSITORY}@{RNNOISE_MODELS_REVISION}");
                let (state, detail) = if !rnnoise_models_present(&root) {
                    (
                        "missing",
                        format!(
                            "modèles RNNoise non installés (facultatif) ; `{RNNOISE_INSTALL_COMMAND}`"
                        ),
                    )
                } else {
                    match verify_rnnoise_models(&root) {
                        Ok(_) => ("installed", "six modèles RNNoise vérifiés".to_owned()),
                        Err(error) => ("damaged", error.to_string()),
                    }
                };
                VoiceEnhancementStatus { method, state, source, directory, detail }
            }
        })
        .collect())
}

/// Installe les ressources d'un débruiteur vocal (téléchargements épinglés et
/// vérifiés). Des ressources déjà installées et intègres sont seulement
/// revérifiées.
pub fn install_voice_enhancement(
    method: VoiceEnhancementMethod,
    progress: &mut ProgressCallback<'_>,
) -> Result<VoiceEnhancementInstallReport, AppError> {
    match method {
        VoiceEnhancementMethod::Rnnoise => {
            let root = user_resources_root()?;
            install_rnnoise_models(&root, progress)
                .map(VoiceEnhancementInstallReport::Rnnoise)
                .map_err(|error: CoreError| error.into())
        }
    }
}
