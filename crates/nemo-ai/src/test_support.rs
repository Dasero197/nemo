//! Serveur HTTP local scripté pour les tests de contrat (aucun accès réseau).

use std::{
    error::Error,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

/// Réponse HTTP rejouée par le serveur scripté.
pub(crate) struct ScriptedReply {
    pub(crate) status: &'static str,
    pub(crate) extra_headers: &'static str,
    pub(crate) body: String,
}

impl ScriptedReply {
    pub(crate) fn json(status: &'static str, body: impl Into<String>) -> Self {
        Self { status, extra_headers: "", body: body.into() }
    }
}

/// Serveur qui répond aux connexions successives avec les réponses scriptées,
/// dans l'ordre, et capture chaque requête brute reçue.
pub(crate) struct ScriptedServer {
    pub(crate) base_url: String,
    requests: Arc<Mutex<Vec<String>>>,
    handle: JoinHandle<()>,
}

impl ScriptedServer {
    pub(crate) fn spawn(replies: Vec<ScriptedReply>) -> Result<Self, Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base_url = format!("http://{}", listener.local_addr()?);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            for reply in replies {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let request = read_request(&mut stream);
                if let Ok(mut all) = captured.lock() {
                    all.push(request);
                }
                let response = format!(
                    "HTTP/1.1 {}\r\ncontent-type: application/json\r\n{}content-length: {}\r\nconnection: close\r\n\r\n{}",
                    reply.status,
                    reply.extra_headers,
                    reply.body.len(),
                    reply.body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Ok(Self { base_url, requests, handle })
    }

    /// Attend la fin du serveur et renvoie les requêtes reçues.
    pub(crate) fn finish(self) -> Result<Vec<String>, Box<dyn Error>> {
        self.handle.join().map_err(|_| std::io::Error::other("thread HTTP de test paniqué"))?;
        let requests = self.requests.lock().map_err(|_| std::io::Error::other("verrou"))?;
        Ok(requests.clone())
    }
}

fn read_request(stream: &mut TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                bytes.extend_from_slice(buffer.get(..read).unwrap_or_default());
                if let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(bytes.get(..header_end).unwrap_or_default());
                    let content_length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or_default();
                    if bytes.len() >= header_end.saturating_add(4).saturating_add(content_length) {
                        break;
                    }
                }
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
