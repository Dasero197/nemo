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

#[cfg(unix)]
use super::deep_filter::{
    DeepFilterOrigin, DeepFilterProgram, DeepFilterState, inspect_deep_filter_with, ready_or_error,
};
use super::{
    PINNED_MODELS, PinnedModel, RNNOISE_INSTALL_COMMAND, RNNOISE_MODELS_REPOSITORY,
    RNNOISE_MODELS_REVISION, VoiceEnhancementResourceState, inspect_models_in, install_models_from,
    rnnoise_models_directory, rnnoise_models_present, rnnoise_notice, verify_model_in,
    verify_models_in, verify_rnnoise_model,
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
fn a_version_directory_without_receipt_is_not_an_installation_by_nemo() -> TestResult {
    let root = tempfile::tempdir()?;
    std::fs::create_dir_all(rnnoise_models_directory(root.path()))?;
    assert!(!rnnoise_models_present(root.path()));
    assert_eq!(
        inspect_models_in(root.path(), &PINNED_MODELS, None).state,
        VoiceEnhancementResourceState::Missing
    );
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
    assert!(rnnoise_models_present(root.path()));
    assert_eq!(report.directory, rnnoise_models_directory(root.path()));
    assert_eq!(verify_models_in(root.path(), &pins)?, report.directory);
    let notice = std::fs::read_to_string(report.directory.join("NOTICE.txt"))?;
    for pin in &pins {
        assert!(notice.contains(pin.model.file_name()));
        assert!(notice.contains(pin.sha256));
    }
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

#[test]
fn model_inspection_distinguishes_missing_installed_and_damaged() -> TestResult {
    let root = tempfile::tempdir()?;
    let (pins, files) = fake_models()?;

    let missing = inspect_models_in(root.path(), &pins, None);
    assert_eq!(missing.state, VoiceEnhancementResourceState::Missing);
    assert!(missing.detail.contains(RNNOISE_INSTALL_COMMAND), "{}", missing.detail);

    let (base, server) = serve(files, pins.len())?;
    let http = HttpClient::allowing_loopback_http()?;
    let mut no_progress = |_event: ExecutionProgress| {};
    install_models_from(root.path(), &base, &http, &pins, &mut no_progress)?;
    let _ = server.join();
    let installed = inspect_models_in(root.path(), &pins, None);
    assert_eq!(installed.state, VoiceEnhancementResourceState::Installed);
    assert_eq!(installed.directory, rnnoise_models_directory(root.path()));

    // Seul le modèle demandé est vérifié : un autre altéré ne bloque pas.
    std::fs::write(installed.directory.join(RnnoiseModel::Sh.file_name()), b"modele SH")?;
    let one = inspect_models_in(root.path(), &pins, Some(RnnoiseModel::Std));
    assert_eq!(one.state, VoiceEnhancementResourceState::Installed);
    let all = inspect_models_in(root.path(), &pins, None);
    assert_eq!(all.state, VoiceEnhancementResourceState::Damaged);
    assert!(all.detail.contains(RNNOISE_INSTALL_COMMAND), "{}", all.detail);
    Ok(())
}

#[test]
fn resource_states_keep_their_json_names() -> TestResult {
    for (state, name) in [
        (VoiceEnhancementResourceState::Installed, "installed"),
        (VoiceEnhancementResourceState::Missing, "missing"),
        (VoiceEnhancementResourceState::Damaged, "damaged"),
        (VoiceEnhancementResourceState::Unusable, "unusable"),
    ] {
        assert_eq!(serde_json::to_value(state)?, name);
    }
    Ok(())
}

#[cfg(unix)]
mod deep_filter {
    use std::{ffi::OsString, os::unix::fs::PermissionsExt, path::Path};

    use nemo_deps::{
        Abi, Arch, Environment, Os, ResourceId, ResourceStore, SystemRunner, Target, resource_key,
        store::ReceiptSource,
    };

    use super::*;

    fn linux() -> Environment {
        Environment::bare(Target::new(Os::Linux, Arch::X86_64, Abi::Gnu))
    }

    fn script(path: &Path, version: &str) -> TestResult {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, format!("#!/bin/sh\necho '{version}'\n"))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    /// Publie dans le magasin un `deep-filter` qui n'est pas l'asset épinglé.
    fn publish_managed(root: &Path, version: &str) -> TestResult {
        let store = ResourceStore::new(root);
        let lock = store.lock(&resource_key(ResourceId::DeepFilter))?;
        let staging = store.staging(&lock)?;
        script(&staging.path().join("bin/deep-filter"), "deep_filter 0.5.6")?;
        let source =
            ReceiptSource { kind: "download".to_owned(), location: "x".to_owned(), digest: None };
        store.publish(&lock, staging, version, "linux", source, Some("bin/deep-filter"))?;
        Ok(())
    }

    fn inspect(env: &Environment, program: Option<&Path>, root: &Path) -> DeepFilterState {
        inspect_deep_filter_with(env, &SystemRunner::default(), program, root)
            .unwrap_or_else(|error| DeepFilterState::Unusable(error.to_string()))
    }

    #[test]
    fn a_tampered_managed_deep_filter_is_damaged_and_refused() -> TestResult {
        let root = tempfile::tempdir()?;
        // Il répond `deep_filter 0.5.6`, mais ses octets ne sont pas ceux de l'asset épinglé.
        publish_managed(root.path(), "0.5.6")?;
        let state = inspect(&linux(), None, root.path());
        let DeepFilterState::Damaged(reason) = &state else {
            return Err(format!("état altéré attendu : {state:?}").into());
        };
        assert!(reason.contains("empreinte différente"), "{reason}");
        let error = ready_or_error(state).err().ok_or("une copie altérée doit être refusée")?;
        let message = error.to_string();
        assert!(message.contains("altéré"), "{message}");
        assert!(message.contains(super::super::DEEP_FILTER_INSTALL_COMMAND), "{message}");
        Ok(())
    }

    #[test]
    fn a_managed_deep_filter_with_another_version_is_damaged() -> TestResult {
        let root = tempfile::tempdir()?;
        publish_managed(root.path(), "0.5.7")?;
        let state = inspect(&linux(), None, root.path());
        assert!(
            matches!(&state, DeepFilterState::Damaged(reason) if reason.contains("0.5.7")),
            "{state:?}"
        );
        Ok(())
    }

    #[test]
    fn an_override_deep_filter_is_accepted_unpinned_and_recorded() -> TestResult {
        let root = tempfile::tempdir()?;
        let program = root.path().join("choisi/deep-filter");
        script(&program, "deep_filter 0.5.6")?;
        let mut env = linux();
        env.vars.insert("NEMO_DEEP_FILTER_BIN".to_owned(), OsString::from(&program));
        let DeepFilterState::Ready(found) = inspect(&env, None, root.path()) else {
            return Err("un exécutable imposé doit être accepté".into());
        };
        assert_eq!(found.origin, DeepFilterOrigin::Override);
        assert!(!found.origin.is_pinned());
        let provenance = found.provenance();
        assert!(provenance.contains("non épinglé"), "{provenance}");
        assert!(provenance.contains(&format!("sha256:{}", found.sha256)), "{provenance}");
        Ok(())
    }

    #[test]
    fn a_path_deep_filter_is_system_provided_and_an_old_one_is_unusable() -> TestResult {
        let root = tempfile::tempdir()?;
        let bin = root.path().join("bin");
        script(&bin.join("deep-filter"), "deep_filter 0.5.6")?;
        let mut env = linux();
        env.path_dirs = vec![bin.clone()];
        let DeepFilterState::Ready(found) = inspect(&env, None, &root.path().join("store")) else {
            return Err("un exécutable du PATH doit être accepté".into());
        };
        assert_eq!(found.origin, DeepFilterOrigin::System);
        assert!(found.provenance().contains("fourni par le système"));

        script(&bin.join("deep-filter"), "deep_filter 0.5.5")?;
        let state = inspect(&env, None, &root.path().join("store"));
        assert!(matches!(state, DeepFilterState::Unusable(reason) if reason.contains("0.5.6")));
        Ok(())
    }

    #[test]
    fn an_unusable_override_asks_to_fix_the_variable_not_to_install() -> TestResult {
        let root = tempfile::tempdir()?;
        let mut env = linux();
        env.vars.insert(
            "NEMO_DEEP_FILTER_BIN".to_owned(),
            OsString::from(root.path().join("absent/deep-filter")),
        );
        let state = inspect(&env, None, root.path());
        let DeepFilterState::Overridden { variable, .. } = &state else {
            return Err(format!("état d'override attendu : {state:?}").into());
        };
        assert_eq!(variable, "NEMO_DEEP_FILTER_BIN");
        let message = ready_or_error(state).err().ok_or("un override inutilisable est refusé")?;
        let message = message.to_string();
        assert!(message.contains("corrige ou retire cette variable"), "{message}");
        assert!(!message.contains(super::super::DEEP_FILTER_INSTALL_COMMAND), "{message}");
        Ok(())
    }

    #[test]
    fn an_explicit_program_is_recorded_as_such() -> TestResult {
        let root = tempfile::tempdir()?;
        let program = root.path().join("deep-filter");
        script(&program, "deep_filter 0.5.6")?;
        let DeepFilterState::Ready(found) = inspect(&linux(), Some(&program), root.path()) else {
            return Err("un chemin imposé doit être accepté".into());
        };
        assert_eq!(found.origin, DeepFilterOrigin::Explicit);
        assert!(found.provenance().ends_with("(non épinglé : chemin imposé)"));
        Ok(())
    }

    #[test]
    fn a_managed_deep_filter_keeps_the_plain_provenance() {
        let program = DeepFilterProgram {
            program: "deep-filter".into(),
            version: "deep_filter 0.5.6".to_owned(),
            sha256: "ab".repeat(32),
            origin: DeepFilterOrigin::Managed,
        };
        assert_eq!(program.provenance(), format!("deep_filter 0.5.6 sha256:{}", "ab".repeat(32)));
        let unpinned = DeepFilterProgram { origin: DeepFilterOrigin::System, ..program };
        assert_eq!(
            unpinned.provenance(),
            format!(
                "deep_filter 0.5.6 sha256:{} (non épinglé : fourni par le système)",
                "ab".repeat(32)
            )
        );
    }

    #[test]
    fn the_deep_filter_lease_guards_the_managed_copy_only() -> TestResult {
        let root = tempfile::tempdir()?;
        let store = nemo_deps::ResourceStore::new(root.path().to_path_buf());
        let key = nemo_deps::resource_key(nemo_deps::ResourceId::DeepFilter);
        let _lock = store.lock(&key)?;
        let refused = crate::voice_enhancement::lease_deep_filter(None, root.path()).err();
        assert!(matches!(refused, Some(nemo_core::CoreError::Conflict(_))), "{refused:?}");
        let imposed = crate::voice_enhancement::lease_deep_filter(
            Some(Path::new("deep-filter")),
            root.path(),
        )?;
        assert!(imposed.is_none());
        Ok(())
    }
}

fn is_lower_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[test]
fn rnnoise_pins_have_a_valid_shape() {
    assert!(is_lower_hex(RNNOISE_MODELS_REVISION, 40), "la révision doit être un commit complet");
    let mut parts = RNNOISE_MODELS_REPOSITORY.split('/');
    let (owner, repository, rest) = (parts.next(), parts.next(), parts.next());
    assert!(owner.is_some_and(|name| !name.is_empty()));
    assert!(repository.is_some_and(|name| !name.is_empty()));
    assert!(rest.is_none(), "le dépôt s'écrit `propriétaire/dépôt`");
    let mut digests = std::collections::BTreeSet::new();
    for pin in &PINNED_MODELS {
        assert!(pin.size > 0, "{} : taille nulle", pin.model.file_name());
        assert!(is_lower_hex(pin.sha256, 64), "{} : SHA-256 mal formé", pin.model.file_name());
        digests.insert(pin.sha256);
    }
    assert_eq!(digests.len(), PINNED_MODELS.len(), "deux modèles partagent un SHA-256");
}

#[test]
fn every_rnnoise_model_is_pinned_exactly_once() {
    assert_eq!(PINNED_MODELS.len(), RnnoiseModel::ALL.len());
    for model in RnnoiseModel::ALL {
        let count = PINNED_MODELS.iter().filter(|pin| pin.model == model).count();
        assert_eq!(count, 1, "{} doit être épinglé une fois", model.file_name());
    }
}

#[test]
fn the_notice_is_provenance_only_and_matches_the_pins() {
    let notice = rnnoise_notice(&PINNED_MODELS);
    assert!(notice.contains(RNNOISE_MODELS_REPOSITORY));
    assert!(notice.contains(RNNOISE_MODELS_REVISION));
    for pin in &PINNED_MODELS {
        let line = format!("{}  {} octets  {}", pin.model.file_name(), pin.size, pin.sha256);
        assert!(notice.contains(&line), "ligne absente : {line}");
    }
    assert!(notice.contains("https://github.com/xiph/rnnoise"));
    assert!(notice.contains("https://github.com/GregorR/rnnoise-models"));
    for claim in ["BSD", "Copyright", "droit d'auteur", "MIT"] {
        assert!(!notice.contains(claim), "la notice ne doit pas énoncer de licence : {claim}");
    }
}

#[test]
fn docs_dependencies_describes_the_rnnoise_pins() -> TestResult {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/dependencies.md");
    let doc = std::fs::read_to_string(&path)?;
    assert!(doc.contains(RNNOISE_MODELS_REVISION), "docs/dependencies.md : révision RNNoise");
    assert!(doc.contains(RNNOISE_MODELS_REPOSITORY), "docs/dependencies.md : dépôt RNNoise");
    for model in RnnoiseModel::ALL {
        assert!(doc.contains(model.file_name()), "docs/dependencies.md : {}", model.file_name());
    }
    assert!(doc.contains("## Modèles RNNoise"), "docs/dependencies.md : section RNNoise");
    assert!(doc.contains("### DeepFilterNet"), "docs/dependencies.md : section DeepFilterNet");
    Ok(())
}

#[test]
fn store_errors_surface_as_their_message_without_internal_identifiers() {
    let error = super::deps_error(nemo_deps::DepsError::new(
        nemo_deps::ErrorKind::Conflict,
        "une autre opération Nemo modifie déjà voice-enhancement",
    ));
    let text = error.to_string();
    assert!(text.contains("une autre opération Nemo modifie déjà"), "{text}");
    assert!(!text.contains("nemo-deps") && !text.contains("rnnoise_models"), "{text}");
}

#[test]
fn the_rnnoise_lease_and_the_store_exclude_each_other() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    assert!(crate::voice_enhancement::lease_rnnoise_models(root.path())?.is_none());
    crate::voice_enhancement::pin_fake_models(root.path())?;
    let lease = crate::voice_enhancement::lease_rnnoise_models(root.path())?;
    assert!(lease.is_some());
    let removal = crate::voice_enhancement::remove_rnnoise_models(root.path());
    assert!(removal.is_err(), "un retrait doit être refusé sous bail");
    drop(lease);
    let store = nemo_deps::ResourceStore::new(root.path().to_path_buf());
    let key = nemo_deps::ResourceKey::new(crate::voice_enhancement::RNNOISE_STORE_KEY)?;
    let held = store.lock(&key)?;
    let refused = crate::voice_enhancement::lease_rnnoise_models(root.path()).err();
    assert!(matches!(refused, Some(nemo_core::CoreError::Conflict(_))), "{refused:?}");
    drop(held);
    Ok(())
}
