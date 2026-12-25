//! Tailles et horodatages affichés à l'utilisateur : un seul format pour toutes les
//! commandes, afin qu'une même grandeur ne s'écrive jamais de deux façons.

use chrono::{DateTime, TimeZone, Utc};

/// Taille en octets, en unités binaires et virgule décimale : `78 o`, `1,5 Kio`, `22 Mio`.
#[must_use]
pub fn format_size_bytes(size_bytes: u64) -> String {
    const UNITS: [&str; 6] = ["Kio", "Mio", "Gio", "Tio", "Pio", "Eio"];
    if size_bytes < 1_024 {
        return format!("{size_bytes} o");
    }

    let mut divisor = 1_u128;
    let bytes = u128::from(size_bytes);
    for unit in UNITS {
        divisor *= 1_024;
        let tenths = bytes.saturating_mul(10) / divisor;
        if bytes < divisor.saturating_mul(1_024) || unit == "Eio" {
            let whole = tenths / 10;
            let tenth = tenths % 10;
            return if tenth == 0 {
                format!("{whole} {unit}")
            } else {
                format!("{whole},{tenth} {unit}")
            };
        }
    }

    format!("{size_bytes} o")
}

/// Entier avec une fine espace insécable entre les milliers (`1 500` s'écrit `1\u{202f}500`).
#[must_use]
pub fn format_count(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push('\u{202f}');
        }
        grouped.push(digit);
    }
    grouped
}

/// Un nombre suivi de son nom accordé : « 0 ou 1 » prend le singulier (`1 appel`,
/// `0 appel`), au-delà le pluriel. Les milliers sont séparés comme dans [`format_count`].
#[must_use]
pub fn count_noun(count: u64, singular: &str, plural: &str) -> String {
    format!("{} {}", format_count(count), if count <= 1 { singular } else { plural })
}

/// Instant affiché à la minute, fuseau explicite : `2026-12-22 09:26 UTC`.
#[must_use]
pub fn format_instant<Tz: TimeZone>(instant: &DateTime<Tz>) -> String {
    instant.with_timezone(&Utc).format("%Y-%m-%d %H:%M UTC").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_use_binary_units_and_the_decimal_comma() {
        assert_eq!(format_size_bytes(0), "0 o");
        assert_eq!(format_size_bytes(1_023), "1023 o");
        assert_eq!(format_size_bytes(1_024), "1 Kio");
        assert_eq!(format_size_bytes(1_536), "1,5 Kio");
        assert_eq!(format_size_bytes(1_572_864), "1,5 Mio");
        assert_eq!(format_size_bytes(487_867), "476,4 Kio");
    }

    #[test]
    fn counts_are_grouped_and_agree_with_their_noun() {
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_500), "1\u{202f}500");
        assert_eq!(count_noun(0, "appel", "appels"), "0 appel");
        assert_eq!(count_noun(1, "question", "questions"), "1 question");
        assert_eq!(count_noun(2, "question", "questions"), "2 questions");
        assert_eq!(count_noun(1_500, "appel", "appels"), "1\u{202f}500 appels");
    }

    #[test]
    fn instants_are_shown_to_the_minute_in_utc() -> Result<(), chrono::ParseError> {
        let instant = DateTime::parse_from_rfc3339("2026-12-22T10:26:35.168454188+01:00")?;
        assert_eq!(format_instant(&instant), "2026-12-22 09:26 UTC");
        Ok(())
    }
}
