//! Test de fonctionnement de `deep-filter` : une seconde de silence traverse
//! l'exécutable, exactement comme un vrai débruitage.

use super::*;
use nemo_fs::ReadablePath;

/// Dossier, dans le magasin de ressources, où vit le groupe de travail du test.
/// Le point initial le fait ignorer par le magasin.
const SMOKE_DIRECTORY: &str = ".smoke";
/// Délai du débruitage d'une seconde de silence : le chargement du modèle
/// intégré est la partie lente, pas le calcul.
const SMOKE_TIMEOUT: Duration = Duration::from_secs(60);

/// Résultat d'un test de fonctionnement de `deep-filter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepFilterSmokeTest {
    /// Le silence est ressorti, lisible, à 48 kHz.
    Passed,
    /// Le test n'a pas pu avoir lieu (FFmpeg ou FFprobe inutilisable) : ce n'est
    /// pas la faute de `deep-filter`, la raison est donnée. Un arrêt demandé
    /// n'en fait pas partie : il annule le test par une erreur.
    Skipped(String),
}

impl FfmpegAudioEngine {
    /// Fait traiter par `program` une seconde de silence mono à 48 kHz, avec les
    /// arguments d'un vrai débruitage, puis relit la sortie avec FFprobe.
    ///
    /// `program` est lancé directement : cette fonction s'exécute pendant
    /// l'installation, qui tient le verrou exclusif de la ressource, et passer
    /// par le bail partagé de `deep-filter` (`lease_deep_filter`) se heurterait à
    /// ce verrou, donc ferait échouer l'installation elle-même.
    ///
    /// # Errors
    /// Une erreur de `deep-filter` : il échoue, dépasse le délai, ne produit rien
    /// ou produit un audio illisible ou à une autre fréquence.
    pub fn smoke_test_deep_filter(&self, program: &Path) -> CoreResult<DeepFilterSmokeTest> {
        let root = self.resources_root()?.join(SMOKE_DIRECTORY);
        let _swept = nemo_fs::scratch::sweep(&root, nemo_fs::scratch::UNLOCKED_GROUP_MIN_AGE);
        let group = nemo_fs::scratch::ScratchGroup::create(&root).map_err(|error| {
            external_error(
                "deep-filter",
                "smoke_test",
                format!("création du dossier de travail dans {} : {error}", root.readable()),
            )
        })?;
        let result = self.smoke_test_in(program, group.path());
        drop(group);
        // Ne laisse pas de dossier vide dans le magasin.
        let _remove_empty_root = fs::remove_dir(&root);
        result
    }

    fn smoke_test_in(&self, program: &Path, directory: &Path) -> CoreResult<DeepFilterSmokeTest> {
        let silence = directory.join("silence.wav");
        let mut command = Command::new(&self.ffmpeg_program);
        command
            .args(["-hide_banner", "-nostdin", "-y", "-f", "lavfi", "-i"])
            .arg(format!("anullsrc=r={DEEP_FILTER_SAMPLE_RATE_HZ}:cl=mono"))
            .args(["-t", "1", "-c:a", "pcm_s16le"])
            .arg(&silence);
        // Un arrêt demandé n'est pas un test « ignoré » : l'erreur remonte pour
        // que l'installation soit annulée au lieu de publier un binaire non testé.
        let skipped = |error: CoreError| {
            if nemo_shutdown::token().is_requested() {
                Err(error)
            } else {
                Ok(DeepFilterSmokeTest::Skipped(error.to_string()))
            }
        };
        if let Err(error) = run_command(command, self.probe_timeout, "ffmpeg", "deep_filter_smoke")
        {
            return skipped(error);
        }
        if let Err(error) = self.inspect_with_probe(&silence) {
            return skipped(error);
        }

        let denoised_directory = directory.join("denoised");
        nemo_fs::create_dir_private(&denoised_directory).map_err(|error| {
            external_error(
                "deep-filter",
                "smoke_test",
                format!("création de {} : {error}", denoised_directory.readable()),
            )
        })?;
        let mut command = Command::new(program);
        command
            .args(deep_filter_arguments(DeepFilterSettings::default()))
            .arg("-o")
            .arg(&denoised_directory)
            .arg(&silence);
        let output = run_command_with_activity(
            command,
            SMOKE_TIMEOUT,
            "deep-filter",
            "smoke_test",
            CapturePolicy::Discard { keep_tail: DISCARDED_STDOUT_TAIL_BYTES },
            &mut |_event| {},
        )?;
        let denoised = denoised_directory.join("silence.wav");
        ensure_deep_filter_output(&denoised, &denoised_directory, &output.stderr)?;

        let inspection = self.inspect_with_probe(&denoised)?;
        let stream_ok = inspection
            .audio_streams
            .first()
            .is_some_and(|stream| stream.sample_rate_hz == DEEP_FILTER_SAMPLE_RATE_HZ);
        if !stream_ok || inspection.duration_ms == 0 {
            return Err(external_error(
                "deep-filter",
                "smoke_test",
                format!(
                    "la sortie de deep-filter n'est pas un audio à {DEEP_FILTER_SAMPLE_RATE_HZ} Hz \
                     de durée non nulle ({} ms)",
                    inspection.duration_ms
                ),
            ));
        }
        Ok(DeepFilterSmokeTest::Passed)
    }
}
