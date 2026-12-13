//! Client HTTP : construction, politique de redirection, lecture de petits documents
//! et classification des erreurs de réponse.

use super::*;

impl HttpClient {
    /// Client de production : HTTPS uniquement.
    pub fn new() -> Result<Self> {
        Self::build(false)
    }

    /// Client de test : accepte aussi `http://127.0.0.1`.
    pub fn allowing_loopback_http() -> Result<Self> {
        Self::build(true)
    }

    fn build(allow_loopback_http: bool) -> Result<Self> {
        let builder = |timeout: Duration| {
            Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .timeout(timeout)
                .redirect(redirect_policy(allow_loopback_http))
                .user_agent(USER_AGENT)
                .build()
                .map_err(|error| {
                    DepsError::new(ErrorKind::Io, format!("configuration du client HTTP : {error}"))
                })
        };
        // Le client bloquant applique ce délai à l'attente des en-têtes et à
        // chaque lecture, pas au transfert entier : un serveur muet est coupé
        // vite (erreur réseau temporaire, retentée avec reprise), et une
        // annulation n'attend jamais plus que ce délai.
        Ok(Self {
            api: builder(Duration::from_secs(60))?,
            download: builder(Duration::from_secs(30))?,
            allow_loopback_http,
        })
    }

    pub(super) fn checked_url(&self, url: &str) -> Result<Url> {
        let parsed = Url::parse(url).map_err(|error| {
            DepsError::new(ErrorKind::InvalidCatalog, format!("URL invalide {url} : {error}"))
        })?;
        if url_allowed(&parsed, self.allow_loopback_http) {
            Ok(parsed)
        } else {
            Err(DepsError::new(
                ErrorKind::SourceUnavailable,
                format!("{url} refusée : seules les URL HTTPS sont autorisées"),
            ))
        }
    }

    /// Récupère un petit document (API, fichier de sommes), taille bornée.
    pub fn get_bytes(&self, url: &str, accept: Option<&str>, max_bytes: u64) -> Result<Vec<u8>> {
        let parsed = self.checked_url(url)?;
        let mut request = self.api.get(parsed);
        if let Some(accept) = accept {
            request = request.header(reqwest::header::ACCEPT, accept);
        }
        let response = request.send().map_err(|error| request_error(url, &error))?;
        let response = ensure_success(url, response)?;
        let mut body = Vec::new();
        response.take(max_bytes.saturating_add(1)).read_to_end(&mut body).map_err(|error| {
            DepsError::new(ErrorKind::TransientNetwork, format!("lecture de {url} : {error}"))
        })?;
        if u64::try_from(body.len()).unwrap_or(u64::MAX) > max_bytes {
            return Err(DepsError::new(
                ErrorKind::SourceUnavailable,
                format!("{url} dépasse la taille maximale attendue ({max_bytes} octets)"),
            ));
        }
        Ok(body)
    }
}

fn redirect_policy(allow_loopback_http: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("trop de redirections")
        } else if url_allowed(attempt.url(), allow_loopback_http) {
            attempt.follow()
        } else {
            attempt.error("redirection vers une URL non HTTPS refusée")
        }
    })
}

fn url_allowed(url: &Url, allow_loopback_http: bool) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => {
            allow_loopback_http
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
        }
        _ => false,
    }
}

pub(super) fn request_error(url: &str, error: &reqwest::Error) -> DepsError {
    if error.is_redirect() {
        return DepsError::new(
            ErrorKind::SourceUnavailable,
            format!("{url} : redirection refusée ({error})"),
        );
    }
    if error.is_builder() {
        return DepsError::new(
            ErrorKind::InvalidCatalog,
            format!("{url} : requête invalide ({error})"),
        );
    }
    DepsError::new(ErrorKind::TransientNetwork, format!("{url} : {error}"))
}

pub(super) fn ensure_success(url: &str, response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let headers = response.headers();
    let rate_limited = headers
        .get("x-ratelimit-remaining")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == "0");
    let retry_after =
        retry_after(headers).or_else(|| rate_limited.then(|| rate_limit_reset(headers)).flatten());
    let kind = match status.as_u16() {
        401 | 403 if rate_limited => ErrorKind::TransientNetwork,
        408 | 425 | 429 | 500..=599 => ErrorKind::TransientNetwork,
        _ => ErrorKind::SourceUnavailable,
    };
    Err(DepsError::new(kind, format!("{url} : HTTP {status}")).with_retry_after(retry_after))
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers.get(RETRY_AFTER)?.to_str().ok()?.trim().parse::<u64>().ok().map(Duration::from_secs)
}

fn rate_limit_reset(headers: &HeaderMap) -> Option<Duration> {
    let reset = headers.get("x-ratelimit-reset")?.to_str().ok()?.trim().parse::<u64>().ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(Duration::from_secs(reset.saturating_sub(now)))
}

pub(super) fn content_range_start(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    let range = value.strip_prefix("bytes ")?;
    range.split_once('-')?.0.trim().parse().ok()
}
