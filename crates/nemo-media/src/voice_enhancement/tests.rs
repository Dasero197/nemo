use std::{
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    thread::{self, JoinHandle},
};

use nemo_core::{ExecutionProgress, RnnoiseModel};
use nemo_deps::{
    integrity::{DigestAlgorithm, Hasher},
    transfer::HttpClient,
};

use super::{
    PinnedModel, RNNOISE_INSTALL_COMMAND, RNNOISE_MODELS_REVISION, install_models_from,
    rnnoise_models_directory, rnnoise_models_present, verify_model_in, verify_models_in,
    verify_rnnoise_model,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
/// Fichiers servis par le serveur HTTP local : chemin d'URL et contenu.
type ServedFiles = Vec<(String, Vec<u8>)>;

fn sha256(bytes: &[u8]) -> Result<&'static str, Box<dyn std::error::Error>> {
    let mut hasher = Hasher::new(DigestAlgorithm::Sha256, None)?;
    hasher.update(bytes);
    Ok(Box::leak(hasher.finish().into_boxed_str()))
}

/// Serveur HTTP local : sert `files` (chemin, contenu) pour `requests` requêtes.
fn serve(files: ServedFiles, requests: usize) -> std::io::Result<(String, JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let base = format!("http://{}", listener.local_addr()?);
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(requests) {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => request.extend_from_slice(&buffer[..read]),
                }
            }
            let request = String::from_utf8_lossy(&request);
            let path = request.split_whitespace().nth(1).unwrap_or_default().to_owned();
            let response = match files.iter().find(|(served, _)| *served == path) {
                Some((_, body)) => {
                    let mut response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    response.extend_from_slice(body);
                    response
                }
                None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            };
            let _ = stream.write_all(&response);
        }
    });
    Ok((base, handle))
}

fn fake_models() -> Result<(Vec<PinnedModel>, ServedFiles), Box<dyn std::error::Error>> {
    let mut pins = Vec::new();
    let mut files = Vec::new();
    for (model, body) in
        [(RnnoiseModel::Sh, b"modele sh".to_vec()), (RnnoiseModel::Std, b"modele std".to_vec())]
    {
        pins.push(PinnedModel { model, size: body.len() as u64, sha256: sha256(&body)? });
        files.push((format!("/{RNNOISE_MODELS_REVISION}/{}", model.file_name()), body));
    }
    Ok((pins, files))
}

#[test]
fn a_missing_model_names_the_install_command() -> TestResult {
    let root = tempfile::tempdir()?;
    let error = verify_rnnoise_model(root.path(), RnnoiseModel::Sh)
        .err()
        .ok_or("un modèle absent doit être refusé")?;
    assert!(error.to_string().contains(RNNOISE_INSTALL_COMMAND));
    assert!(!rnnoise_models_present(root.path()));
    Ok(())
}

#[test]
fn install_downloads_verifies_and_publishes_the_pinned_models() -> TestResult {
    let root = tempfile::tempdir()?;
    let (pins, files) = fake_models()?;
    let (base, server) = serve(files.clone(), pins.len())?;
    let http = HttpClient::allowing_loopback_http()?;
    let mut events = Vec::new();
    let report = {
        let mut progress = |event: ExecutionProgress| events.push(event);
        install_models_from(root.path(), &base, &http, &pins, &mut progress)?
    };
    let _ = server.join();
    assert_eq!(report.status, "downloaded");
    assert_eq!(report.directory, rnnoise_models_directory(root.path()));
    assert_eq!(verify_models_in(root.path(), &pins)?, report.directory);
    assert!(report.directory.join("NOTICE.txt").is_file());
    assert!(events.iter().any(|event| event.percent == Some(100)));

    // Déjà installés et intègres : seulement revérifiés, sans téléchargement.
    let mut no_progress = |_event: ExecutionProgress| {};
    let again =
        install_models_from(root.path(), "http://127.0.0.1:9", &http, &pins, &mut no_progress)?;
    assert_eq!(again.status, "already_installed");

    // Un modèle altéré est refusé, puis remplacé par une nouvelle installation.
    let altered = report.directory.join(RnnoiseModel::Sh.file_name());
    std::fs::write(&altered, b"modele SH")?;
    assert!(verify_model_in(root.path(), &pins, RnnoiseModel::Sh).is_err());
    let (base, server) = serve(files, pins.len())?;
    let repaired = install_models_from(root.path(), &base, &http, &pins, &mut no_progress)?;
    let _ = server.join();
    assert_eq!(repaired.status, "downloaded");
    assert!(verify_model_in(root.path(), &pins, RnnoiseModel::Sh).is_ok());
    Ok(())
}

#[test]
fn a_tampered_download_is_refused_and_nothing_is_published() -> TestResult {
    let root = tempfile::tempdir()?;
    let (pins, mut files) = fake_models()?;
    if let Some((_, body)) = files.first_mut() {
        *body = b"modele falsifie".to_vec();
    }
    let (base, server) = serve(files, 1)?;
    let http = HttpClient::allowing_loopback_http()?;
    let mut no_progress = |_event: ExecutionProgress| {};
    assert!(install_models_from(root.path(), &base, &http, &pins, &mut no_progress).is_err());
    let _ = server.join();
    assert!(!rnnoise_models_present(root.path()));
    Ok(())
}

#[test]
fn the_model_directory_follows_the_resource_store_layout() {
    let directory = rnnoise_models_directory(Path::new("/data/resources"));
    assert_eq!(
        directory,
        Path::new("/data/resources/audio-models/rnnoise").join(RNNOISE_MODELS_REVISION)
    );
}
