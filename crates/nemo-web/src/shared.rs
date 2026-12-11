//! Helpers partagés par les serveurs web de quiz et de transfert.

use std::{
    io,
    net::{Ipv4Addr, UdpSocket},
    time::Instant,
};

use tokio::sync::watch;

use axum::{
    body::Body,
    http::{HeaderValue, Response, header},
};
use qrcode::{Color, QrCode};

use crate::quiz::WebQuizError;

pub(super) fn asset_response(
    content_type: &'static str,
    content: impl Into<Body>,
) -> Response<Body> {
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

pub(super) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left_byte, right_byte)| difference | (left_byte ^ right_byte))
        == 0
}

pub(super) async fn wait_for_shutdown(
    mut shutdown_receiver: watch::Receiver<bool>,
    expires_at: Instant,
) {
    let expires_at = tokio::time::Instant::from_std(expires_at);
    // Le serveur est une activité : Ctrl+C demande confirmation, puis l'arrêt propre
    // (nemo-shutdown) termine le serveur proprement.
    let _activity = nemo_shutdown::activity("serveur web local");
    tokio::select! {
        _ = tokio::time::sleep_until(expires_at) => {},
        () = nemo_shutdown::token().requested() => {},
        changed = shutdown_receiver.changed() => {
            let _ = changed;
        },
    }
}

pub(super) fn detect_lan_ipv4() -> io::Result<Ipv4Addr> {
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

pub(super) const QR_QUIET_ZONE_MODULES: usize = 4;

pub(super) fn render_qr(url: &str) -> Result<Option<String>, WebQuizError> {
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

pub(super) fn render_qr_for_width(
    url: &str,
    terminal_width: usize,
) -> Result<Option<String>, WebQuizError> {
    let code = QrCode::new(url.as_bytes()).map_err(|error| WebQuizError::Qr(error.to_string()))?;
    let matrix_width = code.width() + QR_QUIET_ZONE_MODULES * 2;
    if terminal_width < matrix_width {
        return Ok(None);
    }
    if terminal_width >= matrix_width.saturating_mul(2) {
        return Ok(Some(code.render::<char>().quiet_zone(true).module_dimensions(2, 1).build()));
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
