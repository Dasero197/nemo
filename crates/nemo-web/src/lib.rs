//! Serveur web local éphémère pour les sessions de quiz Nemo.
//!
//! Le serveur ne possède aucune règle de sélection ou de correction : il appelle
//! les cas d'usage existants de `nemo-app` et n'expose jamais la clé de réponse
//! avant l'enregistrement de la tentative correspondante.
#![forbid(unsafe_code)]

use std::{
    collections::HashSet,
    io,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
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
    body::{Body, to_bytes},
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, Response, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use chrono::Utc;
use http_body_util::BodyExt;
use nemo_app::{NemoApp, QuizAnswer, QuizSessionState};
use nemo_domain::{QuestionType, QuizSessionId};
use qrcode::{Color, QrCode};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::{
    fs as tokio_fs,
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, Command as TokioCommand},
    sync::{Mutex, watch},
};
use uuid::Uuid;

pub const MAX_WEB_TTL_MINUTES: u64 = 1_440;
const MAX_ANSWER_BODY_BYTES: usize = 8 * 1024;
const MAX_DEVICE_UPLOAD_FILENAME_BYTES: usize = 255;
pub const MAX_DEVICE_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// Paramètres explicites du serveur de quiz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebQuizOptions {
    /// Expose le serveur sur les interfaces IPv4 locales. Désactivé par défaut.
    pub lan: bool,
    /// Durée de vie du serveur et du jeton, en minutes.
    pub ttl_minutes: u64,
}

impl Default for WebQuizOptions {
    fn default() -> Self {
        Self { lan: false, ttl_minutes: nemo_config::defaults().web_quiz.ttl_minutes }
    }
}

impl WebQuizOptions {
    fn validate(self) -> Result<Duration, WebQuizError> {
        if !(1..=MAX_WEB_TTL_MINUTES).contains(&self.ttl_minutes) {
            return Err(WebQuizError::InvalidTtl);
        }
        Ok(Duration::from_secs(self.ttl_minutes.saturating_mul(60)))
    }
}

#[derive(Debug, Error)]
pub enum WebQuizError {
    #[error("la durée --ttl doit être comprise entre 1 et 1440 minutes")]
    InvalidTtl,
    #[error("la session de quiz est introuvable ou inaccessible : {0}")]
    App(String),
    #[error("le serveur web de quiz ne peut pas démarrer : {0}")]
    Io(#[from] io::Error),
    #[error("impossible de créer le QR code : {0}")]
    Qr(String),
    #[error("impossible de démarrer le runtime Tokio : {0}")]
    Runtime(String),
    #[error("la session demandée n'est pas en cours")]
    SessionNotInProgress,
}

/// Démarre et maintient le serveur jusqu'à la fin du quiz, l'expiration TTL ou Ctrl+C.
/// La valeur du jeton n'est jamais placée dans une query string : elle est transmise
/// dans le fragment URL, puis envoyée aux seules routes API via Authorization.
pub fn run_quiz_web(
    app: NemoApp,
    session_reference: &str,
    options: WebQuizOptions,
    json_output: bool,
) -> Result<(), WebQuizError> {
    let ttl = options.validate()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| WebQuizError::Runtime(error.to_string()))?;

    runtime.block_on(async move {
        let server = BoundWebQuizServer::bind(app, session_reference, options, ttl).await?;
        let qr = render_qr(server.access_url())?;
        if json_output {
            println!(
                "{}",
                serde_json::json!({
                    "status": "running",
                    "url": server.access_url(),
                    "lan": options.lan,
                    "ttl_minutes": options.ttl_minutes,
                    "session": session_reference,
                })
            );
            match qr {
                Some(qr) => eprintln!("QR code du quiz web :\n{qr}"),
                None => eprintln!(
                    "Terminal trop étroit pour afficher le QR ; agrandis la fenêtre ou ouvre l'adresse ci-dessus."
                ),
            }
        } else {
            println!("Quiz web Nemo — session {session_reference}");
            println!("Adresse : {}", server.access_url());
            println!("Expiration : {} minute(s)", options.ttl_minutes);
            match qr {
                Some(qr) => println!(
                    "Scanne ce QR code avec l'iPhone ou ouvre l'adresse ci-dessus :\n{qr}"
                ),
                None => println!(
                    "Terminal trop étroit pour afficher le QR ; agrandis la fenêtre ou ouvre l'adresse ci-dessus."
                ),
            }
            println!("Le serveur s'arrête à la fin du quiz, à l'expiration ou avec Ctrl+C.");
        }
        server.serve().await
    })
}

/// Fichier reçu par le serveur temporaire. Le dossier temporaire est supprimé au drop.
pub struct UploadedFile {
    path: PathBuf,
    original_name: String,
    _temporary_directory: tempfile::TempDir,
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

    /// Conserve le fichier reçu au lieu de le supprimer à la sortie du scope.
    #[must_use]
    pub fn retain(self) -> PathBuf {
        let _directory = self._temporary_directory.keep();
        self.path
    }
}

#[derive(Debug, Error)]
pub enum WebUploadError {
    #[error("le serveur d'import temporaire n'a pas pu démarrer : {0}")]
    Io(#[from] io::Error),
    #[error("impossible de créer le QR code : {0}")]
    Qr(String),
    #[error("impossible de démarrer le runtime Tokio : {0}")]
    Runtime(String),
    #[error("aucun fichier n'a été reçu ; relance la commande d'import")]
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceUploadTransport {
    Lan,
    CloudflareQuickTunnel,
}

/// Attend un unique fichier depuis un appareil du réseau local ou via Quick Tunnel, puis arrête le serveur.
pub fn receive_file_over_lan(
    json_output: bool,
    transport: DeviceUploadTransport,
) -> Result<UploadedFile, WebUploadError> {
    let temporary_directory =
        tempfile::tempdir().map_err(|error| WebUploadError::Temporary(error.to_string()))?;
    let staging_directory = temporary_directory.path().to_path_buf();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| WebUploadError::Runtime(error.to_string()))?;
    let staging_directory_for_server = staging_directory.clone();
    let upload_ttl = Duration::from_secs(nemo_config::defaults().web_quiz.device_upload_ttl_seconds);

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
        let qr = render_qr(server.access_url())
            .map_err(|error| WebUploadError::Qr(error.to_string()))?;
        if json_output {
            eprintln!("{}", serde_json::json!({
                "event": "device_upload_waiting",
                "url": server.access_url(),
                "expires_in_seconds": upload_ttl.as_secs(),
                "max_bytes": MAX_DEVICE_UPLOAD_BYTES,
                "transport": if transport == DeviceUploadTransport::CloudflareQuickTunnel { "cloudflare_quick_tunnel" } else { "lan" },
            }));
            match qr {
                Some(qr) => eprintln!("QR code d'import temporaire :\n{qr}"),
                None => eprintln!(
                    "Terminal trop étroit pour afficher le QR ; agrandis la fenêtre ou ouvre l'adresse ci-dessus."
                ),
            }
        } else {
            println!("Import depuis un appareil");
            if transport == DeviceUploadTransport::CloudflareQuickTunnel {
                println!("Ouvre ce lien depuis n'importe quel réseau :");
            } else {
                println!("Ouvre ce lien sur le téléphone ou l'ordinateur du même réseau :");
            }
            println!("{}", server.access_url());
            match qr {
                Some(qr) => println!(
                    "Scanne le QR code. Sélectionne un seul fichier (maximum 512 Mio) :\n{qr}"
                ),
                None => println!(
                    "Terminal trop étroit pour afficher le QR ; agrandis la fenêtre ou ouvre l'adresse ci-dessus."
                ),
            }
            println!(
                "Le serveur s'arrêtera dès que le transfert sera terminé, ou dans {} minute(s).",
                upload_ttl.as_secs() / 60
            );
        }
        let result = server.serve().await;
        if let Some(mut child) = tunnel.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        result
    })?;

    let path = staging_directory.join(&original_name);
    Ok(UploadedFile { path, original_name, _temporary_directory: temporary_directory })
}

