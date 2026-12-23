use super::*;
use crate::{
    quiz::{
        BoundWebQuizServer, MAX_ANSWER_BODY_BYTES, WebState, authorize, build_quiz_view,
        build_router,
    },
    shared::{
        HEADER_READ_TIMEOUT, QR_QUIET_ZONE_MODULES, constant_time_eq, render_qr_for_width,
        serve_until, wait_for_shutdown,
    },
    upload::{
        DeviceUploadState, build_upload_router, decode_upload_filename, extract_trycloudflare_url,
    },
};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, header},
};
use chrono::Utc;
use nemo_app::{NemoApp, QuizAnswer, QuizSessionState};
use nemo_domain::{QuestionType, QuizSessionId};
use qrcode::QrCode;
use std::{
    collections::HashSet,
    error::Error,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::{Mutex, watch},
};
use tower::ServiceExt;
use uuid::Uuid;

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
    create_test_quiz_with_questions(directory, question_type, 1)
}

fn create_test_quiz_with_questions(
    directory: &tempfile::TempDir,
    question_type: QuestionType,
    question_count: usize,
) -> Result<(NemoApp, QuizSessionId), Box<dyn Error>> {
    let app = NemoApp::initialize(directory.path().join("vault"), None)?;
    let year = app.create_year("2026-2027", None, None, None)?;
    app.use_year(&year.label)?;
    let course = app.create_course("Apprentissage automatique", None)?;
    app.use_reference(&course.id.short_ref())?;
    let topic =
        app.create_topic("Régularisation", Some(&course.id.short_ref()), None, Vec::new(), None)?;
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
        QuestionType::OpenQuestion => Vec::new(),
    };
    let mut versions = Vec::new();
    for index in 0..question_count {
        let payload = nemo_app::QuestionPayload::new(
            question_type,
            if question_count == 1 {
                "Quel est l'effet de la régularisation L2 ?".to_owned()
            } else {
                format!("Quel est l'effet de la régularisation L2 ? ({index})")
            },
            options.clone(),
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
        versions.push(version);
    }
    app.start_question_review_iteration(Some(&course.id.short_ref()))?;
    for version in &versions {
        app.choose_review_iteration_item(&version.id.to_string(), "approve", None)?;
    }
    app.confirm_review_iteration()?;
    let details = app.start_quiz(Some(&course.id.short_ref()), &[], question_count, 0)?;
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
        idle_timeout: crate::upload::UPLOAD_IDLE_TIMEOUT,
        upload_state: AtomicU8::new(0),
        uploaded_name: Mutex::new(None),
    });
    (build_upload_router(Arc::clone(&state)), state, shutdown_receiver)
}

