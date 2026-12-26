//! Artefacts auxiliaires épinglés du catalogue ASR (aujourd'hui Silero VAD pour
//! whisper.cpp).
//!
//! faster-whisper embarque Silero VAD dans son runtime ; whisper.cpp exige un
//! fichier GGML distinct, passé par `--vad-model`. Chaque artefact auxiliaire est
//! un fichier unique épinglé (dépôt et révision Hugging Face immuable, taille,
//! SHA-256) publié dans le magasin des modèles ASR sous
//! `<moteur>/<id>/<révision>/`, avec le même reçu que les modèles Whisper. Il
//! est assez petit pour que sa vérification complète précède chaque usage.

use nemo_fs::ReadablePath;
use std::{
    fs,
    path::{Path, PathBuf},
};

use nemo_core::{CoreError, CoreResult, ExecutionProgress, ProgressCallback};
use nemo_deps::{
    Target,
    store::{ResourceKey, ResourceStore},
    transfer::HttpClient,
};
use serde::Serialize;

use crate::{
    model_catalog::AuxiliaryArtifact,
    model_download::{
        DownloadContext, HUGGING_FACE, MANIFEST_SCHEMA_VERSION, deps_error, download_one,
        http_client, hugging_face_source, model_error,
    },
    model_fs::{
        ensure_directory_tree, path_exists_no_follow, set_private_directory_permissions,
        validate_cache_directory,
    },
    model_lock::AsrModelLock,
    model_manifest::{
        DigestKind, ManifestFile, ManifestReceipt, manifest_sha256, verify_file, write_receipt,
    },
};

/// Résultat de l'installation ou de la vérification d'un artefact auxiliaire.
#[derive(Debug, Clone, Serialize)]
pub struct AuxiliaryReport {
    pub id: &'static str,
    pub repository: &'static str,
    pub revision: &'static str,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub sha256: &'static str,
    /// `downloaded`, `repaired` ou `already_installed`.
    pub status: &'static str,
}

impl AuxiliaryArtifact {
    /// Répertoire de la révision épinglée. Calcul pur, sans accès disque.
    #[must_use]
    pub fn directory(&self, models_root: &Path) -> PathBuf {
        models_root.join(self.engine.as_str()).join(self.id).join(self.revision)
    }

    /// Chemin attendu du fichier. Calcul pur, sans accès disque.
    #[must_use]
    pub fn path(&self, models_root: &Path) -> PathBuf {
        self.directory(models_root).join(self.file)
    }

    /// Commande qui installe l'artefact, ou le répare s'il est altéré.
    #[must_use]
    pub fn repair_command(&self) -> String {
        let id = self.id;
        format!("nemo deps asr-models download {id}")
    }

    fn manifest_file(&self) -> ManifestFile {
        ManifestFile {
            name: self.file.to_owned(),
            size: self.size_bytes,
            digest: self.sha256.to_owned(),
            digest_kind: DigestKind::LfsSha256,
        }
    }

    fn store(&self, models_root: &Path) -> CoreResult<(ResourceStore, ResourceKey)> {
        let (Some(store_root), Some(prefix)) =
            (models_root.parent(), models_root.file_name().and_then(|name| name.to_str()))
        else {
            return Err(model_error("racine des modèles ASR invalide"));
        };
        let key = ResourceKey::new(&format!("{prefix}/{}/{}", self.engine.as_str(), self.id))
            .map_err(deps_error)?;
        Ok((ResourceStore::new(store_root), key))
    }

    fn report(&self, path: PathBuf, status: &'static str) -> AuxiliaryReport {
        AuxiliaryReport {
            id: self.id,
            repository: self.repository,
            revision: self.revision,
            path,
            size_bytes: self.size_bytes,
            sha256: self.sha256,
            status,
        }
    }
}

