//! Capture bornée des flux d'un processus enfant.
//!
//! FFmpeg, deep-filter ou Whisper écrivent d'abord une bannière et leur
//! progression, et la vraie erreur en dernier. Garder seulement le début
//! perdrait la ligne utile : [`HeadTailCapture`] garde le début et la fin,
//! compte ce qui est omis entre les deux, et ne grossit jamais au-delà de ses
//! bornes, quel que soit le volume écrit.
//!
//! ```
//! use nemo_shutdown::process::{CapturePolicy, HeadTailCapture};
//!
//! let mut capture = HeadTailCapture::new(CapturePolicy::Diagnostic);
//! capture.push(&vec![b'.'; 20 * 1024]);
//! capture.push(b"\nFINAL_ERROR");
//! assert!(capture.render().ends_with("FINAL_ERROR"));
//! assert!(!capture.is_complete());
//! ```

use std::collections::VecDeque;
use std::io::{self, Read};
use std::process::ExitStatus;
use std::thread::{self, JoinHandle};

/// Début gardé par [`CapturePolicy::Diagnostic`].
pub const DIAGNOSTIC_HEAD_BYTES: usize = 1024;
/// Fin gardée par [`CapturePolicy::Diagnostic`].
pub const DIAGNOSTIC_TAIL_BYTES: usize = 8 * 1024;

/// Ce qu'un flux doit garder. Chaque flux d'un enfant en choisit une.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapturePolicy {
    /// Tout, jusqu'à `max` octets : une sortie que l'appelant analyse (le JSON
    /// de ffprobe). Au-delà, la capture n'est plus complète et l'appelant doit
    /// refuser le résultat.
    Complete {
        /// Taille maximale gardée.
        max: usize,
    },
    /// Début et fin, pour expliquer un échec (stderr).
    Diagnostic,
    /// Seulement la fin : une sortie bavarde dont le volume ne doit jamais
    /// faire échouer l'outil (stdout de deep-filter).
    Discard {
        /// Fin gardée, pour le diagnostic.
        keep_tail: usize,
    },
}

impl CapturePolicy {
    fn limits(self) -> (usize, usize) {
        match self {
            Self::Complete { max } => (max, 0),
            Self::Diagnostic => (DIAGNOSTIC_HEAD_BYTES, DIAGNOSTIC_TAIL_BYTES),
            Self::Discard { keep_tail } => (0, keep_tail),
        }
    }
}

/// Début et fin d'un flux, et nombre total d'octets lus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadTailCapture {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    head_limit: usize,
    tail_limit: usize,
    total_bytes: u64,
}

impl HeadTailCapture {
    /// Capture vide qui suit `policy`.
    #[must_use]
    pub fn new(policy: CapturePolicy) -> Self {
        let (head_limit, tail_limit) = policy.limits();
        Self { head: Vec::new(), tail: VecDeque::new(), head_limit, tail_limit, total_bytes: 0 }
    }

    /// Ajoute des octets lus : le début se remplit d'abord, puis la fin glisse.
    pub fn push(&mut self, mut bytes: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(bytes.len() as u64);
        let room = self.head_limit.saturating_sub(self.head.len());
        let (head, rest) = bytes.split_at(room.min(bytes.len()));
        self.head.extend_from_slice(head);
        bytes = rest;
        if self.tail_limit == 0 || bytes.is_empty() {
            return;
        }
        if bytes.len() >= self.tail_limit {
            self.tail.clear();
            bytes = &bytes[bytes.len() - self.tail_limit..];
        } else {
            let overflow = (self.tail.len() + bytes.len()).saturating_sub(self.tail_limit);
            self.tail.drain(..overflow);
        }
        self.tail.extend(bytes);
    }

    /// Octets lus au total, gardés ou non.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Octets lus mais ni dans le début ni dans la fin.
    #[must_use]
    pub fn omitted_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub((self.head.len() + self.tail.len()) as u64)
    }

    /// `true` si rien n'a été omis : [`Self::bytes`] est le flux entier.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.omitted_bytes() == 0
    }

    /// Octets gardés, début puis fin.
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        let mut bytes = self.head.clone();
        bytes.extend(&self.tail);
        bytes
    }

    /// Texte gardé, sans espaces autour. Si une partie a été omise, une ligne
    /// `… [N octets omis] …` sépare le début de la fin. Les coupures ne laissent
    /// aucun caractère UTF-8 tronqué.
    #[must_use]
    pub fn render(&self) -> String {
        if self.is_complete() {
            return String::from_utf8_lossy(&self.bytes()).trim().to_owned();
        }
        let head = String::from_utf8_lossy(utf8_prefix(&self.head));
        let tail: Vec<u8> = self.tail.iter().copied().collect();
        let tail = String::from_utf8_lossy(utf8_suffix(&tail));
        let marker = format!("… [{} octets omis] …", self.omitted_bytes());
        [head.trim(), marker.as_str(), tail.trim()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Retire un caractère multioctet coupé à la fin.
fn utf8_prefix(bytes: &[u8]) -> &[u8] {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => &bytes[..error.valid_up_to()],
        _ => bytes,
    }
}

/// Retire les octets de continuation d'un caractère coupé au début.
fn utf8_suffix(bytes: &[u8]) -> &[u8] {
    let skipped =
        bytes.iter().take(3).take_while(|byte| (**byte & 0b1100_0000) == 0b1000_0000).count();
    &bytes[skipped..]
}

/// Comment un enfant s'est terminé, en français : « a terminé avec le code 1 »,
/// « a été arrêté par le signal 9 ».
#[must_use]
pub fn exit_phrase(status: ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("a terminé avec le code {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("a été arrêté par le signal {signal}");
        }
    }
    "a terminé sans code de sortie".to_owned()
}

