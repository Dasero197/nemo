//! Serveur temporaire et API HTTP du quiz web.

use std::{
    collections::HashSet,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::State,
    http::{HeaderMap, HeaderValue, Response, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use nemo_app::{AnswerQuizInput, FinishQuizInput, NemoApp, QuizSessionState, ShowQuizSessionInput};
use nemo_domain::{QuestionType, QuizSessionId};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::{
    net::TcpListener,
    sync::{Mutex, watch},
};
use uuid::Uuid;

use crate::shared::{
    DRAIN_TIMEOUT, asset_response, constant_time_eq, detect_lan_ipv4, render_qr, serve_until,
    wait_for_shutdown,
};

pub(super) const MAX_ANSWER_BODY_BYTES: usize = 8 * 1024;

/// Délai accordé au client pour envoyer le corps d'une réponse.
pub(super) const ANSWER_BODY_TIMEOUT: Duration = Duration::from_secs(10);

pub const MAX_WEB_TTL_MINUTES: u64 = 1_440;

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
    pub(super) fn validate(self) -> Result<Duration, WebQuizError> {
        if !(1..=MAX_WEB_TTL_MINUTES).contains(&self.ttl_minutes) {
            return Err(WebQuizError::InvalidTtl);
        }
        Ok(Duration::from_secs(self.ttl_minutes.saturating_mul(60)))
    }
}

/// Informations de démarrage du serveur destinées à l'adaptateur hôte.
/// `nemo-web` ne formate ni n'écrit directement dans un terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebQuizReady {
    pub session_reference: String,
    pub access_url: String,
    pub lan: bool,
    pub ttl_minutes: u64,
    pub qr_code: Option<String>,
}

#[derive(Debug, Error)]
pub enum WebQuizError {
    #[error("la durée --ttl doit être comprise entre 1 et 1440 minutes")]
    InvalidTtl,
    #[error("la session de quiz est introuvable ou inaccessible : {0}")]
    App(String),
    #[error("le serveur web de quiz ne peut pas démarrer")]
    Io(#[from] io::Error),
    #[error(
        "aucun réseau local privé détecté : connecte-toi à un réseau Wi-Fi ou Ethernet, ou lance `nemo quiz web` sans --lan"
    )]
    NoLocalNetwork,
    #[error("impossible de créer le QR code : {0}")]
    Qr(String),
    #[error("impossible de démarrer le runtime Tokio : {0}")]
    Runtime(String),
    #[error("la session demandée n'est pas en cours")]
    SessionNotInProgress,
    #[error("l'adaptateur hôte n'a pas pu présenter le démarrage du quiz web : {0}")]
    Presentation(String),
}

/// Démarre et maintient le serveur jusqu'à la fin du quiz, l'expiration TTL ou Ctrl+C.
/// La valeur du jeton n'est jamais placée dans une query string : elle est transmise
/// dans le fragment URL, puis envoyée aux seules routes API via Authorization.
///
/// L'adaptateur hôte (CLI ou future GUI) est responsable d'initialiser le subscriber
/// `tracing` avant l'appel ; en l'absence de subscriber, `tracing` ignore les traces.
#[tracing::instrument(skip_all, fields(operation = "web.quiz.start"))]
pub fn run_quiz_web(
    app: NemoApp,
    session_reference: &str,
    options: WebQuizOptions,
    on_ready: impl FnOnce(WebQuizReady) -> Result<(), String>,
) -> Result<(), WebQuizError> {
    let ttl = options.validate()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| WebQuizError::Runtime(error.to_string()))?;

    runtime.block_on(async move {
        let server = BoundWebQuizServer::bind(app, session_reference, options, ttl).await?;
        let qr_code = render_qr(server.access_url())?;
        on_ready(WebQuizReady {
            session_reference: session_reference.to_owned(),
            access_url: server.access_url().to_owned(),
            lan: options.lan,
            ttl_minutes: options.ttl_minutes,
            qr_code,
        })
        .map_err(WebQuizError::Presentation)?;
        server.serve().await
    })
}

pub(super) struct BoundWebQuizServer {
    pub(super) listener: TcpListener,
    pub(super) router: Router,
    pub(super) access_url: String,
    shutdown_receiver: watch::Receiver<bool>,
    expires_at: Instant,
}

