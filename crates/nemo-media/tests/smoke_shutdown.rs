//! Un arrêt demandé pendant le test de fonctionnement de `deep-filter` annule
//! le test. Le jeton d'arrêt est global au processus et ne se rabaisse pas : ce
//! test vit seul dans son binaire.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use nemo_media::FfmpegAudioEngine;

fn write_executable(path: &Path, body: &str) -> std::io::Result<()> {
    // Seul test de ce binaire : aucun lancement concurrent ne peut voir le
    // fichier encore ouvert en écriture.
    fs::write(path, body)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[test]
fn an_interrupted_smoke_test_is_an_error_not_a_skip() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let ffmpeg = dir.path().join("slow-ffmpeg");
    write_executable(&ffmpeg, "#!/bin/sh\nsleep 30\n")?;
    let deep_filter = dir.path().join("deep-filter");
    write_executable(&deep_filter, "#!/bin/sh\nexit 0\n")?;
    let engine = FfmpegAudioEngine::with_programs(
        ffmpeg.into_os_string(),
        dir.path().join("absent-ffprobe").into_os_string(),
        Duration::from_secs(60),
        Duration::from_secs(60),
    )
    .with_resources_root(dir.path().join("resources"));

    let requester = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        nemo_shutdown::global().request();
    });
    let outcome = engine.smoke_test_deep_filter(&deep_filter);
    requester.join().map_err(|_| "le fil de demande d'arrêt a paniqué")?;

    let error = outcome.err().ok_or("un arrêt doit annuler le test, pas l'ignorer")?;
    assert!(error.to_string().contains("arrêt demandé"), "{error}");
    Ok(())
}
