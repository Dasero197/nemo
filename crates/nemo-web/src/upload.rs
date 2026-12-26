//! Serveur temporaire de réception de fichiers depuis un appareil externe.

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, Response, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use http_body_util::BodyExt;
use thiserror::Error;
use tokio::{
    fs as tokio_fs,
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, Command as TokioCommand},
    sync::{Mutex, watch},
};
use uuid::Uuid;

use crate::shared::{
    DRAIN_TIMEOUT, asset_response, constant_time_eq, detect_lan_ipv4, render_qr, serve_until,
    wait_for_shutdown,
};

pub const MAX_DEVICE_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DEVICE_UPLOAD_FILENAME_BYTES: usize = 255;

/// Délai sans aucun octet reçu au-delà duquel un envoi est abandonné : un téléphone
/// qui perd le Wi-Fi sans fermer la connexion ne garde pas le lien réservé jusqu'à
/// son expiration.
pub(super) const UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Informations de disponibilité du serveur d'import temporaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceUploadReady {
    pub access_url: String,
    pub expires_in_seconds: u64,
    pub max_bytes: u64,
    pub transport: DeviceUploadTransport,
    pub qr_code: Option<String>,
}

/// Fichier reçu par le serveur temporaire. Son dossier de réception, sous le dossier de
/// travail du vault, est supprimé au drop.
pub struct UploadedFile {
    pub(super) path: PathBuf,
    pub(super) original_name: String,
    pub(super) staging: nemo_fs::scratch::ScratchGroup,
}

impl UploadedFile {
    /// Chemin temporaire du contenu reçu.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Nom de fichier transmis par le navigateur.
    #[must_use]
    pub fn original_name(&self) -> &str {
        &self.original_name
    }

    /// Conserve le fichier reçu au lieu de le supprimer à la sortie du scope : il est
    /// déplacé hors du dossier de travail (que la commande suivante balaie) vers un
    /// dossier à part du dossier temporaire du système, dont le chemin est rendu.
    ///
    /// En dernier recours, si le déplacement ne réussit pas, le fichier reste où il
    /// est : son dossier de travail n'est alors plus verrouillé et n'est retiré
    /// qu'après une heure, jamais à la sortie de la commande.
    #[must_use]
    pub fn retain(self) -> PathBuf {
        let Self { path, original_name, staging } = self;
        let kept = nemo_fs::private_tempdir("nemo-recu-")
            .map(tempfile::TempDir::keep)
            .ok()
            .and_then(|directory| {
                let target = directory.join(&original_name);
                nemo_fs::rename_no_replace(&path, &target).ok().map(|()| target)
            });
        match kept {
            Some(target) => target,
            None => {
                let _kept = staging.detach();
                path
            }
        }
    }
}