#[test]
fn retaining_an_uploaded_file_keeps_it_after_the_upload_handle_is_dropped()
-> Result<(), Box<dyn Error>> {
    let work = tempfile::tempdir()?;
    let staging = nemo_fs::scratch::ScratchGroup::create(work.path())?;
    let path = staging.path().join("rapport.txt");
    std::fs::write(&path, "rapport reçu")?;
    let group_path = staging.path().to_path_buf();
    let uploaded =
        UploadedFile { path: path.clone(), original_name: "rapport.txt".to_owned(), staging };

    let retained_path = uploaded.retain();
    assert_eq!(std::fs::read_to_string(&retained_path)?, "rapport reçu");
    assert!(!retained_path.starts_with(work.path()), "hors du dossier que le balayage parcourt");
    assert!(!group_path.exists(), "le dossier de réception est retiré");
    assert_eq!(nemo_fs::scratch::sweep(work.path(), std::time::Duration::ZERO).removed, 0);
    let retained_directory = retained_path
        .parent()
        .ok_or_else(|| io::Error::other("le chemin conservé n'a pas de dossier parent"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &std::path::Path| {
            std::fs::metadata(path).map(|meta| meta.permissions().mode() & 0o777)
        };
        assert_eq!(mode(retained_directory)?, 0o700, "le dossier conservé n'est pas listable");
    }
    std::fs::remove_dir_all(retained_directory)?;
    Ok(())
}

#[test]
fn a_reception_folder_left_by_a_killed_command_is_swept_by_the_next_reception()
-> Result<(), Box<dyn Error>> {
    let work = tempfile::tempdir()?;
    let dead = work.path().join("0198-dead");
    std::fs::create_dir_all(dead.join("received"))?;
    std::fs::write(dead.join("lock"), b"")?;
    std::fs::write(dead.join("received/partiel.bin"), vec![1_u8; 5000])?;
    let live = nemo_fs::scratch::ScratchGroup::create(work.path())?;

    let (reception, received) = crate::upload::open_reception(work.path())?;

    assert!(!dead.exists(), "le dossier d'une réception tuée est balayé");
    assert!(live.path().exists(), "celui d'une réception vivante est gardé");
    assert!(received.is_dir() && received.starts_with(reception.path()));
    Ok(())
}

fn build_upload_request(
    token: Option<&str>,
    filename: &str,
    body: Body,
) -> Result<Request<Body>, Box<dyn Error>> {
    let mut builder =
        Request::builder().method(Method::POST).uri("/upload").header("x-nemo-filename", filename);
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
    for invalid in [
        "",
        "%2e%2e%2Fsecret",
        "a%2Fb.pdf",
        "a%5Cb.pdf",
        "%00",
        "%ZZ",
        // Noms sans aucun caractère visible : espace, insécable, largeur nulle, BOM.
        "%20",
        "%20%20%20",
        "%C2%A0",
        "%E2%80%8B",
        "%EF%BB%BF%E2%80%8B%20",
        // Marque de direction au milieu d'un nom visible : « gpj.exe » s'afficherait
        // « exe.jpg ».
        "%E2%80%AEgpj.exe",
        "rapport%E2%80%AEfdp.txt",
        "a%E2%81%A6b.txt",
        "a%C2%ADb.txt",
    ] {
        assert!(decode_upload_filename(invalid).is_err(), "accepted invalid filename {invalid}");
    }
}

#[tokio::test]
async fn upload_api_requires_token_receives_one_file_and_stops_accepting_more()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (router, state, mut shutdown_receiver) = upload_test_router(&directory, 100);
    let unauthorized =
        call(router.clone(), build_upload_request(None, "rapport.pdf", Body::from("PDF"))?).await;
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(directory.path().join("rapport TP.pdf"))?.permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "le document reçu reste privé");
    }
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
async fn oversized_upload_is_removed_and_the_same_link_can_be_retried() -> Result<(), Box<dyn Error>>
{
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

#[tokio::test]
async fn a_refused_file_name_says_how_to_repair_it() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (router, state, _shutdown_receiver) = upload_test_router(&directory, 1024);
    let response = call(
        router,
        build_upload_request(Some(TEST_TOKEN), "rapport%E2%80%AEfdp.txt", Body::from("x"))?,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = read_json(response).await?;
    let message = body["error"].as_str().unwrap_or_default();
    assert!(message.contains("Renomme le fichier"), "{message}");
    assert_eq!(state.upload_state.load(Ordering::Acquire), 0);
    Ok(())
}

#[tokio::test]
async fn a_silent_connection_frees_the_link_for_a_retry() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (router, state, _shutdown_receiver) = upload_test_router(&directory, 1024);
    // Délai court pour le test : le comportement est celui de `UPLOAD_IDLE_TIMEOUT`.
    let state = {
        let (shutdown_sender, _receiver) = watch::channel(false);
        Arc::new(DeviceUploadState {
            token: state.token.clone(),
            expires_at: state.expires_at,
            shutdown_sender,
            staging_directory: state.staging_directory.clone(),
            max_bytes: state.max_bytes,
            idle_timeout: Duration::from_millis(150),
            upload_state: AtomicU8::new(0),
            uploaded_name: Mutex::new(None),
        })
    };
    drop(router);
    let router = build_upload_router(Arc::clone(&state));

    // Un morceau arrive, puis plus rien, sans que la connexion soit fermée.
    let (mut sender, channel) = http_body_util::channel::Channel::<axum::body::Bytes>::new(4);
    sender.send(hyper::body::Frame::data(axum::body::Bytes::from_static(b"debut"))).await?;
    let stalled = call(
        router.clone(),
        build_upload_request(Some(TEST_TOKEN), "video.mp4", Body::new(channel))?,
    )
    .await;
    assert_eq!(stalled.status(), StatusCode::REQUEST_TIMEOUT);
    assert_eq!(state.upload_state.load(Ordering::Acquire), 0, "le lien est libéré");
    assert!(!directory.path().join("video.mp4").exists(), "le fichier partiel est retiré");
    drop(sender);

    let retry =
        call(router, build_upload_request(Some(TEST_TOKEN), "video.mp4", Body::from("complet"))?)
            .await;
    assert_eq!(retry.status(), StatusCode::CREATED);
    Ok(())
}

