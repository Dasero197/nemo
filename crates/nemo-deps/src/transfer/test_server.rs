//! Serveur HTTP minimal pour les tests (boucle locale, sans TLS).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Réponse préparée : statut, en-têtes et corps.
#[derive(Clone)]
pub struct Canned {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Répondre aux requêtes `Range: bytes=N-` avec 206.
    pub honour_range: bool,
}

impl Canned {
    pub fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self { status: 200, headers: Vec::new(), body: body.into(), honour_range: false }
    }

    pub fn status(status: u16) -> Self {
        Self { status, headers: Vec::new(), body: Vec::new(), honour_range: false }
    }
}

/// Chemin demandé et en-tête `Range` éventuel.
pub type Request = (String, Option<String>);

pub struct Server {
    pub base: String,
    pub requests: Arc<Mutex<Vec<Request>>>,
    handle: Option<JoinHandle<()>>,
}

impl Server {
    /// Sert les routes données, chacune répondue dans l'ordre (la dernière
    /// réponse est réutilisée), jusqu'à `max_requests` requêtes.
    pub fn start(routes: Vec<(String, Vec<Canned>)>, max_requests: usize) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}", listener.local_addr()?);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let routes = Arc::new(Mutex::new(routes));
        let own_base = base.clone();
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().take(max_requests) {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(match stream.try_clone() {
                    Ok(clone) => clone,
                    Err(_) => continue,
                });
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let path = request_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut range = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("range") {
                            range = Some(value.trim().to_owned());
                        }
                    }
                }
                if let Ok(mut log) = log.lock() {
                    log.push((path.clone(), range.clone()));
                }
                let canned = routes.lock().ok().and_then(|mut routes| {
                    routes.iter_mut().find(|(route, _)| *route == path).and_then(
                        |(_, responses)| {
                            if responses.len() > 1 {
                                Some(responses.remove(0))
                            } else {
                                responses.first().cloned()
                            }
                        },
                    )
                });
                let mut canned = canned.unwrap_or_else(|| Canned::status(404));
                // `@BASE@` dans un corps désigne l'adresse du serveur.
                if let Ok(text) = String::from_utf8(canned.body.clone()) {
                    canned.body = text.replace("@BASE@", &own_base).into_bytes();
                }
                let (status, body, extra) = match (canned.honour_range, range.as_deref()) {
                    (true, Some(value)) => {
                        let start = value
                            .strip_prefix("bytes=")
                            .and_then(|rest| rest.strip_suffix('-'))
                            .and_then(|start| start.parse::<usize>().ok())
                            .unwrap_or(0);
                        let total = canned.body.len();
                        let body = canned.body.get(start..).unwrap_or_default().to_vec();
                        let end = total.saturating_sub(1);
                        (
                            206,
                            body,
                            vec![(
                                "Content-Range".to_owned(),
                                format!("bytes {start}-{end}/{total}"),
                            )],
                        )
                    }
                    _ => (canned.status, canned.body.clone(), Vec::new()),
                };
                let mut head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (name, value) in canned.headers.iter().chain(extra.iter()) {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        Ok(Self { base, requests, handle: Some(handle) })
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Le fil se termine après `max_requests` requêtes ; on ne l'attend
        // pas pour ne pas bloquer un test qui en a envoyé moins.
        drop(self.handle.take());
    }
}