#[derive(Debug, Error)]
pub enum WebUploadError {
    #[error("le serveur d'import temporaire n'a pas pu démarrer")]
    Io(#[from] io::Error),
    #[error(
        "aucun réseau local privé détecté : connecte-toi à un réseau Wi-Fi ou Ethernet, ou lance `nemo ingest add --upload --upload-tunnel --source <type>`"
    )]
    NoLocalNetwork,
    #[error("impossible de créer le QR code : {0}")]
    Qr(String),
    #[error("impossible de démarrer le runtime Tokio : {0}")]
    Runtime(String),
    #[error(
        "aucun fichier n'a été reçu (délai expiré ou arrêt demandé) ; relance `nemo ingest add --upload --source <type>`"
    )]
    NoUpload,
    #[error("impossible de créer l'espace temporaire pour le fichier : {0}")]
    Temporary(String),
    #[error(
        "cloudflared est absent du PATH ; installe-le depuis https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/downloads/"
    )]
    CloudflaredMissing,
    #[error("impossible de démarrer Quick Tunnel Cloudflare : {0}")]
    TunnelStart(String),
    #[error("Quick Tunnel Cloudflare n'a fourni aucune URL HTTPS dans le délai imparti")]
    TunnelUrlTimeout,
    #[error("l'adaptateur hôte n'a pas pu présenter le serveur d'import : {0}")]
    Presentation(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceUploadTransport {
    Lan,
    CloudflareQuickTunnel,
}

/// Attend un unique fichier depuis un appareil du réseau local ou via Quick Tunnel, puis arrête le serveur.
#[tracing::instrument(skip_all, fields(operation = "web.upload.start"))]
pub fn receive_file_over_lan(
    transport: DeviceUploadTransport,
    staging_root: &Path,
    on_waiting: impl FnOnce(DeviceUploadReady) -> Result<(), String>,
) -> Result<UploadedFile, WebUploadError> {
    let (temporary_directory, staging_directory) = open_reception(staging_root)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| WebUploadError::Runtime(error.to_string()))?;
    let staging_directory_for_server = staging_directory.clone();
    let upload_ttl =
        Duration::from_secs(nemo_config::defaults().web_quiz.device_upload_ttl_seconds);

    let original_name = runtime.block_on(async move {
        let mut server =
            BoundDeviceUpload::bind(&staging_directory_for_server, transport, upload_ttl).await?;
        let mut tunnel: Option<Child> = None;
        if transport == DeviceUploadTransport::CloudflareQuickTunnel {
            let port = server.listener.local_addr()?.port();
            match start_cloudflare_quick_tunnel(port).await {
                Ok(started) => {
                    let public_url = started.url;
                    tunnel = Some(started.child);
                    server.set_public_access_url(&public_url);
                }
                Err(error) => return Err(error),
            }
        }
        let qr_code = render_qr(server.access_url())
            .map_err(|error| WebUploadError::Qr(error.to_string()))?;
        if let Err(error) = on_waiting(DeviceUploadReady {
            access_url: server.access_url().to_owned(),
            expires_in_seconds: upload_ttl.as_secs(),
            max_bytes: MAX_DEVICE_UPLOAD_BYTES,
            transport,
            qr_code,
        }) {
            if let Some(mut child) = tunnel.take() {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
            return Err(WebUploadError::Presentation(error));
        }
        let result = server.serve().await;
        if let Some(mut child) = tunnel.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        result
    })?;

    let path = staging_directory.join(&original_name);
    Ok(UploadedFile { path, original_name, staging: temporary_directory })
}

/// Prépare le dossier de réception : balaie celui d'une réception précédente tuée, puis
/// réserve un dossier verrouillé sous `staging_root`, le dossier de travail du vault, pas le
/// dossier temporaire du système (souvent en mémoire). Le fichier reçu va dans `received/`,
/// à côté du fichier de verrou : son nom ne peut jamais entrer en collision avec lui.
pub(super) fn open_reception(
    staging_root: &Path,
) -> Result<(nemo_fs::scratch::ScratchGroup, PathBuf), WebUploadError> {
    let _swept = nemo_fs::scratch::sweep(staging_root, nemo_fs::scratch::UNLOCKED_GROUP_MIN_AGE);
    let group = nemo_fs::scratch::ScratchGroup::create(staging_root)
        .map_err(|error| WebUploadError::Temporary(error.to_string()))?;
    let received = group.path().join("received");
    nemo_fs::create_dir_private(&received)
        .map_err(|error| WebUploadError::Temporary(error.to_string()))?;
    Ok((group, received))
}

struct BoundDeviceUpload {
    listener: TcpListener,
    router: Router,
    access_url: String,
    state: Arc<DeviceUploadState>,
    shutdown_receiver: watch::Receiver<bool>,
    expires_at: Instant,
}

impl BoundDeviceUpload {
    async fn bind(
        staging_directory: &Path,
        transport: DeviceUploadTransport,
        ttl: Duration,
    ) -> Result<Self, WebUploadError> {
        let advertised_ip = if transport == DeviceUploadTransport::CloudflareQuickTunnel {
            Ipv4Addr::LOCALHOST
        } else {
            detect_lan_ipv4().ok_or(WebUploadError::NoLocalNetwork)?
        };
        let listener = TcpListener::bind(SocketAddr::from((advertised_ip, 0))).await?;
        let port = listener.local_addr()?.port();
        let token = Uuid::new_v4().to_string();
        let access_url = format!("http://{advertised_ip}:{port}/#token={token}");
        let expires_at = Instant::now() + ttl;
        let (shutdown_sender, shutdown_receiver) = watch::channel(false);
        let state = Arc::new(DeviceUploadState {
            token,
            expires_at,
            shutdown_sender,
            staging_directory: staging_directory.to_path_buf(),
            max_bytes: MAX_DEVICE_UPLOAD_BYTES,
            idle_timeout: UPLOAD_IDLE_TIMEOUT,
            upload_state: AtomicU8::new(0),
            uploaded_name: Mutex::new(None),
        });
        let router = build_upload_router(Arc::clone(&state));
        Ok(Self { listener, router, access_url, state, shutdown_receiver, expires_at })
    }

    fn access_url(&self) -> &str {
        &self.access_url
    }

    fn set_public_access_url(&mut self, public_base: &str) {
        let token = self.state.token.clone();
        self.access_url = format!("{}/#token={token}", public_base.trim_end_matches('/'));
    }

    async fn serve(self) -> Result<String, WebUploadError> {
        let state = Arc::clone(&self.state);
        serve_until(
            self.listener,
            self.router,
            wait_for_shutdown(self.shutdown_receiver, self.expires_at),
            DRAIN_TIMEOUT,
        )
        .await?;
        state.uploaded_name.lock().await.take().ok_or(WebUploadError::NoUpload)
    }
}

pub(super) struct StartedCloudflareTunnel {
    pub(super) url: String,
    pub(super) child: Child,
}

async fn start_cloudflare_quick_tunnel(
    port: u16,
) -> Result<StartedCloudflareTunnel, WebUploadError> {
    start_tunnel_program("cloudflared", port).await
}

pub(super) async fn start_tunnel_program(
    program: impl AsRef<std::ffi::OsStr>,
    port: u16,
) -> Result<StartedCloudflareTunnel, WebUploadError> {
    // Outil tiers exposé au réseau : il ne reçoit de l'environnement que le strict
    // nécessaire (liste blanche), aucune clé, aucun jeton, aucun mot de passe.
    let mut command = std::process::Command::new(program);
    command
        .args(["tunnel", "--no-autoupdate", "--url"])
        .arg(format!("http://127.0.0.1:{port}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    nemo_shutdown::process::restrict_environment(&mut command);
    let mut child = TokioCommand::from(command).spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            WebUploadError::CloudflaredMissing
        } else {
            WebUploadError::TunnelStart(error.to_string())
        }
    })?;

    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| WebUploadError::TunnelStart("flux de diagnostic inaccessible".to_owned()))?;
    let mut lines = BufReader::new(stderr).lines();
    let url_result = tokio::time::timeout(Duration::from_secs(30), async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(url) = extract_trycloudflare_url(&line) {
                return Some(url);
            }
        }
        None
    })
    .await;

    let mut child = child;
    let url = match url_result {
        Ok(Some(url)) => url,
        Ok(None) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(WebUploadError::TunnelUrlTimeout);
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(WebUploadError::TunnelUrlTimeout);
        }
    };

    // Le flux de diagnostic reste lu jusqu'à la fin du tunnel : fermé, la
    // prochaine écriture de cloudflared (un programme Go) sur stderr le tuerait
    // par SIGPIPE et couperait le tunnel en plein transfert.
    tokio::spawn(async move { while let Ok(Some(_line)) = lines.next_line().await {} });

    Ok(StartedCloudflareTunnel { url, child })
}

