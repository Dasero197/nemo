//! Écriture du manifeste d'une capture et marquage d'une capture en échec.

use super::*;

impl NemoApp {
    pub(super) fn mark_audio_capture_failed(
        &self,
        manifest: &mut AudioCaptureManifest,
        code: &str,
        message: &str,
    ) -> Result<(), AppError> {
        manifest.state = "failed".to_owned();
        manifest.failure = Some(message.to_owned());
        manifest.updated_at = Utc::now().to_rfc3339();
        let manifest_result = self.write_audio_capture_manifest(manifest);
        let job_result = self.fail_processing_job(&manifest.job_id, code, message);
        manifest_result?;
        job_result?;
        Ok(())
    }

    pub(super) fn write_audio_capture_manifest(
        &self,
        manifest: &AudioCaptureManifest,
    ) -> Result<(), AppError> {
        let bytes = serde_json::to_vec_pretty(manifest).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du manifeste de capture : {error}"))
        })?;
        self.vault.write_atomic(&manifest.manifest_path, &bytes)?;
        Ok(())
    }
}
