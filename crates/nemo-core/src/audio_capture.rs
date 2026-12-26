use std::{path::PathBuf, time::Duration};

use serde::{Deserialize, Serialize};

use crate::CoreResult;

/// Configuration d'entrée réellement rapportée par le périphérique audio.
///
/// Le format est conservé sous forme textuelle afin que `nemo-core` ne dépende
/// pas des enums ou types natifs de CPAL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioInputConfiguration {
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub sample_format: String,
}

/// Périphérique capable de fournir un flux audio entrant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioInputDevice {
    pub id: Option<String>,
    pub name: String,
    pub is_default: bool,
    pub default_config: Option<AudioInputConfiguration>,
    pub configuration_error: Option<String>,
}

/// Options d'ouverture d'une capture audio locale.
///
/// Les chemins sont fournis par la couche applicative après création d'un
/// répertoire de staging propre au vault. Le moteur ne choisit jamais un
/// chemin utilisateur arbitraire.
#[derive(Debug, Clone)]
pub struct AudioCaptureOptions {
    pub device_id: Option<String>,
    pub partial_path: PathBuf,
    pub ready_path: PathBuf,
    /// Capacité de la file, exprimée en frames (une frame = un échantillon par canal).
    pub queue_capacity_frames: usize,
    pub checkpoint_interval: Duration,
}

impl AudioCaptureOptions {
    /// Valeurs par défaut raisonnables pour une capture interactive.
    #[must_use]
    pub fn new(partial_path: PathBuf, ready_path: PathBuf) -> Self {
        Self {
            device_id: None,
            partial_path,
            ready_path,
            queue_capacity_frames: 96_000,
            checkpoint_interval: Duration::from_secs(2),
        }
    }
}

/// Résultat finalisé d'une capture PCM WAV.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioCaptureResult {
    pub output_path: PathBuf,
    pub device_id: Option<String>,
    pub device_name: String,
    pub input_sample_format: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub frames_written: u64,
    pub duration_ms: u64,
    pub size_bytes: u64,
    /// Plus grande amplitude absolue enregistrée (échantillons PCM 16 bits, 0 à 32 768) ;
    /// absente des captures qui ne la mesurent pas (anciens manifestes, reprises).
    #[serde(default)]
    pub peak_amplitude: Option<u16>,
}

impl AudioCaptureResult {
    /// Vrai quand toute la capture n'est que du silence numérique exact : le système fournit
    /// alors des zéros, typiquement parce que l'accès au microphone est refusé.
    #[must_use]
    pub fn is_silent(&self) -> bool {
        self.frames_written > 0 && self.peak_amplitude == Some(0)
    }
}

/// Port contrôlable d'une session d'enregistrement.
///
/// `stop` consomme la session : une finalisation normale ne peut donc être
/// demandée qu'une seule fois. L'abandon/drop conserve le fichier `.partial`.
pub trait AudioCaptureSession: Send {
    /// Retourne immédiatement une erreur si le callback, le périphérique ou le writer a échoué.
    fn check_status(&self) -> CoreResult<()>;
    fn pause(&mut self) -> CoreResult<()>;
    fn resume(&mut self) -> CoreResult<()>;
    fn frames_written(&self) -> u64;
    /// Plus grande amplitude absolue reçue jusqu'ici ; `None` si la session ne la mesure pas.
    fn peak_amplitude(&self) -> Option<u16> {
        None
    }
    fn stop(self: Box<Self>) -> CoreResult<AudioCaptureResult>;
}

/// Port d'accès aux périphériques et de capture audio locale.
pub trait AudioCaptureEngine: Send + Sync {
    /// Une liste vide est valide lorsqu'aucun périphérique d'entrée n'est disponible.
    fn list_input_devices(&self) -> CoreResult<Vec<AudioInputDevice>>;

    /// Ouvre une capture et renvoie une session explicitement contrôlable.
    fn start_capture(
        &self,
        options: AudioCaptureOptions,
    ) -> CoreResult<Box<dyn AudioCaptureSession>>;
}

#[cfg(test)]
mod tests {
    use super::{
        AudioCaptureEngine, AudioCaptureOptions, AudioCaptureResult, AudioCaptureSession,
        AudioInputConfiguration, AudioInputDevice,
    };
    use crate::{CoreError, CoreResult};
    use std::path::PathBuf;