pub(super) fn extract_trycloudflare_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let tail = &line[start..];
    let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
    let candidate = tail[..end].trim_end_matches(|character: char| {
        matches!(character, '.' | ',' | ';' | ':' | '"' | '\'' | ')' | ']')
    });
    candidate.contains(".trycloudflare.com").then(|| candidate.to_owned())
}

pub(super) struct DeviceUploadState {
    pub(super) token: String,
    pub(super) expires_at: Instant,
    pub(super) shutdown_sender: watch::Sender<bool>,
    pub(super) staging_directory: PathBuf,
    pub(super) max_bytes: u64,
    /// Silence toléré entre deux morceaux d'un envoi.
    pub(super) idle_timeout: Duration,
    // 0 = idle, 1 = receiving, 2 = uploaded.
    pub(super) upload_state: AtomicU8,
    pub(super) uploaded_name: Mutex<Option<String>>,
}

pub(super) fn build_upload_router(state: Arc<DeviceUploadState>) -> Router {
    Router::new()
        .route("/", get(upload_index))
        .route("/upload.css", get(upload_style))
        .route("/upload.js", get(upload_script))
        .route("/upload", post(receive_upload))
        .layer(DefaultBodyLimit::disable())
        .with_state(state)
}

async fn upload_index() -> Response<Body> {
    asset_response("text/html; charset=utf-8", include_str!("../assets/upload.html"))
}