#[test]
fn the_web_pages_and_errors_name_the_next_gesture() {
    let quiz = include_str!("quiz.rs");
    assert!(quiz.contains("Relance `nemo quiz web` et ouvre le nouveau lien."));
    assert!(!quiz.contains("Le corps JSON"), "pas de jargon dans la page");
    let app = include_str!("../assets/app.js");
    assert!(
        app.contains("le score est affiché dans le terminal Nemo"),
        "une réponse perdue après la dernière question renvoie au terminal"
    );
    let upload = include_str!("../assets/upload.js");
    assert!(upload.contains("la commande Nemo s’est arrêtée ou le lien a expiré"));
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

/// Le tunnel est un programme tiers exposé au réseau : il ne reçoit pas les clés d'API
/// de l'environnement de Nemo (variable de profil comprise) et ne garde que sa liste
/// blanche : ni jeton ni variable ordinaire.
#[cfg(unix)]
#[tokio::test]
async fn the_tunnel_program_does_not_inherit_secrets() -> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt as _;

    // Variable réellement héritée du processus de test, déclarée comme secret de profil.
    let inherited = "CARGO_PKG_NAME";
    assert!(std::env::var_os(inherited).is_some(), "cargo définit {inherited} pour les tests");
    nemo_shutdown::process::register_secret_env(inherited);

    let directory = tempfile::tempdir()?;
    let log = directory.path().join("env.log");
    let program = directory.path().join("fake-cloudflared");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nprintf 'secret=%s path=%s' \"${{{inherited}-absent}}\" \"${{PATH:+present}}\" > '{}'\nprintf ' other=%s' \"${{CARGO_MANIFEST_DIR-absent}}\" >> '{}'\necho 'https://calm.trycloudflare.com' >&2\nexec sleep 30\n",
            log.display(),
            log.display()
        ),
    )?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;

    let mut started = crate::upload::start_tunnel_program(&program, 1).await?;
    let _ = started.child.kill().await;
    let _ = started.child.wait().await;

    assert_eq!(started.url, "https://calm.trycloudflare.com");
    assert_eq!(std::fs::read_to_string(&log)?, "secret=absent path=present other=absent");
    Ok(())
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
async fn live_upload_server_returns_the_file_and_stops_after_success() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (router, state, mut shutdown_receiver) = upload_test_router(&directory, 100);
    let server_task = tokio::spawn(async move {
        serve_until(
            listener,
            router,
            async move {
                let _ = shutdown_receiver.changed().await;
            },
            Duration::from_secs(1),
        )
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

    // La résolution de la tâche `serve` confirme que l'arrêt gracieux a
    // terminé et que le listener a été libéré. Ne pas sonder ensuite le port :
    // les pare-feu et piles TCP de Windows peuvent filtrer/refuser cette
    // connexion avec un délai différent de celui de Linux et macOS.
    tokio::time::timeout(Duration::from_secs(2), server_task).await???;
    assert_eq!(state.upload_state.load(Ordering::Acquire), 2);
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
            QuestionType::OpenQuestion => "",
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
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));

    let unauthorized =
        call(router.clone(), build_test_request(Method::GET, "/api/quiz", None, Body::empty())?)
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
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));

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
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));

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
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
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
async fn an_absurd_answer_duration_is_capped_instead_of_refused_as_a_wrong_answer()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (app, session_id) = create_test_quiz(&directory)?;
    let details = app.show_quiz_session(&session_id.to_string())?;
    let question_id = details.plan.ordered_questions[0].question_id.to_string();
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
    let payload = serde_json::json!({
        "question_id": question_id,
        "option_ids": ["a"],
        "elapsed_ms": u64::MAX,
    })
    .to_string();
    let response = call(
        router,
        build_test_request(Method::POST, "/api/answer", Some(TEST_TOKEN), Body::from(payload))?,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    Ok(())
}