/// État d'un artefact auxiliaire. Il est assez petit pour être contrôlé en
/// entier (taille et SHA-256) à chaque lecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuxiliaryState {
    /// Présent et identique à la révision épinglée.
    Verified { path: PathBuf },
    /// Aucun dossier pour la révision épinglée.
    Missing,
    /// Présent mais différent de la révision épinglée, ou illisible.
    Altered { problem: String },
}

impl AuxiliaryState {
    /// Libellé stable pour le JSON : `verified`, `missing` ou `altered`.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Verified { .. } => "verified",
            Self::Missing => "missing",
            Self::Altered { .. } => "altered",
        }
    }
}

/// Contrôle complet de l'artefact, sans réseau ni écriture.
#[must_use]
pub fn inspect_auxiliary(models_root: &Path, artifact: &AuxiliaryArtifact) -> AuxiliaryState {
    match path_exists_no_follow(&artifact.directory(models_root)) {
        Ok(false) => AuxiliaryState::Missing,
        Ok(true) => match check(models_root, artifact) {
            Ok(path) => AuxiliaryState::Verified { path },
            Err(error) => AuxiliaryState::Altered { problem: error.to_string() },
        },
        Err(error) => AuxiliaryState::Altered { problem: error.to_string() },
    }
}

fn check(models_root: &Path, artifact: &AuxiliaryArtifact) -> CoreResult<PathBuf> {
    let path = artifact.path(models_root);
    validate_cache_directory(models_root, &artifact.directory(models_root))
        .and_then(|()| verify_file(&path, &artifact.manifest_file()))?;
    Ok(path)
}

/// Vérifie l'artefact installé (répertoires réels, fichier régulier, taille et
/// SHA-256 épinglés) et retourne son chemin. L'erreur donne la commande qui
/// l'installe ou le répare.
pub fn verify_auxiliary(models_root: &Path, artifact: &AuxiliaryArtifact) -> CoreResult<PathBuf> {
    check(models_root, artifact).map_err(|error| {
        CoreError::Conflict(format!(
            "{} ({}) absent ou altéré ({error}) ; installe-le ou répare-le avec `{}`",
            artifact.id,
            artifact.description,
            artifact.repair_command()
        ))
    })
}

/// Retire l'artefact : les versions publiées par le magasin, puis le dossier de
/// la révision épinglée s'il reste (contenu altéré sans reçu). Ce dossier
/// appartient à Nemo : son chemin et son contenu sont fixés par le catalogue.
/// L'appelant tient le verrou exclusif de l'artefact. Retourne vrai si quelque
/// chose a été retiré.
pub fn remove_auxiliary(models_root: &Path, artifact: &AuxiliaryArtifact) -> CoreResult<bool> {
    let (store, key) = artifact.store(models_root)?;
    let mut removed = store.remove(&key).map_err(deps_error)?.is_some();
    let directory = artifact.directory(models_root);
    if path_exists_no_follow(&directory)? {
        validate_cache_directory(models_root, &directory)?;
        fs::remove_dir_all(&directory).map_err(|error| {
            CoreError::Persistence(format!("suppression de {} : {error}", directory.readable()))
        })?;
        removed = true;
    }
    Ok(removed)
}