struct BoundWebQuizServer {
    listener: TcpListener,
    router: Router,
    access_url: String,
    shutdown_receiver: watch::Receiver<bool>,
    expires_at: Instant,
}

impl BoundWebQuizServer {
    async fn bind(
        app: NemoApp,
        session_reference: &str,
        options: WebQuizOptions,
        ttl: Duration,
    ) -> Result<Self, WebQuizError> {
        let app = Arc::new(app);
        let app_for_lookup = Arc::clone(&app);
        let reference = session_reference.to_owned();
        let details =
            tokio::task::spawn_blocking(move || app_for_lookup.show_quiz_session(&reference))
                .await
                .map_err(|error| WebQuizError::Runtime(error.to_string()))?
                .map_err(|error| WebQuizError::App(error.to_string()))?;
        if details.session.state != QuizSessionState::InProgress {
            return Err(WebQuizError::SessionNotInProgress);
        }
        let session_id = details.session.id;
        let token = Uuid::new_v4().to_string();
        let advertised_ip = if options.lan { Some(detect_lan_ipv4()?) } else { None };
        let bind_ip = advertised_ip.unwrap_or(Ipv4Addr::LOCALHOST);
        let listener = TcpListener::bind(SocketAddr::from((bind_ip, 0))).await?;
        let port = listener.local_addr()?.port();
        let host = advertised_ip.unwrap_or(Ipv4Addr::LOCALHOST);
        let access_url = format!("http://{host}:{port}/#token={token}");
        let (shutdown_sender, shutdown_receiver) = watch::channel(false);
        let expires_at = Instant::now() + ttl;
        let state = Arc::new(WebState {
            app,
            session_id,
            token,
            expires_at,
            shutdown_sender,
            answer_lock: Mutex::new(()),
        });
        let router = build_router(state);

        Ok(Self { listener, router, access_url, shutdown_receiver, expires_at })
    }

    fn access_url(&self) -> &str {
        &self.access_url
    }

    async fn serve(self) -> Result<(), WebQuizError> {
        let shutdown = wait_for_shutdown(self.shutdown_receiver, self.expires_at);
        axum::serve(self.listener, self.router)
            .with_graceful_shutdown(shutdown)
            .await
            .map_err(WebQuizError::Io)
    }
}

async fn wait_for_shutdown(mut shutdown_receiver: watch::Receiver<bool>, expires_at: Instant) {
    let expires_at = tokio::time::Instant::from_std(expires_at);
    tokio::select! {
        _ = tokio::time::sleep_until(expires_at) => {},
        _ = tokio::signal::ctrl_c() => {},
        changed = shutdown_receiver.changed() => {
            let _ = changed;
        },
    }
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
            detect_lan_ipv4()?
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
        axum::serve(self.listener, self.router)
            .with_graceful_shutdown(wait_for_shutdown(self.shutdown_receiver, self.expires_at))
            .await?;
        state.uploaded_name.lock().await.take().ok_or(WebUploadError::NoUpload)
    }
}

struct StartedCloudflareTunnel {
    url: String,
    child: Child,
}

