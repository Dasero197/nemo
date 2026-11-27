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
    use super::{format_duration_ms, format_size_bytes};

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
