//! Macros de sortie du binaire. Ils délèguent tous au renderer central de `nemo-core`.

#[macro_export]
macro_rules! nemo_print {
    ($($argument:tt)*) => {{
        let _ = $crate::cli::output::write_stdout(format_args!($($argument)*), false);
    }};
}

#[macro_export]
macro_rules! nemo_println {
    () => {{
        let _ = $crate::cli::output::write_stdout(format_args!(""), true);
    }};
    ($($argument:tt)*) => {{
        let _ = $crate::cli::output::write_stdout(format_args!($($argument)*), true);
    }};
}

#[macro_export]
macro_rules! nemo_eprint {
    ($($argument:tt)*) => {{
        let _ = $crate::cli::output::write_stderr(format_args!($($argument)*), false);
    }};
}

#[macro_export]
macro_rules! nemo_eprintln {
    () => {{
        let _ = $crate::cli::output::write_stderr(format_args!(""), true);
    }};
    ($($argument:tt)*) => {{
        let _ = $crate::cli::output::write_stderr(format_args!($($argument)*), true);
    }};
}