#[test]
fn a_refused_answer_says_it_does_not_match() {
    let refused = nemo_app::AppError::Refused("x".to_owned());
    assert_eq!(crate::quiz::answer_error(refused).status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn simultaneous_submissions_for_one_question_are_serialized() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (app, session_id) = create_test_quiz(&directory)?;
    let details = app.show_quiz_session(&session_id.to_string())?;
    let question_id = details.plan.ordered_questions[0].question_id.to_string();
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
    let body = Body::from(
        serde_json::json!({
            "question_id": question_id,
            "option_ids": ["a"],
        })
        .to_string(),
    );
    let first_request = build_test_request(Method::POST, "/api/answer", Some(TEST_TOKEN), body)?;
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
async fn shutdown_signal_fires_after_quiz_completion_notification() -> Result<(), Box<dyn Error>> {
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
    let compact_widths = compact_rows.iter().map(|row| row.chars().count()).collect::<HashSet<_>>();
    let wide_widths = wide_rows.iter().map(|row| row.chars().count()).collect::<HashSet<_>>();

    assert!(compact_rows.len() > 20, "la matrice QR compacte est anormalement courte");
    assert_eq!(
        compact_widths.len(),
        1,
        "les lignes du QR compact doivent avoir une largeur constante"
    );
    assert_eq!(wide_widths.len(), 1, "les lignes du QR large doivent avoir une largeur constante");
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

    let (status, _, javascript) = network_request(address, "GET", "/app.js", None, None).await?;
    assert_eq!(status, StatusCode::OK.as_u16());
    assert!(javascript.contains("Authorization"));
    let (status, _, stylesheet) = network_request(address, "GET", "/style.css", None, None).await?;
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
        network_request(address, "POST", "/api/answer", Some(&server_token), Some(&answer)).await?;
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
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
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
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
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
async fn passing_a_question_is_persisted_as_an_incorrect_answer() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (app, session_id) = create_test_quiz(&directory)?;
    let details = app.show_quiz_session(&session_id.to_string())?;
    let question_id = details.plan.ordered_questions[0].question_id.to_string();
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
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
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() - Duration::from_secs(1));
    let response = call(
        router,
        build_test_request(Method::GET, "/api/quiz", Some(TEST_TOKEN), Body::empty())?,
    )
    .await;
    assert_eq!(response.status(), StatusCode::GONE);
    Ok(())
}

#[tokio::test]
async fn a_half_sent_request_does_not_keep_the_server_alive_after_shutdown()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (router, _state, _shutdown_receiver) = upload_test_router(&directory, 100);
    let (stop_sender, mut stop_receiver) = watch::channel(false);
    let server_task = tokio::spawn(async move {
        serve_until(
            listener,
            router,
            async move {
                let _ = stop_receiver.changed().await;
            },
            Duration::from_millis(300),
        )
        .await
    });

    // Un client du réseau local laisse ses en-têtes inachevés, et un second ne
    // termine jamais le corps annoncé.
    let mut half_headers = tokio::net::TcpStream::connect(address).await?;
    half_headers.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nX-A: ").await?;
    let mut half_body = tokio::net::TcpStream::connect(address).await?;
    half_body
        .write_all(
            format!(
                "POST /upload HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {TEST_TOKEN}\r\nX-Nemo-Filename: a.txt\r\nContent-Length: 10\r\n\r\nab"
            )
            .as_bytes(),
        )
        .await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let _ = stop_sender.send(true);
    // Avant le correctif, `axum::serve` attendait ces connexions sans limite.
    tokio::time::timeout(Duration::from_secs(3), server_task).await???;
    drop((half_headers, half_body));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn unfinished_headers_are_cut_after_the_header_delay_without_any_shutdown()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (router, _state, _shutdown_receiver) = upload_test_router(&directory, 100);
    let server_task = tokio::spawn(async move {
        serve_until(listener, router, std::future::pending::<()>(), Duration::from_secs(1)).await
    });

    let mut client = tokio::net::TcpStream::connect(address).await?;
    client.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nX-A: ").await?;
    let started = tokio::time::Instant::now();
    // Le serveur doit fermer la connexion de lui-même : la lecture se termine.
    let mut received = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut client, &mut received).await?;
    let waited = started.elapsed();
    assert!(waited >= HEADER_READ_TIMEOUT, "fermée trop tôt : {waited:?}");
    assert!(waited < HEADER_READ_TIMEOUT + Duration::from_secs(5), "fermée trop tard : {waited:?}");
    assert!(!server_task.is_finished(), "le serveur continue de servir");
    server_task.abort();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_answer_body_that_never_ends_is_refused_after_a_delay() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (app, session_id) = create_test_quiz(&directory)?;
    let router =
        test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(600));
    let (_sender, channel) = http_body_util::channel::Channel::<axum::body::Bytes>::new(1);
    let response = call(
        router,
        build_test_request(Method::POST, "/api/answer", Some(TEST_TOKEN), Body::new(channel))?,
    )
    .await;
    assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    Ok(())
}

