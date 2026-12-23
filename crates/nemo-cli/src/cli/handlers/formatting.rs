/// Formate une durée audio en `m:ss.mmm` ou `h:mm:ss.mmm`.
pub(crate) fn format_duration_ms(duration_ms: u64) -> String {
    let hours = duration_ms / 3_600_000;
    let minutes = (duration_ms / 60_000) % 60;
    let seconds = (duration_ms / 1_000) % 60;
    let milliseconds = duration_ms % 1_000;

    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{milliseconds:03}")
    } else {
        format!("{minutes}:{seconds:02}.{milliseconds:03}")
    }
}

/// Formate un nombre à une décimale, avec la virgule du français.
pub(crate) fn format_decimal(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

/// Formate un montant : milliers séparés par une fine espace, virgule décimale, au moins
/// deux décimales et jusqu'à six pour ne pas arrondir à zéro un coût de quelques jetons.
pub(crate) fn format_money(value: f64, currency: &str) -> String {
    let fixed = format!("{value:.6}");
    let (whole, fraction) = fixed.split_once('.').unwrap_or((&fixed, ""));
    let fraction = fraction.trim_end_matches('0');
    let fraction = format!("{fraction:0<2}");
    let negative = whole.starts_with('-');
    let digits = whole.trim_start_matches('-');
    let grouped = super::format_count(digits.parse::<u64>().unwrap_or_default());
    format!("{}{grouped},{fraction}\u{a0}{currency}", if negative { "-" } else { "" })
}

/// Formate un pourcentage à deux décimales : virgule du français et espace
/// insécable avant le signe (`100,00 %`).
pub(crate) fn format_percent(value: f64) -> String {
    format!("{value:.2}\u{a0}%").replace('.', ",")
}

/// Formate une taille en octets avec des unités binaires lisibles.
pub(crate) fn format_size_bytes(size_bytes: u64) -> String {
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

#[cfg(test)]
mod tests {
    use super::{
        format_decimal, format_duration_ms, format_money, format_percent, format_size_bytes,
    };

    #[test]
    fn money_uses_thin_space_groups_the_decimal_comma_and_the_currency() {
        assert_eq!(format_money(0.000_246, "EUR"), "0,000246\u{a0}EUR");
        assert_eq!(format_money(1_234_567.891, "USD"), "1\u{202f}234\u{202f}567,891\u{a0}USD");
        assert_eq!(format_money(2.0, "EUR"), "2,00\u{a0}EUR");
    }

    #[test]
    fn decimals_use_the_french_comma() {
        assert_eq!(format_decimal(22.54), "22,5");
        assert_eq!(format_decimal(0.0), "0,0");
    }

    #[test]
    fn percentages_use_the_comma_and_a_no_break_space() {
        assert_eq!(format_percent(100.0), "100,00\u{a0}%");
        assert_eq!(format_percent(66.666), "66,67\u{a0}%");
    }

    #[test]
    fn audio_durations_use_readable_clock_format_without_losing_precision() {
        assert_eq!(format_duration_ms(0), "0:00.000");
        assert_eq!(format_duration_ms(65_432), "1:05.432");
        assert_eq!(format_duration_ms(3_600_007), "1:00:00.007");
    }

    #[test]
    fn file_sizes_use_binary_units_and_french_decimal_separator() {
        assert_eq!(format_size_bytes(0), "0 o");
        assert_eq!(format_size_bytes(1_023), "1023 o");
        assert_eq!(format_size_bytes(1_024), "1 Kio");
        assert_eq!(format_size_bytes(1_536), "1,5 Kio");
        assert_eq!(format_size_bytes(1_572_864), "1,5 Mio");
    }
}