impl BoundWebQuizServer {
    pub(super) async fn bind(
        app: NemoApp,
        session_reference: &str,
        options: WebQuizOptions,
        ttl: Duration,
    ) -> Result<Self, WebQuizError> {
        let app = Arc::new(app);
        let app_for_lookup = Arc::clone(&app);
        let reference = session_reference.to_owned();
        let details = tokio::task::spawn_blocking(move || {
            app_for_lookup
                .show_quiz_session_use_case(&ShowQuizSessionInput { session_reference: reference })
        })
        .await
        .map_err(|error| WebQuizError::Runtime(error.to_string()))?
        .map_err(|error| WebQuizError::App(error.to_string()))?
        .data;
        if details.session.state != QuizSessionState::InProgress {
            return Err(WebQuizError::SessionNotInProgress);
        }
        let session_id = details.session.id;
        let token = Uuid::new_v4().to_string();
        let advertised_ip = if options.lan {
            Some(detect_lan_ipv4().ok_or(WebQuizError::NoLocalNetwork)?)
        } else {
            None
        };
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

    pub(super) fn access_url(&self) -> &str {
        &self.access_url
    }

    pub(super) async fn serve(self) -> Result<(), WebQuizError> {
        let shutdown = wait_for_shutdown(self.shutdown_receiver, self.expires_at);
        serve_until(self.listener, self.router, shutdown, DRAIN_TIMEOUT)
            .await
            .map_err(WebQuizError::Io)
    }
}

pub(super) struct WebState {
    pub(super) app: Arc<NemoApp>,
    pub(super) session_id: QuizSessionId,
    pub(super) token: String,
    pub(super) expires_at: Instant,
    pub(super) shutdown_sender: watch::Sender<bool>,
    /// Sérialise les écritures et les lectures qui doivent voir un état cohérent.
    pub(super) answer_lock: Mutex<()>,
}

pub(super) fn build_router(state: Arc<WebState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/api/quiz", get(get_quiz))
        .route("/api/answer", post(submit_answer))
        .with_state(state)
}

#[derive(Debug, Serialize)]
pub(super) struct QuizView {
    session_ref: String,
    pub(super) question_count: usize,
    answered_count: usize,
    current_index: usize,
    completed: bool,
    score: Option<QuizScoreView>,
    pub(super) questions: Vec<QuizQuestionView>,
}

#[derive(Debug, Serialize)]
pub(super) struct QuizQuestionView {
    id: String,
    pub(super) question_type: QuestionType,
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

pub(super) struct ApiError {
    pub(super) status: StatusCode,
    message: &'static str,
}

impl ApiError {
    const fn unauthorized() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: "Jeton absent ou invalide. Ouvre le lien complet affiché par Nemo dans le terminal, ou scanne de nouveau son QR code.",
        }
    }

    const fn expired() -> Self {
        Self {
            status: StatusCode::GONE,
            message: "Cette session web a expiré. Relance `nemo quiz web` et ouvre le nouveau lien.",
        }
    }

    const fn invalid_answer() -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: "La réponse ne correspond pas à la question attendue. Recharge la page puis réponds de nouveau.",
        }
    }

    const fn finished() -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: "Cette session de quiz est terminée : le score est affiché dans le terminal Nemo.",
        }
    }

    const fn already_answered() -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: "Cette question a déjà reçu une réponse (autre onglet ou autre appareil).",
        }
    }

    const fn bad_request() -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: "Ta réponse n'a pas pu être lue. Recharge la page puis réponds de nouveau.",
        }
    }

    const fn payload_too_large() -> Self {
        Self {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: "La réponse envoyée est trop volumineuse. Recharge la page puis réponds de nouveau.",
        }
    }

    const fn request_timeout() -> Self {
        Self {
            status: StatusCode::REQUEST_TIMEOUT,
            message: "Ta réponse n'est pas arrivée en entier dans le délai imparti. Vérifie le réseau puis réponds de nouveau.",
        }
    }

    const fn internal() -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "Nemo n'a pas pu traiter cette réponse. Regarde le message dans le terminal Nemo ; si le problème persiste, relance `nemo quiz web`.",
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