async fn upload_style() -> Response<Body> {
    asset_response("text/css; charset=utf-8", include_str!("../assets/upload.css"))
}

async fn upload_script() -> Response<Body> {
    asset_response("text/javascript; charset=utf-8", include_str!("../assets/upload.js"))
}

pub(super) struct UploadApiError {
    status: StatusCode,
    message: &'static str,
}

impl UploadApiError {
    const fn unauthorized() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: "Lien d'import invalide. Ouvre le lien complet affiché par Nemo dans le terminal, ou scanne de nouveau son QR code.",
        }
    }

    const fn expired() -> Self {
        Self {
            status: StatusCode::GONE,
            message: "Le lien d'import a expiré. Relance `nemo ingest add --upload --source <type>` dans le terminal et ouvre le nouveau lien.",
        }
    }

    const fn conflict() -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: "Ce lien est réservé à un seul fichier, déjà en cours de réception ou reçu. Attends la fin du transfert ; s'il est terminé, relance `nemo ingest add --upload --source <type>` pour un autre fichier.",
        }
    }

    const fn invalid_file() -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: "Nom de fichier invalide : 255 octets au plus, sans « / » ni « \\ », sans caractère de contrôle, invisible ou de direction. Renomme le fichier puis choisis-le de nouveau.",
        }
    }

    const fn invalid_length() -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: "La taille annoncée du fichier est illisible. Choisis de nouveau le fichier pour réessayer avec ce lien.",
        }
    }

    const fn unreadable_body() -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: "Le fichier n'est pas arrivé en entier. Choisis-le de nouveau pour réessayer avec ce lien.",
        }
    }

    const fn stalled() -> Self {
        Self {
            status: StatusCode::REQUEST_TIMEOUT,
            message: "L'envoi s'est arrêté : plus aucune donnée reçue depuis trente secondes. Choisis de nouveau le fichier pour réessayer avec ce lien.",
        }
    }

    const fn too_large() -> Self {
        Self {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: "Le fichier dépasse la limite de 512 Mio.",
        }
    }

    const fn receive_failed() -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "Impossible de recevoir le fichier ; tu peux réessayer avec ce lien.",
        }
    }
}

impl IntoResponse for UploadApiError {
    fn into_response(self) -> Response<Body> {
        let mut response =
            (self.status, Json(serde_json::json!({"error": self.message}))).into_response();
        let _ = response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

#[tracing::instrument(skip_all, fields(operation = "web.upload.receive"))]
async fn receive_upload(
    State(state): State<Arc<DeviceUploadState>>,
    request: axum::http::Request<Body>,
) -> Result<Response<Body>, UploadApiError> {
    let headers = request.headers();
    authorize_upload(&state, headers)?;
    if let Some(length) = headers.get(header::CONTENT_LENGTH) {
        let length = length
            .to_str()
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(UploadApiError::invalid_length)?;
        if length > state.max_bytes {
            return Err(UploadApiError::too_large());
        }
    }
    let encoded_name = headers
        .get("x-nemo-filename")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(UploadApiError::invalid_file)?;
    let file_name = decode_upload_filename(encoded_name)?;
    state
        .upload_state
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| UploadApiError::conflict())?;

    let destination = state.staging_directory.join(&file_name);
    // Le document reçu reste privé : le dossier de réception l'est déjà, et le
    // fichier ne doit pas devenir lisible s'il est conservé ailleurs.
    let mut output =
        match tokio_fs::OpenOptions::from(nemo_fs::private_create_new()).open(&destination).await {
            Ok(output) => output,
            Err(_) => {
                state.upload_state.store(0, Ordering::Release);
                return Err(UploadApiError::receive_failed());
            }
        };
    let mut body = request.into_body();
    let mut bytes_received = 0_u64;
    let deadline = tokio::time::Instant::from_std(state.expires_at);
    let receive_result = async {
        // Deux bornes : l'expiration du lien et le silence entre deux morceaux, pour
        // qu'une connexion muette (Wi-Fi perdu sans fermeture TCP) libère le lien.
        while let Some(frame) = tokio::time::timeout(
            state.idle_timeout,
            tokio::time::timeout_at(deadline, body.frame()),
        )
        .await
        .map_err(|_| UploadApiError::stalled())?
        .map_err(|_| UploadApiError::expired())?
        {
            let frame = frame.map_err(|_| UploadApiError::unreadable_body())?;
            let Ok(chunk) = frame.into_data() else {
                continue;
            };
            let chunk_size = u64::try_from(chunk.len()).map_err(|_| UploadApiError::too_large())?;
            bytes_received =
                bytes_received.checked_add(chunk_size).ok_or_else(UploadApiError::too_large)?;
            if bytes_received > state.max_bytes {
                return Err(UploadApiError::too_large());
            }
            output.write_all(&chunk).await.map_err(|_| UploadApiError::receive_failed())?;
        }
        output.sync_all().await.map_err(|_| UploadApiError::receive_failed())?;
        Ok::<(), UploadApiError>(())
    }
    .await;

    if let Err(error) = receive_result {
        drop(output);
        let _remove_partial = tokio_fs::remove_file(&destination).await;
        state.upload_state.store(0, Ordering::Release);
        return Err(error);
    }
    drop(output);
    *state.uploaded_name.lock().await = Some(file_name.clone());
    state.upload_state.store(2, Ordering::Release);
    let _shutdown_signal = state.shutdown_sender.send(true);
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "status": "uploaded",
            "filename": file_name,
            "size_bytes": bytes_received,
        })),
    )
        .into_response())
}