/// Installe l'artefact s'il manque, et le répare s'il est altéré :
/// téléchargement épinglé et vérifié, puis publication atomique de la même
/// révision (l'ancienne copie est mise de côté puis retirée). Un artefact intact
/// est seulement revérifié, sans réseau.
///
/// Réparer est sûr : l'empreinte est figée dans le binaire et le fichier
/// appartient à Nemo. Les modèles Whisper, eux, ne sont jamais remplacés, car
/// l'utilisateur peut les avoir copiés à la main.
pub fn install_auxiliary_with_progress(
    models_root: &Path,
    artifact: &AuxiliaryArtifact,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<AuxiliaryReport> {
    install_auxiliary_from(&http_client()?, HUGGING_FACE, models_root, artifact, progress)
}

pub(crate) fn install_auxiliary_from(
    http: &HttpClient,
    base_url: &str,
    models_root: &Path,
    artifact: &AuxiliaryArtifact,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<AuxiliaryReport> {
    let _activity = nemo_shutdown::activity(format!("téléchargement de {}", artifact.id));
    set_private_directory_permissions(models_root)?;
    if let AuxiliaryState::Verified { path } = inspect_auxiliary(models_root, artifact) {
        progress(ExecutionProgress::informational(format!(
            "{} déjà installé ; intégrité confirmée",
            artifact.id
        )));
        return Ok(artifact.report(path, "already_installed"));
    }

    // Une transcription qui s'en sert le garde : la réparation attend la fin.
    let _lease = AsrModelLock::try_lock_exclusive_auxiliary(models_root, artifact)?;
    let (store, key) = artifact.store(models_root)?;
    ensure_directory_tree(models_root, &models_root.join(artifact.engine.as_str()))?;
    let lock = store.lock(&key).map_err(deps_error)?;
    // Relu sous les verrous : une autre commande a pu l'installer entre-temps.
    let damage = match inspect_auxiliary(models_root, artifact) {
        AuxiliaryState::Verified { path } => {
            return Ok(artifact.report(path, "already_installed"));
        }
        AuxiliaryState::Missing => None,
        AuxiliaryState::Altered { problem } => Some(problem),
    };
    if let Some(problem) = &damage {
        progress(ExecutionProgress::warning(format!(
            "{} ({}) altéré ({problem}) : réinstallation depuis la révision épinglée",
            artifact.id, artifact.description
        )));
    }
    let downloads = store.downloads(&lock).map_err(deps_error)?.join(artifact.revision);
    ensure_directory_tree(models_root, &downloads)?;

    let expected = artifact.manifest_file();
    let context = DownloadContext {
        base_url,
        http,
        repository: artifact.repository,
        revision: artifact.revision,
        engine: artifact.engine.as_str(),
        model: artifact.id,
        total_size: artifact.size_bytes,
    };
    download_one(&context, &expected, &downloads.join(artifact.file), 0, progress)?;

    let files = vec![expected];
    let manifest_digest = manifest_sha256(&files);
    let receipt = ManifestReceipt {
        schema_version: MANIFEST_SCHEMA_VERSION,
        engine: artifact.engine.as_str().to_owned(),
        model: artifact.id.to_owned(),
        repository: artifact.repository.to_owned(),
        revision: artifact.revision.to_owned(),
        total_size_bytes: artifact.size_bytes,
        manifest_sha256: manifest_digest.clone(),
        files,
    };
    // Reçu puis publication atomique : la fin de l'installation n'est pas coupée.
    let _publishing = nemo_shutdown::protect(format!("installation de {}", artifact.id));
    let staging = store.staging(&lock).map_err(deps_error)?;
    let staged = staging.path().join(artifact.file);
    nemo_fs::rename_retrying(&downloads.join(artifact.file), &staged)
        .map_err(|error| model_error(format!("préparation de {} : {error}", artifact.file)))?;
    write_receipt(staging.path(), &receipt)?;
    verify_file(&staged, &receipt.files[0])?;
    let target =
        Target::current().map_or_else(|_| "unknown".to_owned(), |target| target.to_string());
    let source = hugging_face_source(artifact.repository, artifact.revision, &manifest_digest);
    // Une copie altérée de la même révision est mise de côté par la
    // publication, puis retirée par `prune`.
    store
        .publish(&lock, staging, artifact.revision, &target, source, Some(artifact.file))
        .map_err(|error| {
            CoreError::Persistence(format!("publication de {} : {error}", artifact.id))
        })?;
    store.prune(&lock).map_err(deps_error)?;
    let _ = fs::remove_dir_all(&downloads);

    let path = verify_auxiliary(models_root, artifact)?;
    let (status, message) = if damage.is_some() {
        ("repaired", "réparé : empreinte vérifiée et réinstallé")
    } else {
        ("downloaded", "téléchargé, empreinte vérifiée et installé")
    };
    progress(ExecutionProgress::informational(format!("{} {message}", artifact.id)));
    Ok(artifact.report(path, status))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::model_catalog::SILERO_VAD;

    use std::{
        io::{Read, Write},
        net::TcpListener,
        path::{Path, PathBuf},
        thread::{self, JoinHandle},
    };

    use nemo_core::AsrEngineId;
    use nemo_deps::{
        integrity::{DigestAlgorithm, Hasher},
        transfer::HttpClient,
    };

    use super::{
        AuxiliaryState, inspect_auxiliary, install_auxiliary_from, remove_auxiliary,
        verify_auxiliary,
    };
    use crate::{
        AsrModelLock,
        model_catalog::{AuxiliaryArtifact, AuxiliaryPurpose},
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    /// Rien n'écoute sur le port 9 : toute requête échouerait.
    const UNREACHABLE: &str = "http://127.0.0.1:9";

    fn fake_artifact(body: &[u8]) -> Result<AuxiliaryArtifact, Box<dyn std::error::Error>> {
        let mut hasher = Hasher::new(DigestAlgorithm::Sha256, None)?;
        hasher.update(body);
        Ok(AuxiliaryArtifact {
            id: "test-vad",
            engine: AsrEngineId::WhisperCpp,
            purpose: AuxiliaryPurpose::Vad,
            description: "VAD de test",
            repository: "org/vad",
            revision: "0123456789abcdef0123456789abcdef01234567",
            file: "vad.bin",
            size_bytes: body.len() as u64,
            sha256: Box::leak(hasher.finish().into_boxed_str()),
            license: "MIT",
        })
    }

    /// Serveur HTTP local qui sert `body` pour `requests` requêtes.
    fn serve(
        artifact: &AuxiliaryArtifact,
        body: &'static [u8],
        requests: usize,
    ) -> std::io::Result<(String, JoinHandle<()>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}", listener.local_addr()?);
        let expected =
            format!("/{}/resolve/{}/{}", artifact.repository, artifact.revision, artifact.file);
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
                let response = if request.split_whitespace().nth(1) == Some(expected.as_str()) {
                    let mut response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    response.extend_from_slice(body);
                    response
                } else {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec()
                };
                let _ = stream.write_all(&response);
            }
        });
        Ok((base, handle))
    }

    fn loopback() -> Result<HttpClient, Box<dyn std::error::Error>> {
        Ok(HttpClient::allowing_loopback_http()?)
    }

    fn models_root(temporary: &Path) -> std::io::Result<PathBuf> {
        let root = temporary.join("asr-models");
        fs::create_dir_all(&root)?;
        Ok(root)
    }

    fn alter(root: &Path, artifact: &AuxiliaryArtifact) -> TestResult {
        let path = artifact.path(root);
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        fs::write(path, b"copie abimee")?;
        Ok(())
    }

    const BODY: &[u8] = b"poids du vad";

    #[test]
    fn a_missing_artifact_is_installed() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let root = models_root(temporary.path())?;
        let artifact = fake_artifact(BODY)?;
        let (base, server) = serve(&artifact, BODY, 1)?;
        let report = install_auxiliary_from(&loopback()?, &base, &root, &artifact, &mut |_| {})?;
        server.join().map_err(|_| "serveur")?;
        assert_eq!(report.status, "downloaded");
        assert_eq!(fs::read(artifact.path(&root))?, BODY);
        Ok(())
    }

    #[test]
    fn an_intact_artifact_triggers_no_request() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let root = models_root(temporary.path())?;
        let artifact = fake_artifact(BODY)?;
        let (base, server) = serve(&artifact, BODY, 1)?;
        install_auxiliary_from(&loopback()?, &base, &root, &artifact, &mut |_| {})?;
        server.join().map_err(|_| "serveur")?;

        let again =
            install_auxiliary_from(&loopback()?, UNREACHABLE, &root, &artifact, &mut |_| {})?;
        assert_eq!(again.status, "already_installed");
        Ok(())
    }

    /// Une copie altérée est remplacée par la révision épinglée, et la copie
    /// mise de côté disparaît.
    #[test]
    fn an_altered_artifact_is_repaired() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let root = models_root(temporary.path())?;
        let artifact = fake_artifact(BODY)?;
        alter(&root, &artifact)?;
        assert_eq!(inspect_auxiliary(&root, &artifact).label(), "altered");

        let (base, server) = serve(&artifact, BODY, 1)?;
        let mut warnings = Vec::new();
        let report = install_auxiliary_from(&loopback()?, &base, &root, &artifact, &mut |event| {
            warnings.push(event.message.clone());
        })?;
        server.join().map_err(|_| "serveur")?;
        assert_eq!(report.status, "repaired");
        assert!(
            warnings.iter().any(|message| message.contains("réinstallation depuis la révision")),
            "{warnings:?}"
        );
        assert_eq!(
            inspect_auxiliary(&root, &artifact),
            AuxiliaryState::Verified { path: artifact.path(&root) }
        );
        let leftovers = fs::read_dir(root.join("whisper.cpp").join(artifact.id))?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".replaced-"))
            .count();
        assert_eq!(leftovers, 0);
        Ok(())
    }

    /// Une transcription en cours garde l'artefact : la réparation est refusée
    /// sans rien toucher.
    #[test]
    fn a_repair_waits_for_running_transcriptions() -> TestResult {
        let temporary = tempfile::tempdir()?;
        let root = models_root(temporary.path())?;
        let artifact = fake_artifact(BODY)?;
        alter(&root, &artifact)?;
        let shared = AsrModelLock::lock_shared_auxiliary(&root, &artifact)?;
        let refused =
            install_auxiliary_from(&loopback()?, UNREACHABLE, &root, &artifact, &mut |_| {});
        assert!(refused.is_err());
        assert_eq!(fs::read(artifact.path(&root))?, b"copie abimee");
        drop(shared);
        Ok(())
    }

    #[test]
    fn the_vad_model_lives_beside_the_whisper_cpp_models_under_its_pinned_revision() {
        let root = std::path::Path::new("/data/resources/asr-models");
        assert_eq!(
            SILERO_VAD.path(root),
            root.join("whisper.cpp")
                .join("silero-vad")
                .join(SILERO_VAD.revision)
                .join(SILERO_VAD.file)
        );
    }

    #[test]
    fn a_missing_or_altered_vad_model_is_refused_with_the_install_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let missing = verify_auxiliary(root.path(), &SILERO_VAD)
            .err()
            .ok_or("un modèle absent doit être refusé")?;
        assert!(
            missing.to_string().contains("`nemo deps asr-models download silero-vad`"),
            "{missing}"
        );

        let path = SILERO_VAD.path(root.path());
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        fs::write(&path, b"not a silero model")?;
        assert!(verify_auxiliary(root.path(), &SILERO_VAD).is_err());
        Ok(())
    }

    #[test]
    fn inspection_tells_missing_from_altered_and_removal_clears_both()
    -> Result<(), Box<dyn std::error::Error>> {
        let temporary = tempfile::tempdir()?;
        let root = temporary.path().join("asr-models");
        fs::create_dir_all(&root)?;
        assert_eq!(inspect_auxiliary(&root, &SILERO_VAD), AuxiliaryState::Missing);
        assert!(!remove_auxiliary(&root, &SILERO_VAD)?);

        let path = SILERO_VAD.path(&root);
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        fs::write(&path, b"not a silero model")?;
        let state = inspect_auxiliary(&root, &SILERO_VAD);
        assert_eq!(state.label(), "altered", "{state:?}");

        assert!(remove_auxiliary(&root, &SILERO_VAD)?);
        assert!(!SILERO_VAD.directory(&root).exists());
        assert_eq!(inspect_auxiliary(&root, &SILERO_VAD), AuxiliaryState::Missing);
        Ok(())
    }
}
