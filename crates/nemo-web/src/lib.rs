//! Adaptateurs HTTP temporaires pour le quiz web et le transfert de fichiers Nemo.
//!
//! Les routes, états serveur et traitements de transfert sont isolés dans leurs
//! modules respectifs. Cette façade conserve les points d'entrée publics du crate.
#![forbid(unsafe_code)]

mod quiz;
mod shared;
mod upload;

pub use quiz::{MAX_WEB_TTL_MINUTES, WebQuizError, WebQuizOptions, WebQuizReady, run_quiz_web};
pub use upload::{
    DeviceUploadReady, DeviceUploadTransport, MAX_DEVICE_UPLOAD_BYTES, UploadedFile,
    WebUploadError, receive_file_over_lan,
};

#[cfg(test)]
mod tests;