async fn start_cloudflare_quick_tunnel(
    port: u16,
) -> Result<StartedCloudflareTunnel, WebUploadError> {
    let mut child = TokioCommand::new("cloudflared")
        .args(["tunnel", "--no-autoupdate", "--url"])
        .arg(format!("http://127.0.0.1:{port}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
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

    Ok(StartedCloudflareTunnel { url, child })
}

fn extract_trycloudflare_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let tail = &line[start..];
    let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
    let candidate = tail[..end].trim_end_matches(|character: char| {
        matches!(character, '.' | ',' | ';' | ':' | '"' | '\'' | ')' | ']')
    });
    candidate.contains(".trycloudflare.com").then(|| candidate.to_owned())
}

struct DeviceUploadState {
    token: String,
    expires_at: Instant,
    shutdown_sender: watch::Sender<bool>,
    staging_directory: PathBuf,
    max_bytes: u64,
    // 0 = idle, 1 = receiving, 2 = uploaded.
    upload_state: AtomicU8,
    uploaded_name: Mutex<Option<String>>,
}

fn build_upload_router(state: Arc<DeviceUploadState>) -> Router {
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

struct UploadApiError {
    status: StatusCode,
    message: &'static str,
}

impl UploadApiError {
    const fn unauthorized() -> Self {
        Self { status: StatusCode::UNAUTHORIZED, message: "Lien d'import invalide." }
    }

    const fn expired() -> Self {
        Self {
            status: StatusCode::GONE,
            message: "Le lien d'import a expiré. Relance la commande dans Nemo.",
        }
    }

    const fn conflict() -> Self {
        Self { status: StatusCode::CONFLICT, message: "Ce lien est réservé à un seul fichier." }
    }

    const fn invalid_file() -> Self {
        Self { status: StatusCode::BAD_REQUEST, message: "Nom de fichier invalide." }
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
            .ok_or_else(UploadApiError::invalid_file)?;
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
    let mut output =
        match tokio_fs::OpenOptions::new().write(true).create_new(true).open(&destination).await {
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
        while let Some(frame) = tokio::time::timeout_at(deadline, body.frame())
            .await
            .map_err(|_| UploadApiError::expired())?
        {
            let frame = frame.map_err(|_| UploadApiError::invalid_file())?;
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

fn decode_upload_filename(value: &str) -> Result<String, UploadApiError> {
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

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

struct WebState {
    app: Arc<NemoApp>,
    session_id: QuizSessionId,
    token: String,
    expires_at: Instant,
    shutdown_sender: watch::Sender<bool>,
    /// Sérialise les écritures et les lectures qui doivent voir un état cohérent.
    answer_lock: Mutex<()>,
}

fn build_router(state: Arc<WebState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/api/quiz", get(get_quiz))
        .route("/api/answer", post(submit_answer))
        .with_state(state)
}

#[derive(Debug, Serialize)]
struct QuizView {
    session_ref: String,
    question_count: usize,
    answered_count: usize,
    current_index: usize,
    completed: bool,
    score: Option<QuizScoreView>,
    questions: Vec<QuizQuestionView>,
}

#[derive(Debug, Serialize)]
struct QuizQuestionView {
    id: String,
    question_type: QuestionType,
    prompt: String,
    options: Vec<QuizOptionView>,
    answered: bool,
}

#[derive(Debug, Serialize)]
struct QuizOptionView {
    key: String,
    text: String,
}

#[derive(Debug, Clone, Serialize)]
struct QuizScoreView {
    correct_count: usize,
    total_count: usize,
    percentage: f64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitAnswerRequest {
    question_id: String,
    option_ids: Vec<String>,
    #[serde(default)]
    elapsed_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
struct AnswerFeedback {
    is_correct: bool,
    correct_option_ids: Vec<String>,
    explanation: String,
    completed: bool,
    score: Option<QuizScoreView>,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: &'static str,
}

struct ApiError {
    status: StatusCode,
    message: &'static str,
}

impl ApiError {
    const fn unauthorized() -> Self {
        Self { status: StatusCode::UNAUTHORIZED, message: "Jeton absent ou invalide." }
    }

    const fn expired() -> Self {
        Self { status: StatusCode::GONE, message: "Cette session web a expiré." }
    }

    const fn invalid_answer() -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: "La réponse ne correspond pas à la question attendue.",
        }
    }

    const fn conflict() -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: "Cette session de quiz n'accepte plus de réponse.",
        }
    }

    const fn bad_request() -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: "Le corps JSON de la réponse est invalide.",
        }
    }

    const fn payload_too_large() -> Self {
        Self {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: "La réponse envoyée est trop volumineuse.",
        }
    }

    const fn internal() -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "Opération impossible pour cette session.",
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response<Body> {
        let mut response = (self.status, Json(ErrorBody { error: self.message })).into_response();
        let _ = response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

async fn index() -> Response<Body> {
    asset_response("text/html; charset=utf-8", include_str!("../assets/index.html"))
}

async fn app_js() -> Response<Body> {
    asset_response("text/javascript; charset=utf-8", include_str!("../assets/app.js"))
}

async fn style_css() -> Response<Body> {
    asset_response("text/css; charset=utf-8", include_str!("../assets/style.css"))
}

fn asset_response(content_type: &'static str, content: impl Into<Body>) -> Response<Body> {
    let mut response = Response::new(content.into());
    let _ =
        response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    let _ =
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let _ = response
        .headers_mut()
        .insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    let _ =
        response.headers_mut().insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    let _ = response.headers_mut().insert(
        "content-security-policy",
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
        ),
    );
    response
}

async fn get_quiz(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response<Body>, ApiError> {
    authorize(&state, &headers)?;
    let _answer_guard = state.answer_lock.lock().await;
    authorize(&state, &headers)?;
    let details = load_session_details(&state).await?;
    Ok(json_no_store(build_quiz_view(&details)))
}

async fn submit_answer(
    State(state): State<Arc<WebState>>,
    request: axum::http::Request<Body>,
) -> Result<Response<Body>, ApiError> {
    // L'authentification intervient avant toute lecture ou désérialisation du corps.
    let headers = request.headers().clone();
    authorize(&state, &headers)?;
    let body = to_bytes(request.into_body(), MAX_ANSWER_BODY_BYTES)
        .await
        .map_err(|_| ApiError::payload_too_large())?;
    let request: SubmitAnswerRequest =
        serde_json::from_slice(&body).map_err(|_| ApiError::bad_request())?;

    let _answer_guard = state.answer_lock.lock().await;
    authorize(&state, &headers)?;
    let details = load_session_details(&state).await?;
    if details.session.state != QuizSessionState::InProgress {
        return Err(ApiError::conflict());
    }
    let answered = details.answers.iter().map(|answer| answer.question_id).collect::<HashSet<_>>();
    if details.answers.iter().any(|answer| answer.question_id.to_string() == request.question_id) {
        return Err(ApiError::conflict());
    }
    let next_question = details
        .plan
        .ordered_questions
        .iter()
        .find(|question| !answered.contains(&question.question_id))
        .ok_or_else(ApiError::conflict)?;
    let selected_unique = request.option_ids.iter().collect::<HashSet<_>>();
    let option_is_unknown = request.option_ids.iter().any(|selected| {
        !next_question.payload.options.iter().any(|option| option.key.as_str() == selected.as_str())
    });
    let single_choice_has_many = matches!(
        next_question.payload.question_type,
        QuestionType::SingleChoice | QuestionType::TrueFalse
    ) && request.option_ids.len() > 1;
    if request.question_id != next_question.question_id.to_string()
        || request.option_ids.len() > 8
        || selected_unique.len() != request.option_ids.len()
        || request.option_ids.iter().any(|option_id| option_id.is_empty() || option_id.len() > 24)
        || option_is_unknown
        || single_choice_has_many
    {
        return Err(ApiError::invalid_answer());
    }

    let answer = QuizAnswer {
        question_id: next_question.question_id,
        version_id: next_question.version_id,
        selected_option_ids: request.option_ids,
        elapsed_ms: request.elapsed_ms,
        answered_at: Utc::now(),
    };
    let app = Arc::clone(&state.app);
    let session_id = state.session_id;
    let graded = tokio::task::spawn_blocking(move || app.answer_quiz(session_id, &answer))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::invalid_answer())?;

    let updated = load_session_details(&state).await?;
    let completed = updated.answers.len() == updated.plan.ordered_questions.len();
    let final_details = if completed {
        let app = Arc::clone(&state.app);
        let session_id = state.session_id;
        let completed_details = tokio::task::spawn_blocking(move || app.finish_quiz(session_id))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|_| ApiError::internal())?;
        let _ = state.shutdown_sender.send(true);
        Some(completed_details)
    } else {
        None
    };
    let score = final_details.as_ref().and_then(|details| {
        details.session.grade.as_ref().map(|grade| QuizScoreView {
            correct_count: grade.correct_count,
            total_count: grade.total_count,
            percentage: grade.percentage(),
        })
    });
    Ok(json_no_store(AnswerFeedback {
        is_correct: graded.is_correct,
        correct_option_ids: graded.correct_option_ids,
        explanation: graded.explanation,
        completed,
        score,
    }))
}

async fn load_session_details(state: &WebState) -> Result<nemo_app::QuizSessionDetails, ApiError> {
    let app = Arc::clone(&state.app);
    let reference = state.session_id.to_string();
    tokio::task::spawn_blocking(move || app.show_quiz_session(&reference))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())
}

fn authorize(state: &WebState, headers: &HeaderMap) -> Result<(), ApiError> {
    if Instant::now() >= state.expires_at {
        return Err(ApiError::expired());
    }
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(ApiError::unauthorized)?;
    if constant_time_eq(supplied.as_bytes(), state.token.as_bytes()) {
        Ok(())
    } else {
        Err(ApiError::unauthorized())
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left_byte, right_byte)| difference | (left_byte ^ right_byte))
        == 0
}

fn build_quiz_view(details: &nemo_app::QuizSessionDetails) -> QuizView {
    let answered = details.answers.iter().map(|answer| answer.question_id).collect::<HashSet<_>>();
    let questions = details
        .plan
        .ordered_questions
        .iter()
        .map(|question| QuizQuestionView {
            id: question.question_id.to_string(),
            question_type: question.payload.question_type,
            prompt: question.payload.prompt.clone(),
            options: question
                .payload
                .options
                .iter()
                .map(|option| QuizOptionView { key: option.key.clone(), text: option.text.clone() })
                .collect(),
            answered: answered.contains(&question.question_id),
        })
        .collect::<Vec<_>>();
    let current_index = details
        .plan
        .ordered_questions
        .iter()
        .position(|question| !answered.contains(&question.question_id))
        .unwrap_or(details.plan.ordered_questions.len());
    let score = details.session.grade.as_ref().map(|grade| QuizScoreView {
        correct_count: grade.correct_count,
        total_count: grade.total_count,
        percentage: grade.percentage(),
    });
    QuizView {
        session_ref: details.session.id.short_ref(),
        question_count: questions.len(),
        answered_count: answered.len(),
        current_index,
        completed: details.session.state == QuizSessionState::Completed,
        score,
        questions,
    }
}

fn json_no_store<T>(value: T) -> Response<Body>
where
    T: Serialize,
{
    let mut response = Json(value).into_response();
    let _ =
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn detect_lan_ipv4() -> io::Result<Ipv4Addr> {
    // connect() ne transmet pas de paquet UDP : il demande seulement à l'OS
    // quelle interface serait utilisée pour cette destination IPv4.
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 80))?;
    match socket.local_addr()?.ip() {
        std::net::IpAddr::V4(address) if address.is_private() => Ok(address),
        _ => Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "aucune adresse IPv4 privée détectée pour le réseau local",
        )),
    }
}