fn authorize_upload(state: &DeviceUploadState, headers: &HeaderMap) -> Result<(), UploadApiError> {
    if Instant::now() >= state.expires_at {
        return Err(UploadApiError::expired());
    }
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(UploadApiError::unauthorized)?;
    if constant_time_eq(supplied.as_bytes(), state.token.as_bytes()) {
        Ok(())
    } else {
        Err(UploadApiError::unauthorized())
    }
}

pub(super) fn decode_upload_filename(value: &str) -> Result<String, UploadApiError> {
    if value.len() > MAX_DEVICE_UPLOAD_FILENAME_BYTES.saturating_mul(3) {
        return Err(UploadApiError::invalid_file());
    }
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes.next().and_then(hex_value).ok_or_else(UploadApiError::invalid_file)?;
            let low = bytes.next().and_then(hex_value).ok_or_else(UploadApiError::invalid_file)?;
            decoded.push((high << 4) | low);
        } else {
            decoded.push(byte);
        }
    }
    let filename = String::from_utf8(decoded).map_err(|_| UploadApiError::invalid_file())?;
    let path = Path::new(&filename);
    if filename.is_empty()
        || filename.chars().all(is_invisible)
        || filename.chars().any(nemo_domain::is_invisible_format)
        || filename.len() > MAX_DEVICE_UPLOAD_FILENAME_BYTES
        || filename == "."
        || filename == ".."
        || filename.chars().any(char::is_control)
        || filename.contains(['/', '\\'])
        || path.file_name().and_then(|name| name.to_str()) != Some(filename.as_str())
    {
        return Err(UploadApiError::invalid_file());
    }
    Ok(filename)
}

/// Espace ou caractère de format sans rendu (espace insécable, largeur nulle,
/// marques de direction, BOM...) : un nom qui n'est fait que de cela ne désigne rien.
/// Un nom qui en contient un parmi d'autres caractères est refusé aussi : une marque
/// de direction fait afficher `gpj.exe` comme `exe.jpg`.
fn is_invisible(character: char) -> bool {
    character.is_whitespace() || nemo_domain::is_without_glyph(character)
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod invisible_tests {
    use super::is_invisible;

    #[test]
    fn upload_names_use_the_shared_invisible_table() {
        for character in [
            '\u{00ad}',
            '\u{034f}',
            '\u{115f}',
            '\u{17b4}',
            '\u{180e}',
            '\u{206a}',
            '\u{2800}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{fff9}',
            '\u{e0041}',
            '\u{200e}',
            '\u{202e}',
        ] {
            assert!(is_invisible(character), "U+{:04X}", u32::from(character));
        }
        assert!(is_invisible('\u{200d}') && is_invisible(' '));
        assert!(!is_invisible('a'));
    }
}
