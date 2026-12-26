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

pub(crate) use nemo_core::count_noun;

/// Horodatage RFC 3339 au format commun des fiches ; une valeur illisible reste telle quelle.
pub(crate) fn format_instant_text(raw: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(raw)
        .map_or_else(|_| raw.to_owned(), |instant| format_instant(&instant))
}

/// Formate un nombre à une décimale, avec la virgule du français.
pub(crate) fn format_decimal(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

/// Écrit un nombre enregistré avec un point décimal (`0.5`) avec la virgule du français (`0,5`) ;
/// une valeur qui n'est pas un nombre est rendue telle quelle.
pub(crate) fn decimal_comma_text(stored: &str) -> String {
    if nemo_config::parse_decimal(stored).is_some() {
        stored.replace('.', ",")
    } else {
        stored.to_owned()
    }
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

/// Formate une taille en octets : le format commun de `nemo-core`.
pub(crate) fn format_size_bytes(size_bytes: u64) -> String {
    nemo_core::format_size_bytes(size_bytes)
}

/// Formate un instant : le format commun de `nemo-core`, à la minute et en UTC.
pub(crate) fn format_instant<Tz: chrono::TimeZone>(instant: &chrono::DateTime<Tz>) -> String {
    nemo_core::format_instant(instant)
}

/// Niveau de détail en français pour l'affichage ; les valeurs des options (`--detail-level`)
/// et du `--json` restent `concise`, `standard`, `detailed`. Une valeur inconnue reste telle quelle.
pub(crate) fn detail_level_label(value: &str) -> String {
    match value {
        "concise" | "compact" => "concis",
        "standard" => "standard",
        "detailed" => "détaillé",
        other => other,
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::{
        count_noun, detail_level_label, format_decimal, format_duration_ms, format_money,
        format_percent, format_size_bytes,
    };

    #[test]
    fn money_uses_thin_space_groups_the_decimal_comma_and_the_currency() {
        assert_eq!(format_money(0.000_246, "EUR"), "0,000246\u{a0}EUR");
        assert_eq!(format_money(1_234_567.891, "USD"), "1\u{202f}234\u{202f}567,891\u{a0}USD");
        assert_eq!(format_money(2.0, "EUR"), "2,00\u{a0}EUR");
    }

    #[test]
    fn counted_nouns_agree_in_number() {
        assert_eq!(count_noun(0, "appel", "appels"), "0 appel");
        assert_eq!(count_noun(1, "élément traité", "éléments traités"), "1 élément traité");
        assert_eq!(count_noun(2, "appel", "appels"), "2 appels");
        assert_eq!(count_noun(1_500, "appel", "appels"), "1\u{202f}500 appels");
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

    #[test]
    fn detail_levels_are_shown_in_french_and_unknown_values_are_kept() {
        assert_eq!(detail_level_label("detailed"), "détaillé");
        assert_eq!(detail_level_label("concise"), "concis");
        assert_eq!(detail_level_label("compact"), "concis");
        assert_eq!(detail_level_label("standard"), "standard");
        assert_eq!(detail_level_label("autre"), "autre");
    }
}