const QR_QUIET_ZONE_MODULES: usize = 4;

fn render_qr(url: &str) -> Result<Option<String>, WebQuizError> {
    let terminal_width = terminal_size::terminal_size()
        .map(|(terminal_size::Width(width), _)| usize::from(width))
        .filter(|width| *width > 0)
        .or_else(|| {
            std::env::var("COLUMNS")
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
                .filter(|width| *width > 0)
        })
        .unwrap_or(80);
    render_qr_for_width(url, terminal_width)
}

fn render_qr_for_width(
    url: &str,
    terminal_width: usize,
) -> Result<Option<String>, WebQuizError> {
    let code = QrCode::new(url.as_bytes()).map_err(|error| WebQuizError::Qr(error.to_string()))?;
    let matrix_width = code.width() + QR_QUIET_ZONE_MODULES * 2;
    if terminal_width < matrix_width {
        return Ok(None);
    }
    if terminal_width >= matrix_width.saturating_mul(2) {
        return Ok(Some(
            code.render::<char>().quiet_zone(true).module_dimensions(2, 1).build(),
        ));
    }

    let mut rendered = String::new();
    for y in (0..matrix_width).step_by(2) {
        for x in 0..matrix_width {
            let top = qr_module_is_dark(&code, x, y);
            let bottom = y + 1 < matrix_width && qr_module_is_dark(&code, x, y + 1);
            rendered.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        rendered.push('\n');
    }
    Ok(Some(rendered))
}

fn qr_module_is_dark(code: &QrCode, x: usize, y: usize) -> bool {
    if x < QR_QUIET_ZONE_MODULES || y < QR_QUIET_ZONE_MODULES {
        return false;
    }
    let x = x - QR_QUIET_ZONE_MODULES;
    let y = y - QR_QUIET_ZONE_MODULES;
    x < code.width() && y < code.width() && code[(x, y)] == Color::Dark
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{Method, Request};
    use std::error::Error;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tower::ServiceExt;

    const TEST_TOKEN: &str = "test-secret-token";

    fn create_test_quiz(
        directory: &tempfile::TempDir,
    ) -> Result<(NemoApp, QuizSessionId), Box<dyn Error>> {
        create_test_quiz_with_type(directory, QuestionType::SingleChoice)
    }

    fn create_test_quiz_with_type(
        directory: &tempfile::TempDir,
        question_type: QuestionType,
    ) -> Result<(NemoApp, QuizSessionId), Box<dyn Error>> {
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let year = app.create_year("2026-2027", None, None, None)?;
        app.use_year(&year.label)?;
        let course = app.create_course("Apprentissage automatique", None)?;
        app.use_reference(&course.id.short_ref())?;
        let topic = app.create_topic(
            "Régularisation",
            Some(&course.id.short_ref()),
            None,
            Vec::new(),
            None,
        )?;
        let source_path = directory.path().join("support.txt");
        std::fs::write(&source_path, "La régularisation L2 pénalise les coefficients élevés.")?;
        let material =
            app.ingest_add(&source_path, "professor_material", Some(&course.id.short_ref()), None)?;
        let options = match question_type {
            QuestionType::SingleChoice => vec![
                nemo_app::QuestionOption::new("a", "Pénaliser les coefficients élevés", true)?,
                nemo_app::QuestionOption::new("b", "Supprimer les variables", false)?,
            ],
            QuestionType::MultiSelect => vec![
                nemo_app::QuestionOption::new("a", "Pénaliser les coefficients élevés", true)?,
                nemo_app::QuestionOption::new("b", "Réduire les coefficients", true)?,
                nemo_app::QuestionOption::new("c", "Supprimer les observations", false)?,
            ],
            QuestionType::TrueFalse => vec![
                nemo_app::QuestionOption::new("true", "Vrai", true)?,
                nemo_app::QuestionOption::new("false", "Faux", false)?,
            ],
        };
        let payload = nemo_app::QuestionPayload::new(
            question_type,
            "Quel est l'effet de la régularisation L2 ?",
            options,
            "La pénalité L2 limite l'amplitude des coefficients.",
            vec![topic.id],
            vec![nemo_app::QuestionEvidence::new(
                material.material.id,
                None,
                Some(0),
                Some(1_000),
                Some("pénalise les coefficients élevés".to_owned()),
            )?],
        )?;
        let (_question, version) =
            app.create_question_draft(payload, Some(&course.id.short_ref()))?;
        app.start_question_review_iteration(Some(&course.id.short_ref()))?;
        app.choose_review_iteration_item(&version.id.to_string(), "approve", None)?;
        app.confirm_review_iteration()?;
        let details = app.start_quiz(Some(&course.id.short_ref()), &[], 1, 0)?;
        Ok((app, details.session.id))
    }

    fn test_router(
        app: NemoApp,
        session_id: QuizSessionId,
        token: &str,
        expires_at: Instant,
    ) -> Router {
        let (shutdown_sender, _shutdown_receiver) = watch::channel(false);
        build_router(Arc::new(WebState {
            app: Arc::new(app),
            session_id,
            token: token.to_owned(),
            expires_at,
            shutdown_sender,
            answer_lock: Mutex::new(()),
        }))
    }

    fn build_test_request(
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Body,
    ) -> Result<Request<Body>, Box<dyn Error>> {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        Ok(builder.body(body)?)
    }

    async fn call(router: Router, request: Request<Body>) -> Response<Body> {
        match router.oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        }
    }

    async fn read_json(response: Response<Body>) -> Result<serde_json::Value, Box<dyn Error>> {
        let body = to_bytes(response.into_body(), 64 * 1024).await?;
        Ok(serde_json::from_slice(&body)?)
    }

    fn upload_test_router(
        directory: &tempfile::TempDir,
        max_bytes: u64,
    ) -> (Router, Arc<DeviceUploadState>, watch::Receiver<bool>) {
        let (shutdown_sender, shutdown_receiver) = watch::channel(false);
        let state = Arc::new(DeviceUploadState {
            token: TEST_TOKEN.to_owned(),
            expires_at: Instant::now() + Duration::from_secs(60),
            shutdown_sender,
            staging_directory: directory.path().to_path_buf(),
            max_bytes,
            upload_state: AtomicU8::new(0),
            uploaded_name: Mutex::new(None),
        });
        (build_upload_router(Arc::clone(&state)), state, shutdown_receiver)
    }

    #[test]
    fn retaining_an_uploaded_file_keeps_it_after_the_upload_handle_is_dropped()
    -> Result<(), Box<dyn Error>> {
        let temporary_directory = tempfile::tempdir()?;
        let path = temporary_directory.path().join("rapport.txt");
        std::fs::write(&path, "rapport reçu")?;
        let uploaded = UploadedFile {
            path: path.clone(),
            original_name: "rapport.txt".to_owned(),
            _temporary_directory: temporary_directory,
        };

        let retained_path = uploaded.retain();
        assert_eq!(std::fs::read_to_string(&retained_path)?, "rapport reçu");
        let retained_directory = retained_path
            .parent()
            .ok_or_else(|| io::Error::other("le chemin conservé n'a pas de dossier parent"))?;
        std::fs::remove_dir_all(retained_directory)?;
        Ok(())
    }

    fn build_upload_request(
        token: Option<&str>,
        filename: &str,
        body: Body,
    ) -> Result<Request<Body>, Box<dyn Error>> {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri("/upload")
            .header("x-nemo-filename", filename);
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        Ok(builder.body(body)?)
    }

    #[test]
    fn uploaded_filenames_are_decoded_but_cannot_escape_the_staging_directory() {
        assert_eq!(
            decode_upload_filename("rapport%20de%20TP%20%C3%A9t%C3%A9.pdf").ok().as_deref(),
            Some("rapport de TP été.pdf")
        );
        for invalid in ["", "%2e%2e%2Fsecret", "a%2Fb.pdf", "a%5Cb.pdf", "%00", "%ZZ"] {
            assert!(
                decode_upload_filename(invalid).is_err(),
                "accepted invalid filename {invalid}"
            );
        }
    }

    #[tokio::test]
    async fn upload_api_requires_token_receives_one_file_and_stops_accepting_more()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (router, state, mut shutdown_receiver) = upload_test_router(&directory, 100);
        let unauthorized =
            call(router.clone(), build_upload_request(None, "rapport.pdf", Body::from("PDF"))?)
                .await;
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        assert!(!directory.path().join("rapport.pdf").exists());

        let uploaded = call(
            router.clone(),
            build_upload_request(Some(TEST_TOKEN), "rapport%20TP.pdf", Body::from("contenu PDF"))?,
        )
        .await;
        assert_eq!(uploaded.status(), StatusCode::CREATED);
        let response = read_json(uploaded).await?;
        assert_eq!(response["filename"], "rapport TP.pdf");
        assert_eq!(response["size_bytes"], 11);
        assert_eq!(std::fs::read(directory.path().join("rapport TP.pdf"))?, b"contenu PDF");
        assert_eq!(state.upload_state.load(Ordering::Acquire), 2);
        shutdown_receiver.changed().await?;
        assert!(*shutdown_receiver.borrow());

        let second_upload = call(
            router,
            build_upload_request(Some(TEST_TOKEN), "second.pdf", Body::from("autre contenu"))?,
        )
        .await;
        assert_eq!(second_upload.status(), StatusCode::CONFLICT);
        assert!(!directory.path().join("second.pdf").exists());
        Ok(())
    }

    #[tokio::test]
    async fn oversized_upload_is_removed_and_the_same_link_can_be_retried()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (router, state, _shutdown_receiver) = upload_test_router(&directory, 4);
        let oversized = call(
            router.clone(),
            build_upload_request(Some(TEST_TOKEN), "audio.wav", Body::from("12345"))?,
        )
        .await;
        assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(!directory.path().join("audio.wav").exists());
        assert_eq!(state.upload_state.load(Ordering::Acquire), 0);

        let retry =
            call(router, build_upload_request(Some(TEST_TOKEN), "audio.wav", Body::from("1234"))?)
                .await;
        assert_eq!(retry.status(), StatusCode::CREATED);
        assert_eq!(std::fs::read(directory.path().join("audio.wav"))?, b"1234");
        Ok(())
    }

    #[test]
    fn quick_tunnel_url_parser_accepts_trycloudflare_and_rejects_other_text() {
        assert_eq!(
            extract_trycloudflare_url("https://calm-name.trycloudflare.com connected"),
            Some("https://calm-name.trycloudflare.com".to_owned()),
        );
        assert_eq!(extract_trycloudflare_url("INF https://example.com connected"), None,);
        assert_eq!(
            extract_trycloudflare_url("Waiting for https://random.trycloudflare.com"),
            Some("https://random.trycloudflare.com".to_owned()),
        );
    }

    #[tokio::test]
    async fn upload_page_has_one_unfiltered_file_picker_and_no_other_actions()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (router, _state, _shutdown_receiver) = upload_test_router(&directory, 100);
        let response = call(router, Request::builder().uri("/").body(Body::empty())?).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024).await?;
        let html = std::str::from_utf8(&body)?;
        assert!(html.contains("type=\"file\""));
        assert!(!html.contains("accept="));
        assert!(!html.contains("multiple"));
        assert!(!html.contains("select"));
        Ok(())
    }

    #[tokio::test]
    async fn live_upload_server_returns_the_file_and_stops_after_success()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let (router, _state, mut shutdown_receiver) = upload_test_router(&directory, 100);
        let server_task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_receiver.changed().await;
                })
                .await
        });

        let mut stream = tokio::net::TcpStream::connect(address).await?;
        let body = b"rapport de TP";
        let request = format!(
            "POST /upload HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer {TEST_TOKEN}\r\nX-Nemo-Filename: rapport%20TP.txt\r\nContent-Length: {}\r\n\r\n",
            body.len(),
        );
        stream.write_all(request.as_bytes()).await?;
        stream.write_all(body).await?;
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut response)).await??;
        let response = String::from_utf8(response)?;
        assert!(response.starts_with("HTTP/1.1 201"), "{response}");
        assert!(response.contains("\"filename\":\"rapport TP.txt\""), "{response}");
        assert_eq!(std::fs::read(directory.path().join("rapport TP.txt"))?, body);

        tokio::time::timeout(Duration::from_secs(2), server_task).await???;
        let stopped = tokio::time::timeout(
            Duration::from_millis(250),
            tokio::net::TcpStream::connect(address),
        )
        .await;
        assert!(stopped.is_ok_and(|connection| connection.is_err()));
        Ok(())
    }

    fn spawn_http_server(
        server: BoundWebQuizServer,
    ) -> io::Result<(SocketAddr, tokio::task::JoinHandle<Result<(), WebQuizError>>)> {
        let address = server.listener.local_addr()?;
        let task = tokio::spawn(server.serve());
        Ok((address, task))
    }

    async fn network_request(
        address: SocketAddr,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> Result<(u16, String, String), Box<dyn Error>> {
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        let authorization =
            token.map_or_else(String::new, |value| format!("Authorization: Bearer {value}\r\n"));
        let content_type = if body.is_some() { "Content-Type: application/json\r\n" } else { "" };
        let body = body.unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n{authorization}{content_type}Content-Length: {}\r\n\r\n{body}",
            body.len(),
        );
        stream.write_all(request.as_bytes()).await?;

        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut response)).await??;
        let response = String::from_utf8(response)?;
        let (headers, raw_body) = response
            .split_once("\r\n\r\n")
            .ok_or_else(|| io::Error::other("réponse HTTP sans séparateur d'en-têtes"))?;
        let status = headers
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse::<u16>().ok())
            .ok_or_else(|| io::Error::other("statut HTTP absent ou invalide"))?;
        let body = if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
            decode_chunked_body(raw_body)?
        } else {
            raw_body.to_owned()
        };
        Ok((status, headers.to_owned(), body))
    }

    fn decode_chunked_body(body: &str) -> Result<String, Box<dyn Error>> {
        let mut remaining = body.as_bytes();
        let mut decoded = Vec::new();
        loop {
            let line_end = remaining
                .windows(2)
                .position(|window| window == b"\r\n")
                .ok_or_else(|| io::Error::other("taille de fragment HTTP invalide"))?;
            let size_line = std::str::from_utf8(&remaining[..line_end])?;
            let size = usize::from_str_radix(size_line.split(';').next().unwrap_or_default(), 16)?;
            remaining = &remaining[line_end + 2..];
            if size == 0 {
                break;
            }
            if remaining.len() < size + 2 || &remaining[size..size + 2] != b"\r\n" {
                return Err(io::Error::other("fragment HTTP tronqué").into());
            }
            decoded.extend_from_slice(&remaining[..size]);
            remaining = &remaining[size + 2..];
        }
        Ok(String::from_utf8(decoded)?)
    }

    #[test]
    fn ttl_is_bounded_and_zero_is_rejected() -> Result<(), WebQuizError> {
        assert_eq!(
            WebQuizOptions::default().validate()?.as_secs(),
            nemo_config::defaults().web_quiz.ttl_minutes * 60
        );
        assert!(WebQuizOptions { lan: false, ttl_minutes: 0 }.validate().is_err());
        assert!(
            WebQuizOptions { lan: false, ttl_minutes: MAX_WEB_TTL_MINUTES + 1 }.validate().is_err()
        );
        let minimum = WebQuizOptions { lan: false, ttl_minutes: 1 }.validate()?;
        let maximum = WebQuizOptions { lan: false, ttl_minutes: MAX_WEB_TTL_MINUTES }.validate()?;
        assert_eq!(minimum.as_secs(), 60);
        assert_eq!(maximum.as_secs(), MAX_WEB_TTL_MINUTES * 60);
        Ok(())
    }

    #[test]
    fn bearer_tokens_are_compared_without_prefix_shortcuts() {
        assert!(constant_time_eq(b"a-long-random-token", b"a-long-random-token"));
        assert!(!constant_time_eq(b"a-long-random-token", b"a-long-random-tokeN"));
        assert!(!constant_time_eq(b"short", b"a-long-random-token"));
    }

    #[test]
    fn api_requires_a_valid_unexpired_bearer_token() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let app = NemoApp::initialize(directory.path().join("vault"), None)?;
        let (shutdown_sender, _shutdown_receiver) = watch::channel(false);
        let mut state = WebState {
            app: Arc::new(app),
            session_id: QuizSessionId::new(),
            token: "test-secret-token".to_owned(),
            expires_at: Instant::now() + Duration::from_secs(60),
            shutdown_sender,
            answer_lock: Mutex::new(()),
        };
        let empty_headers = HeaderMap::new();
        assert_eq!(
            authorize(&state, &empty_headers).err().map(|error| error.status),
            Some(StatusCode::UNAUTHORIZED),
        );

        let mut wrong_headers = HeaderMap::new();
        assert!(
            wrong_headers
                .insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer wrong-token"))
                .is_none()
        );
        assert_eq!(
            authorize(&state, &wrong_headers).err().map(|error| error.status),
            Some(StatusCode::UNAUTHORIZED),
        );

        let mut valid_headers = HeaderMap::new();
        assert!(
            valid_headers
                .insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer test-secret-token"))
                .is_none()
        );
        assert!(authorize(&state, &valid_headers).is_ok());

        state.expires_at = Instant::now() - Duration::from_secs(1);
        assert_eq!(
            authorize(&state, &valid_headers).err().map(|error| error.status),
            Some(StatusCode::GONE),
        );
        Ok(())
    }

    #[test]
    fn quiz_view_hides_answer_keys_for_all_question_types() -> Result<(), Box<dyn Error>> {
        for question_type in
            [QuestionType::SingleChoice, QuestionType::MultiSelect, QuestionType::TrueFalse]
        {
            let directory = tempfile::tempdir()?;
            let (app, session_id) = create_test_quiz_with_type(&directory, question_type)?;
            let details = app.show_quiz_session(&session_id.to_string())?;
            let view = build_quiz_view(&details);
            let serialized = serde_json::to_string(&view)?;

            assert_eq!(view.question_count, 1);
            assert_eq!(view.questions[0].question_type, question_type);
            assert!(serialized.contains("Quel est l'effet de la régularisation L2 ?"));
            let expected_visible_option = match question_type {
                QuestionType::SingleChoice | QuestionType::MultiSelect => {
                    "Pénaliser les coefficients élevés"
                }
                QuestionType::TrueFalse => "Vrai",
            };
            assert!(serialized.contains(expected_visible_option));
            assert!(!serialized.contains("correct_option_ids"));
            assert!(!serialized.contains("is_correct"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn quiz_api_is_authenticated_scoped_and_does_not_leak_answer_keys()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));

        let unauthorized = call(
            router.clone(),
            build_test_request(Method::GET, "/api/quiz", None, Body::empty())?,
        )
        .await;
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        let response = call(
            router.clone(),
            build_test_request(Method::GET, "/api/quiz", Some(TEST_TOKEN), Body::empty())?,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
        let view = read_json(response).await?;
        assert_eq!(view["question_count"], 1);
        assert_eq!(view["answered_count"], 0);
        assert_eq!(view["questions"][0]["prompt"], "Quel est l'effet de la régularisation L2 ?");
        assert!(view["questions"][0].get("correct_option_ids").is_none());
        let serialized = serde_json::to_string(&view)?;
        assert!(!serialized.contains("correct_option_ids"));
        assert!(!serialized.contains("is_correct"));

        let admin_route = call(
            router.clone(),
            build_test_request(Method::GET, "/api/admin", Some(TEST_TOKEN), Body::empty())?,
        )
        .await;
        assert_eq!(admin_route.status(), StatusCode::NOT_FOUND);

        let page = call(router, build_test_request(Method::GET, "/", None, Body::empty())?).await;
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(
            page.headers().get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            page.headers().get("x-content-type-options").and_then(|value| value.to_str().ok()),
            Some("nosniff")
        );
        assert!(page.headers().contains_key("content-security-policy"));
        Ok(())
    }

    #[tokio::test]
    async fn answer_api_authenticates_before_parsing_and_bounds_json_payloads()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));

        let unauthorized = call(
            router.clone(),
            build_test_request(Method::POST, "/api/answer", None, Body::from("not-json"))?,
        )
        .await;
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        let wrong_token = call(
            router.clone(),
            build_test_request(
                Method::POST,
                "/api/answer",
                Some("wrong-token"),
                Body::from("not-json"),
            )?,
        )
        .await;
        assert_eq!(wrong_token.status(), StatusCode::UNAUTHORIZED);

        let malformed = call(
            router.clone(),
            build_test_request(Method::POST, "/api/answer", Some(TEST_TOKEN), Body::from("{"))?,
        )
        .await;
        assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);

        let unknown_field = call(
            router.clone(),
            build_test_request(
                Method::POST,
                "/api/answer",
                Some(TEST_TOKEN),
                Body::from(r#"{"question_id":"q","option_ids":[],"admin":true}"#),
            )?,
        )
        .await;
        assert_eq!(unknown_field.status(), StatusCode::BAD_REQUEST);

        let oversized = call(
            router.clone(),
            build_test_request(
                Method::POST,
                "/api/answer",
                Some(TEST_TOKEN),
                Body::from(vec![b'x'; MAX_ANSWER_BODY_BYTES + 1]),
            )?,
        )
        .await;
        assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);

        let view_response = call(
            router,
            build_test_request(Method::GET, "/api/quiz", Some(TEST_TOKEN), Body::empty())?,
        )
        .await;
        let view = read_json(view_response).await?;
        assert_eq!(view["answered_count"], 0);
        Ok(())
    }

    #[tokio::test]
    async fn answer_api_rejects_wrong_question_duplicate_unknown_and_multiple_single_choice_options()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let details = app.show_quiz_session(&session_id.to_string())?;
        let question_id = details.plan.ordered_questions[0].question_id.to_string();
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));

        let cases = [
            serde_json::json!({ "question_id": "wrong-question", "option_ids": ["a"] }),
            serde_json::json!({ "question_id": question_id, "option_ids": ["a", "a"] }),
            serde_json::json!({ "question_id": question_id, "option_ids": ["unknown"] }),
            serde_json::json!({ "question_id": question_id, "option_ids": ["a", "b"] }),
        ];
        for payload in cases {
            let response = call(
                router.clone(),
                build_test_request(
                    Method::POST,
                    "/api/answer",
                    Some(TEST_TOKEN),
                    Body::from(payload.to_string()),
                )?,
            )
            .await;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }

        let view_response = call(
            router,
            build_test_request(Method::GET, "/api/quiz", Some(TEST_TOKEN), Body::empty())?,
        )
        .await;
        let view = read_json(view_response).await?;
        assert_eq!(view["answered_count"], 0);
        Ok(())
    }

    #[tokio::test]
    async fn correct_answer_is_persisted_quiz_finishes_and_replay_is_rejected()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let details = app.show_quiz_session(&session_id.to_string())?;
        let question_id = details.plan.ordered_questions[0].question_id.to_string();
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
        let payload = serde_json::json!({
            "question_id": question_id,
            "option_ids": ["a"],
            "elapsed_ms": 1250,
        })
        .to_string();

        let response = call(
            router.clone(),
            build_test_request(
                Method::POST,
                "/api/answer",
                Some(TEST_TOKEN),
                Body::from(payload.clone()),
            )?,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let feedback = read_json(response).await?;
        assert_eq!(feedback["is_correct"].as_bool(), Some(true));
        assert_eq!(feedback["completed"].as_bool(), Some(true));
        assert_eq!(feedback["correct_option_ids"][0], "a");
        assert_eq!(feedback["score"]["correct_count"], 1);
        assert_eq!(feedback["score"]["total_count"], 1);

        let replay = call(
            router.clone(),
            build_test_request(Method::POST, "/api/answer", Some(TEST_TOKEN), Body::from(payload))?,
        )
        .await;
        assert_eq!(replay.status(), StatusCode::CONFLICT);

        let view_response = call(
            router,
            build_test_request(Method::GET, "/api/quiz", Some(TEST_TOKEN), Body::empty())?,
        )
        .await;
        let view = read_json(view_response).await?;
        assert_eq!(view["completed"].as_bool(), Some(true));
        assert_eq!(view["answered_count"], 1);
        assert_eq!(view["score"]["correct_count"], 1);
        Ok(())
    }

    #[tokio::test]
    async fn simultaneous_submissions_for_one_question_are_serialized() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let details = app.show_quiz_session(&session_id.to_string())?;
        let question_id = details.plan.ordered_questions[0].question_id.to_string();
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
        let body = Body::from(
            serde_json::json!({
                "question_id": question_id,
                "option_ids": ["a"],
            })
            .to_string(),
        );
        let first_request =
            build_test_request(Method::POST, "/api/answer", Some(TEST_TOKEN), body)?;
        let second_request = build_test_request(
            Method::POST,
            "/api/answer",
            Some(TEST_TOKEN),
            Body::from(
                serde_json::json!({
                    "question_id": question_id,
                    "option_ids": ["a"],
                })
                .to_string(),
            ),
        )?;
        let (first, second) =
            tokio::join!(call(router.clone(), first_request), call(router, second_request),);
        let statuses = [first.status(), second.status()];
        assert!(statuses.contains(&StatusCode::OK));
        assert!(statuses.contains(&StatusCode::CONFLICT));
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_signal_fires_when_ttl_expires() -> Result<(), Box<dyn Error>> {
        let (_shutdown_sender, shutdown_receiver) = watch::channel(false);
        tokio::time::timeout(
            Duration::from_secs(1),
            wait_for_shutdown(shutdown_receiver, Instant::now() + Duration::from_millis(10)),
        )
        .await?;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_signal_fires_after_quiz_completion_notification() -> Result<(), Box<dyn Error>>
    {
        let (shutdown_sender, shutdown_receiver) = watch::channel(false);
        let shutdown_task = tokio::spawn(wait_for_shutdown(
            shutdown_receiver,
            Instant::now() + Duration::from_secs(30),
        ));
        assert!(shutdown_sender.send(true).is_ok());
        tokio::time::timeout(Duration::from_secs(1), shutdown_task).await??;
        Ok(())
    }

    #[tokio::test]
    async fn server_binds_to_loopback_by_default_and_generates_a_fragment_token_url()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let reference = session_id.to_string();
        let server = BoundWebQuizServer::bind(
            app,
            &reference,
            WebQuizOptions::default(),
            Duration::from_secs(60),
        )
        .await?;
        assert_eq!(server.listener.local_addr()?.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert!(server.access_url.starts_with("http://127.0.0.1:"));
        assert!(server.access_url.contains("/#token="));
        Ok(())
    }

    #[test]
    fn qr_renderer_returns_a_consistent_terminal_matrix_for_the_access_url()
    -> Result<(), Box<dyn Error>> {
        let url = "http://192.168.1.42:43127/#token=01234567-89ab-cdef-0123-456789abcdef";
        let matrix_width = QrCode::new(url.as_bytes())?.width() + QR_QUIET_ZONE_MODULES * 2;
        let compact = render_qr_for_width(url, matrix_width)?.ok_or_else(|| {
            io::Error::other("QR compact absent malgré une largeur de terminal suffisante")
        })?;
        let wide = render_qr_for_width(url, matrix_width * 2)?.ok_or_else(|| {
            io::Error::other("QR large absent malgré une largeur de terminal suffisante")
        })?;
        assert!(render_qr_for_width(url, matrix_width - 1)?.is_none());
        let compact_rows = compact.lines().collect::<Vec<_>>();
        let wide_rows = wide.lines().collect::<Vec<_>>();
        let compact_widths =
            compact_rows.iter().map(|row| row.chars().count()).collect::<HashSet<_>>();
        let wide_widths = wide_rows.iter().map(|row| row.chars().count()).collect::<HashSet<_>>();

        assert!(compact_rows.len() > 20, "la matrice QR compacte est anormalement courte");
        assert_eq!(
            compact_widths.len(),
            1,
            "les lignes du QR compact doivent avoir une largeur constante"
        );
        assert_eq!(
            wide_widths.len(),
            1,
            "les lignes du QR large doivent avoir une largeur constante"
        );
        assert!(compact.chars().any(|character| character != ' ' && character != '\n'));
        assert!(!compact.contains("01234567-89ab-cdef-0123-456789abcdef"));
        assert!(
            wide_widths.iter().max().copied().unwrap_or(0)
                > compact_widths.iter().max().copied().unwrap_or(0)
        );
        assert_eq!(
            compact_widths.iter().next().copied(),
            Some(matrix_width),
            "le QR compact utilise un module par colonne de terminal"
        );
        assert!(
            compact_rows.len() < wide_rows.len(),
            "le QR compact encode deux lignes de modules par ligne de terminal"
        );
        Ok(())
    }

    #[tokio::test]
    async fn live_http_server_serves_the_quiz_persists_the_answer_and_stops_on_completion()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let session_reference = session_id.to_string();
        let server = BoundWebQuizServer::bind(
            app,
            &session_reference,
            WebQuizOptions::default(),
            Duration::from_secs(60),
        )
        .await?;
        // Le serveur génère un jeton par instance. Le scénario réseau doit
        // utiliser celui publié dans le fragment URL, comme le navigateur.
        let server_token = server
            .access_url
            .split_once("#token=")
            .map(|(_, token)| token)
            .filter(|token| Uuid::parse_str(token).is_ok())
            .ok_or_else(|| io::Error::other("jeton UUID absent de l'URL d'accès"))?
            .to_owned();
        let (address, server_task) = spawn_http_server(server)?;

        let (status, headers, html) = network_request(address, "GET", "/", None, None).await?;
        assert_eq!(status, StatusCode::OK.as_u16());
        assert!(html.contains("Nemo — Quiz"));
        assert!(headers.to_ascii_lowercase().contains("content-security-policy"));
        assert!(headers.to_ascii_lowercase().contains("x-content-type-options"));

        let (status, _, javascript) =
            network_request(address, "GET", "/app.js", None, None).await?;
        assert_eq!(status, StatusCode::OK.as_u16());
        assert!(javascript.contains("Authorization"));
        let (status, _, stylesheet) =
            network_request(address, "GET", "/style.css", None, None).await?;
        assert_eq!(status, StatusCode::OK.as_u16());
        assert!(stylesheet.contains(".shell"));

        let (status, _, _) =
            network_request(address, "GET", "/api/admin", Some(&server_token), None).await?;
        assert_eq!(status, StatusCode::NOT_FOUND.as_u16());
        let (status, _, _) = network_request(address, "GET", "/api/quiz", None, None).await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED.as_u16());

        let (status, _, quiz_body) =
            network_request(address, "GET", "/api/quiz", Some(&server_token), None).await?;
        assert_eq!(status, StatusCode::OK.as_u16());
        let quiz: serde_json::Value = serde_json::from_str(&quiz_body)?;
        assert_eq!(quiz["question_count"].as_u64(), Some(1));
        assert_eq!(quiz["answered_count"].as_u64(), Some(0));
        assert!(quiz["questions"][0].get("correct_option_ids").is_none());
        assert!(quiz["questions"][0].get("is_correct").is_none());
        let question_id = quiz["questions"][0]["id"]
            .as_str()
            .ok_or_else(|| io::Error::other("identifiant de question absent"))?;

        let answer = serde_json::json!({
            "question_id": question_id,
            "option_ids": ["a"],
            "elapsed_ms": 420,
        })
        .to_string();
        let (status, _, feedback_body) =
            network_request(address, "POST", "/api/answer", Some(&server_token), Some(&answer))
                .await?;
        assert_eq!(status, StatusCode::OK.as_u16());
        let feedback: serde_json::Value = serde_json::from_str(&feedback_body)?;
        assert_eq!(feedback["is_correct"].as_bool(), Some(true));
        assert_eq!(feedback["completed"].as_bool(), Some(true));
        assert_eq!(feedback["score"]["correct_count"].as_u64(), Some(1));

        tokio::time::timeout(Duration::from_secs(2), server_task).await???;
        let persisted_app = NemoApp::open(directory.path().join("vault"))?;
        let persisted = persisted_app.show_quiz_session(&session_reference)?;
        assert_eq!(persisted.session.state, QuizSessionState::Completed);
        assert_eq!(persisted.answers.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn live_http_server_closes_when_its_ttl_expires() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let session_reference = session_id.to_string();
        let server = BoundWebQuizServer::bind(
            app,
            &session_reference,
            WebQuizOptions::default(),
            Duration::from_millis(30),
        )
        .await?;
        let (_address, server_task) = spawn_http_server(server)?;

        tokio::time::timeout(Duration::from_secs(1), server_task).await???;
        Ok(())
    }

    #[tokio::test]
    async fn multi_select_question_accepts_multiple_distinct_valid_options()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz_with_type(&directory, QuestionType::MultiSelect)?;
        let details = app.show_quiz_session(&session_id.to_string())?;
        let question_id = details.plan.ordered_questions[0].question_id.to_string();
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
        let response = call(
            router,
            build_test_request(
                Method::POST,
                "/api/answer",
                Some(TEST_TOKEN),
                Body::from(
                    serde_json::json!({
                        "question_id": question_id,
                        "option_ids": ["a", "b"],
                    })
                    .to_string(),
                ),
            )?,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let feedback = read_json(response).await?;
        assert_eq!(feedback["is_correct"].as_bool(), Some(true));
        assert_eq!(feedback["correct_option_ids"].as_array().map(Vec::len), Some(2));
        Ok(())
    }

    #[tokio::test]
    async fn true_false_question_accepts_one_boolean_option() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz_with_type(&directory, QuestionType::TrueFalse)?;
        let details = app.show_quiz_session(&session_id.to_string())?;
        let question_id = details.plan.ordered_questions[0].question_id.to_string();
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
        let response = call(
            router,
            build_test_request(
                Method::POST,
                "/api/answer",
                Some(TEST_TOKEN),
                Body::from(
                    serde_json::json!({
                        "question_id": question_id,
                        "option_ids": ["true"],
                    })
                    .to_string(),
                ),
            )?,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let feedback = read_json(response).await?;
        assert_eq!(feedback["is_correct"].as_bool(), Some(true));
        Ok(())
    }

    #[tokio::test]
    async fn passing_a_question_is_persisted_as_an_incorrect_answer() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let details = app.show_quiz_session(&session_id.to_string())?;
        let question_id = details.plan.ordered_questions[0].question_id.to_string();
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
        let response = call(
            router,
            build_test_request(
                Method::POST,
                "/api/answer",
                Some(TEST_TOKEN),
                Body::from(
                    serde_json::json!({
                        "question_id": question_id,
                        "option_ids": [],
                    })
                    .to_string(),
                ),
            )?,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let feedback = read_json(response).await?;
        assert_eq!(feedback["is_correct"].as_bool(), Some(false));
        assert_eq!(feedback["completed"].as_bool(), Some(true));
        assert_eq!(feedback["score"]["correct_count"], 0);
        Ok(())
    }

    #[tokio::test]
    async fn web_server_refuses_a_completed_quiz_session() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let details = app.show_quiz_session(&session_id.to_string())?;
        let question = &details.plan.ordered_questions[0];
        app.answer_quiz(
            session_id,
            &QuizAnswer {
                question_id: question.question_id,
                version_id: question.version_id,
                selected_option_ids: vec!["a".to_owned()],
                elapsed_ms: Some(500),
                answered_at: Utc::now(),
            },
        )?;
        app.finish_quiz(session_id)?;
        let reference = session_id.to_string();
        let result = BoundWebQuizServer::bind(
            app,
            &reference,
            WebQuizOptions::default(),
            Duration::from_secs(60),
        )
        .await;
        assert!(matches!(result, Err(WebQuizError::SessionNotInProgress)));
        Ok(())
    }

    #[tokio::test]
    async fn expired_token_is_rejected_by_the_http_api() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, session_id) = create_test_quiz(&directory)?;
        let router =
            test_router(app, session_id, TEST_TOKEN, Instant::now() - Duration::from_secs(1));
        let response = call(
            router,
            build_test_request(Method::GET, "/api/quiz", Some(TEST_TOKEN), Body::empty())?,
        )
        .await;
        assert_eq!(response.status(), StatusCode::GONE);
        Ok(())
    }
}