    struct FakeSession;

    impl AudioCaptureSession for FakeSession {
        fn check_status(&self) -> CoreResult<()> {
            Ok(())
        }
        fn pause(&mut self) -> CoreResult<()> {
            Ok(())
        }
        fn resume(&mut self) -> CoreResult<()> {
            Ok(())
        }
        fn frames_written(&self) -> u64 {
            48_000
        }
        fn stop(self: Box<Self>) -> CoreResult<AudioCaptureResult> {
            Ok(AudioCaptureResult {
                output_path: PathBuf::from("capture.ready.wav"),
                device_id: Some("test:microphone-1".to_owned()),
                device_name: "Microphone de test".to_owned(),
                input_sample_format: "F32".to_owned(),
                sample_rate_hz: 48_000,
                channels: 1,
                frames_written: 48_000,
                duration_ms: 1_000,
                size_bytes: 96_044,
                peak_amplitude: Some(1_200),
            })
        }
    }

    struct FakeAudioCaptureEngine;

    impl AudioCaptureEngine for FakeAudioCaptureEngine {
        fn list_input_devices(&self) -> CoreResult<Vec<AudioInputDevice>> {
            Ok(vec![AudioInputDevice {
                id: Some("test:microphone-1".to_owned()),
                name: "Microphone de test".to_owned(),
                is_default: true,
                default_config: Some(AudioInputConfiguration {
                    sample_rate_hz: 48_000,
                    channels: 2,
                    sample_format: "F32".to_owned(),
                }),
                configuration_error: None,
            }])
        }

        fn start_capture(
            &self,
            _options: AudioCaptureOptions,
        ) -> CoreResult<Box<dyn AudioCaptureSession>> {
            Ok(Box::new(FakeSession))
        }
    }

    struct EmptyAudioCaptureEngine;

    impl AudioCaptureEngine for EmptyAudioCaptureEngine {
        fn list_input_devices(&self) -> CoreResult<Vec<AudioInputDevice>> {
            Ok(Vec::new())
        }

        fn start_capture(
            &self,
            _options: AudioCaptureOptions,
        ) -> CoreResult<Box<dyn AudioCaptureSession>> {
            Err(CoreError::Conflict("aucun périphérique d'entrée audio disponible".to_owned()))
        }
    }

    #[test]
    fn no_available_microphone_is_a_valid_empty_result() {
        let engine = EmptyAudioCaptureEngine;
        let devices = engine.list_input_devices();
        assert!(devices.as_ref().is_ok_and(|items| items.is_empty()));
    }

    #[test]
    fn input_device_contract_is_serializable_and_adapter_independent() {
        let engine: &dyn AudioCaptureEngine = &FakeAudioCaptureEngine;
        let devices = engine.list_input_devices().unwrap_or_default();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id.as_deref(), Some("test:microphone-1"));
        assert!(devices[0].is_default);
        assert_eq!(
            devices[0].default_config.as_ref().map(|config| config.sample_rate_hz),
            Some(48_000)
        );

        let json = serde_json::to_string(&devices[0]);
        assert!(json.is_ok());
        let restored = json.and_then(|value| serde_json::from_str::<AudioInputDevice>(&value));
        assert_eq!(restored.ok(), Some(devices[0].clone()));
    }

    #[test]
    fn capture_session_contract_is_object_safe_and_consumed_on_stop() {
        let engine: &dyn AudioCaptureEngine = &FakeAudioCaptureEngine;
        let options = AudioCaptureOptions::new(
            PathBuf::from("capture.partial.wav"),
            PathBuf::from("capture.ready.wav"),
        );
        let session = engine.start_capture(options);
        assert!(session.is_ok());
        let mut session = session.unwrap_or_else(|_| Box::new(FakeSession));
        assert_eq!(session.frames_written(), 48_000);
        assert!(session.check_status().is_ok());
        assert!(session.pause().is_ok());
        assert!(session.resume().is_ok());
        let result = session.stop();
        assert!(result.is_ok_and(|value| value.frames_written == 48_000));
    }
}