/// Message d'échec d'un enfant : son nom, sa fin et le début et la fin de son
/// stderr. Exemple : « ffmpeg a terminé avec le code 1 : … ».
#[must_use]
pub fn failure_message(program: &str, status: ExitStatus, stderr: &HeadTailCapture) -> String {
    let detail = stderr.render();
    if detail.is_empty() {
        format!("{program} {} (stderr vide)", exit_phrase(status))
    } else {
        format!("{program} {} : {detail}", exit_phrase(status))
    }
}

/// Lit `reader` jusqu'au bout dans un fil dédié et rend sa capture. Le flux est
/// toujours drainé en entier : un enfant ne reste jamais bloqué sur un tube plein.
pub fn spawn_capture<R>(
    mut reader: R,
    policy: CapturePolicy,
) -> JoinHandle<io::Result<HeadTailCapture>>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut capture = HeadTailCapture::new(policy);
        let mut buffer = [0_u8; 8 * 1024];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(capture),
                Ok(count) => capture.push(&buffer[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_stream_is_kept_whole() {
        let mut capture = HeadTailCapture::new(CapturePolicy::Diagnostic);
        capture.push(b"  erreur : fichier introuvable\n");
        assert!(capture.is_complete());
        assert_eq!(capture.render(), "erreur : fichier introuvable");
    }

    #[test]
    fn the_last_line_survives_a_chatty_tool() {
        let mut capture = HeadTailCapture::new(CapturePolicy::Diagnostic);
        capture.push(b"ffmpeg version 9\n");
        for _ in 0..40 {
            capture.push(&[b'.'; 1000]);
        }
        capture.push(b"\nFINAL_ERROR");
        let text = capture.render();
        assert!(text.starts_with("ffmpeg version 9"), "{text}");
        assert!(text.ends_with("FINAL_ERROR"), "{text}");
        assert!(text.contains("octets omis"), "{text}");
        assert_eq!(capture.total_bytes(), 17 + 40_000 + 12);
        assert_eq!(
            capture.omitted_bytes(),
            capture.total_bytes() - (DIAGNOSTIC_HEAD_BYTES + DIAGNOSTIC_TAIL_BYTES) as u64
        );
    }

    #[test]
    fn complete_overflows_instead_of_dropping_silently() {
        let mut capture = HeadTailCapture::new(CapturePolicy::Complete { max: 4 });
        capture.push(b"{\"a\"");
        assert!(capture.is_complete());
        capture.push(b":1}");
        assert!(!capture.is_complete());
        assert_eq!(capture.bytes(), b"{\"a\"");
    }

    #[test]
    fn discard_keeps_only_the_tail_whatever_the_volume() {
        let mut capture = HeadTailCapture::new(CapturePolicy::Discard { keep_tail: 8 });
        capture.push(b"0123456789");
        capture.push(b"ab");
        assert_eq!(capture.bytes(), b"456789ab");
        capture.push(&vec![b'x'; 32 * 1024]);
        assert_eq!(capture.bytes().len(), 8);
        assert_eq!(capture.total_bytes(), 12 + 32 * 1024);
    }

    #[test]
    fn cuts_never_split_a_character() {
        let mut capture = HeadTailCapture::new(CapturePolicy::Diagnostic);
        // « é » fait deux octets : la borne du début tombe en son milieu, et le
        // `!` final décale la fin pour qu'elle commence aussi en son milieu.
        capture.push(&[b'a'; DIAGNOSTIC_HEAD_BYTES - 1]);
        capture.push("é".repeat(DIAGNOSTIC_TAIL_BYTES).as_bytes());
        capture.push(b"!");
        let tail: Vec<u8> = capture.tail.iter().copied().collect();
        assert!(std::str::from_utf8(&tail).is_err(), "la fin doit commencer dans un caractère");
        let text = capture.render();
        assert!(!text.contains('\u{fffd}'), "caractère coupé : {text}");
        assert!(text.ends_with("é!"));
    }

    #[cfg(unix)]
    #[test]
    fn failures_name_the_exit_without_debug_noise() {
        use std::os::unix::process::ExitStatusExt;
        let mut stderr = HeadTailCapture::new(CapturePolicy::Diagnostic);
        assert_eq!(
            failure_message("ffmpeg", ExitStatus::from_raw(1 << 8), &stderr),
            "ffmpeg a terminé avec le code 1 (stderr vide)"
        );
        stderr.push(b"Invalid data\n");
        assert_eq!(
            failure_message("ffmpeg", ExitStatus::from_raw(9), &stderr),
            "ffmpeg a été arrêté par le signal 9 : Invalid data"
        );
    }

    #[test]
    fn spawn_capture_drains_the_whole_stream() -> io::Result<()> {
        let data = vec![b'z'; 100 * 1024];
        let capture = spawn_capture(io::Cursor::new(data), CapturePolicy::Diagnostic)
            .join()
            .map_err(|_| io::Error::other("fil de capture interrompu"))??;
        assert_eq!(capture.total_bytes(), 100 * 1024);
        Ok(())
    }
}