#[tracing::instrument(skip_all, fields(operation = "web.quiz.read"))]
pub(super) async fn get_quiz(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
) -> Result<Response<Body>, ApiError> {
    authorize(&state, &headers)?;
    let _answer_guard = state.answer_lock.lock().await;
    authorize(&state, &headers)?;
    let details = load_session_details(&state).await?;
    Ok(json_no_store(build_quiz_view(&details)))
}

#[tracing::instrument(skip_all, fields(operation = "web.quiz.answer"))]
pub(super) async fn submit_answer(
    State(state): State<Arc<WebState>>,
    request: axum::http::Request<Body>,
) -> Result<Response<Body>, ApiError> {
    // L'authentification intervient avant toute lecture ou désérialisation du corps.
    let headers = request.headers().clone();
    authorize(&state, &headers)?;
    // Un corps annoncé mais jamais terminé ne retient pas la connexion indéfiniment.
    let body = tokio::time::timeout(
        ANSWER_BODY_TIMEOUT,
        to_bytes(request.into_body(), MAX_ANSWER_BODY_BYTES),
    )
    .await
    .map_err(|_| ApiError::request_timeout())?
    .map_err(|_| ApiError::payload_too_large())?;
    let request: SubmitAnswerRequest =
        serde_json::from_slice(&body).map_err(|_| ApiError::bad_request())?;

    let _answer_guard = state.answer_lock.lock().await;
    authorize(&state, &headers)?;
    let details = load_session_details(&state).await?;
    if details.session.state != QuizSessionState::InProgress {
        return Err(ApiError::finished());
    }
    let answered = details.answers.iter().map(|answer| answer.question_id).collect::<HashSet<_>>();
    if details.answers.iter().any(|answer| answer.question_id.to_string() == request.question_id) {
        return Err(ApiError::already_answered());
    }
    let next_question = details
        .plan
        .ordered_questions
        .iter()
        .find(|question| !answered.contains(&question.question_id))
        .ok_or_else(ApiError::finished)?;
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

    let app = Arc::clone(&state.app);
    let answer_input = AnswerQuizInput {
        session_reference: state.session_id.to_string(),
        question_id: next_question.question_id.to_string(),
        version_id: next_question.version_id.to_string(),
        selected_option_ids: request.option_ids,
        elapsed_ms: request.elapsed_ms.map(|elapsed| elapsed.min(MAX_ANSWER_ELAPSED_MS)),
    };
    let graded = tokio::task::spawn_blocking(move || app.answer_quiz_use_case(&answer_input))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(answer_error)?
        .data;

    let updated = load_session_details(&state).await?;
    let completed = updated.answers.len() == updated.plan.ordered_questions.len();
    let final_details = if completed {
        let app = Arc::clone(&state.app);
        let session_reference = state.session_id.to_string();
        let completed_details = tokio::task::spawn_blocking(move || {
            app.finish_quiz_use_case(&FinishQuizInput { session_reference })
        })
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .data;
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

/// Durée maximale retenue pour une réponse : un onglet resté ouvert plus longtemps
/// garde sa réponse, avec cette durée plafonnée, au lieu d'être refusé au stockage.
const MAX_ANSWER_ELAPSED_MS: u64 = 24 * 60 * 60 * 1000;

/// Seules les erreurs qui tiennent à la réponse elle-même (question retirée, version
/// changée, option refusée) disent que la réponse ne correspond pas ; une erreur de
/// stockage ou de verrou est une erreur interne, pas une faute du navigateur.
pub(super) fn answer_error(error: nemo_app::AppError) -> ApiError {
    if error.is_rejected_request() { ApiError::invalid_answer() } else { ApiError::internal() }
}

pub(super) async fn load_session_details(
    state: &WebState,
) -> Result<nemo_app::QuizSessionDetails, ApiError> {
    let app = Arc::clone(&state.app);
    let reference = state.session_id.to_string();
    tokio::task::spawn_blocking(move || {
        app.show_quiz_session_use_case(&ShowQuizSessionInput { session_reference: reference })
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map(|result| result.data)
    .map_err(|_| ApiError::internal())
}

pub(super) fn authorize(state: &WebState, headers: &HeaderMap) -> Result<(), ApiError> {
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

pub(super) fn build_quiz_view(details: &nemo_app::QuizSessionDetails) -> QuizView {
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