#[test]
fn network_errors_name_the_cause_once_and_the_command_to_run() {
    let io_error = io::Error::other("cause-unique");
    let quiz = anyhow_like(&WebQuizError::from(io_error));
    assert_eq!(quiz.matches("cause-unique").count(), 1, "{quiz}");
    let upload = anyhow_like(&WebUploadError::from(io::Error::other("cause-unique")));
    assert_eq!(upload.matches("cause-unique").count(), 1, "{upload}");

    let no_network = WebQuizError::NoLocalNetwork.to_string();
    assert!(no_network.contains("`nemo quiz web`"), "{no_network}");
    let no_network = WebUploadError::NoLocalNetwork.to_string();
    assert!(no_network.contains("--upload-tunnel"), "{no_network}");
    let no_upload = WebUploadError::NoUpload.to_string();
    assert!(no_upload.contains("`nemo ingest add --upload"), "{no_upload}");
}

/// Le message et la chaîne des causes, comme l'affiche la CLI (`{:#}` d'anyhow).
fn anyhow_like(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[tokio::test]
async fn answering_twice_names_the_real_cause_and_the_state_stays_readable()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (app, session_id) =
        create_test_quiz_with_questions(&directory, QuestionType::SingleChoice, 2)?;
    let details = app.show_quiz_session(&session_id.to_string())?;
    let first = details.plan.ordered_questions[0].question_id.to_string();
    let router = test_router(app, session_id, TEST_TOKEN, Instant::now() + Duration::from_secs(60));
    let payload = serde_json::json!({ "question_id": first, "option_ids": ["a"] }).to_string();
    let ok = call(
        router.clone(),
        build_test_request(
            Method::POST,
            "/api/answer",
            Some(TEST_TOKEN),
            Body::from(payload.clone()),
        )?,
    )
    .await;
    assert_eq!(ok.status(), StatusCode::OK);

    // Deuxième onglet : la session continue, le message ne doit pas la dire terminée.
    let duplicate = call(
        router.clone(),
        build_test_request(Method::POST, "/api/answer", Some(TEST_TOKEN), Body::from(payload))?,
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    let body = read_json(duplicate).await?;
    let message = body["error"].as_str().unwrap_or_default();
    assert!(message.contains("déjà reçu une réponse"), "{message}");
    assert!(!message.contains("n'accepte plus"), "{message}");

    let view = read_json(
        call(
            router,
            build_test_request(Method::GET, "/api/quiz", Some(TEST_TOKEN), Body::empty())?,
        )
        .await,
    )
    .await?;
    assert_eq!(view["completed"].as_bool(), Some(false));
    assert_eq!(view["answered_count"], 1);
    Ok(())
}

#[test]
fn quiz_page_survives_network_loss_reload_and_long_options() {
    let script = include_str!("../assets/app.js");
    assert!(script.contains("sessionStorage"), "le jeton doit survivre à un rechargement");
    assert!(script.contains("error.network"), "les coupures réseau doivent être gérées");
    assert!(script.contains("httpStatus === 409"), "une réponse déjà enregistrée relit l'état");
    assert!(script.contains("function handleFailure"), "les échecs sont traités à part");
    assert!(script.contains("Hors ligne") && script.contains("\"Connecté\""));
    let send = script.split("async function sendAnswer").nth(1).unwrap_or("");
    let (success, _) = send.split_once("catch (error)").unwrap_or(("", ""));
    assert!(
        success.contains("connection.textContent = \"Connecté\""),
        "le badge est remis dans le chemin de succès"
    );
    assert!(include_str!("../assets/index.html").contains("id=\"retry\""));
    assert!(
        include_str!("../assets/style.css")
            .contains(".option span { min-width: 0; overflow-wrap: anywhere;")
    );
}

#[test]
fn web_pages_use_the_decimal_comma_and_show_the_correct_answer() {
    let quiz = include_str!("../assets/app.js");
    assert!(!quiz.contains("bonne(s)"), "le pluriel s'accorde");
    assert!(quiz.contains("replace(\".\", \",\")"), "virgule décimale dans les pourcentages");
    assert!(quiz.contains("bonnes réponses") && quiz.contains("bonne réponse"));
    assert!(
        quiz.contains("correct_option_ids"),
        "la bonne réponse envoyée par le serveur doit être affichée"
    );
    assert!(!quiz.contains("percentage.toFixed(1)"));
    let upload = include_str!("../assets/upload.js");
    assert!(upload.contains("toFixed(1).replace(\".\", \",\")"), "tailles avec virgule");
}

#[test]
fn upload_page_keeps_the_link_and_lets_the_same_file_be_chosen_again() {
    let script = include_str!("../assets/upload.js");
    assert!(script.contains("sessionStorage"));
    assert!(script.contains("fileInput.value = \"\""));
    assert!(script.contains("nemo ingest add --upload --source <type>"));
    assert!(!script.contains("add --upload`"), "la commande citée est complète");
    assert!(!script.contains("pour obtenir un nouveau lien.\");\n    });"));
    let handler = script.split("request.addEventListener(\"error\"").nth(1).unwrap_or("");
    assert!(!handler.is_empty());
    assert!(!handler.contains("nouveau lien"), "le même lien reste valable");
    assert!(
        handler.contains("choisis de nouveau le fichier")
            || handler.contains("Choisis de nouveau le fichier")
    );
}
