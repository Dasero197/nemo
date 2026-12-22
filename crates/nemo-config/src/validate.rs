//! Validation des bornes et des valeurs du fichier des defaults.

use crate::{DefaultsError, DefaultsFile};

pub(crate) const CURRENT_SCHEMA_VERSION: u32 = 1;

fn valid_program_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}

impl DefaultsFile {
    /// Vérifie la version, les types et les bornes sûres du fichier livré.
    pub fn validate(&self) -> Result<(), DefaultsError> {
        let invalid = |message: &str| DefaultsError::Invalid(message.to_owned());
        if self.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(invalid(&format!(
                "schema_version {} non pris en charge (attendu {})",
                self.schema_version, CURRENT_SCHEMA_VERSION
            )));
        }
        if self.app.timezone.parse::<chrono_tz::Tz>().is_err() {
            return Err(invalid("app.timezone doit être un identifiant IANA valide"));
        }
        if !(1..=100).contains(&self.cli.search_limit)
            || !(1..=100).contains(&self.cli.history_log_limit)
            || !(1..=100).contains(&self.cli.jobs_list_limit)
            || !(1..=100).contains(&self.cli.digest_runs_limit)
            || !(1..=100).contains(&self.cli.quiz_sessions_limit)
            || !(1..=500).contains(&self.cli.question_list_limit)
            || !(1..=100).contains(&self.cli.review_history_limit)
        {
            return Err(invalid("une limite CLI par défaut est hors de sa plage autorisée"));
        }
        if !matches!(self.cli.pdf_build_format.as_str(), "pdf" | "typst")
            || !matches!(
                self.cli.pdf_build_profile.as_str(),
                "essential" | "understanding" | "practice" | "exam" | "complete"
            )
            || !matches!(self.cli.pdf_detail_level.as_str(), "compact" | "standard" | "detailed")
            || !matches!(self.cli.transcript_format.as_str(), "text" | "srt" | "vtt" | "json")
            || self.cli.quiz_mode != "deterministic"
        {
            return Err(invalid("une valeur enum par défaut de la CLI est inconnue"));
        }
        if !(1..=100).contains(&self.quiz.count) || self.quiz.repeat_after_days > 365 {
            return Err(invalid("quiz.count ou quiz.repeat_after_days est hors limites"));
        }
        if !valid_program_name(&self.audio.ffmpeg_program)
            || !valid_program_name(&self.audio.ffprobe_program)
            || !(1..=300).contains(&self.audio.probe_timeout_seconds)
            || !(1..=86_400).contains(&self.audio.normalization_timeout_seconds)
            || !(1..=100).contains(&self.audio.deep_filter_timeout_realtime_factor)
            || !(8_000..=192_000).contains(&self.audio.normalization.sample_rate_hz)
            || !(1..=8).contains(&self.audio.normalization.channels)
        {
            return Err(invalid("audio.normalization contient une valeur hors limites"));
        }
        if !valid_program_name(&self.transcription.program)
            || !(1..=64).contains(&self.transcription.threads)
            || !(1..=86_400).contains(&self.transcription.timeout_seconds)
            || !(self.transcription.language == "auto"
                || (2..=3).contains(&self.transcription.language.len())
                    && self.transcription.language.bytes().all(|byte| byte.is_ascii_alphabetic()))
        {
            return Err(invalid("transcription.language ou transcription.threads est invalide"));
        }
        if self.document_extraction.ocr_languages.trim().is_empty()
            || self.document_extraction.ocr_languages.len() > 128
            || !self
                .document_extraction
                .ocr_languages
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'_' | b'-'))
        {
            return Err(invalid("document_extraction.ocr_languages est invalide"));
        }
        if !(1..=1_440).contains(&self.web_quiz.ttl_minutes)
            || !(60..=3_600).contains(&self.web_quiz.device_upload_ttl_seconds)
        {
            return Err(invalid("web_quiz contient une durée hors limites"));
        }
        if !(1..=10).contains(&self.processing.max_job_attempts) {
            return Err(invalid("processing.max_job_attempts doit être compris entre 1 et 10"));
        }
        self.validate_ai()?;
        self.validate_llm()?;
        self.validate_pdf_theme()?;
        for key in [
            "digest.detail_level",
            "question_generation.max_questions",
            "quiz.count",
            "quiz.repeat_after_days",
            "onboarding.postpone_hours",
            "workload.warn_calls",
            "workload.confirm_calls",
            "workload.warn_amplification",
            "workload.confirm_amplification",
        ] {
            if !self.user_defaults.contains_key(key) {
                return Err(invalid(&format!("user_defaults doit contenir `{key}`")));
            }
        }
        // Mêmes règles que `defaults.toml` : une seule déclaration par clé.
        for (key, value) in &self.user_defaults {
            let spec = crate::key_spec(key).ok_or_else(|| {
                invalid(&format!("user_defaults.{key} n'est pas une clé de defaults.toml"))
            })?;
            spec.check(value)
                .map_err(|error| DefaultsError::Invalid(format!("user_defaults : {error}")))?;
        }
        let quiz_count =
            self.user_defaults.get("quiz.count").and_then(|value| value.parse::<usize>().ok());
        let repeat_days = self
            .user_defaults
            .get("quiz.repeat_after_days")
            .and_then(|value| value.parse::<u32>().ok());
        if quiz_count != Some(self.quiz.count) || repeat_days != Some(self.quiz.repeat_after_days) {
            return Err(invalid(
                "user_defaults.quiz.* doit correspondre aux valeurs quiz.* typées",
            ));
        }
        Ok(())
    }

    fn validate_ai(&self) -> Result<(), DefaultsError> {
        let ai = &self.ai;
        if !(1..=600).contains(&ai.generation.timeout_seconds)
            || !ai.generation.temperature.is_finite()
            || !(0.0..=2.0).contains(&ai.generation.temperature)
        {
            return Err(DefaultsError::Invalid(
                "ai.generation contient une valeur hors limites".to_owned(),
            ));
        }

        let runtime = &ai.runtime;
        if runtime.max_requests_per_minute.is_some_and(|value| !(1..=10_000).contains(&value))
            || runtime
                .max_tokens_per_minute
                .is_some_and(|value| !(1..=1_000_000_000).contains(&value))
            || runtime.max_requests_per_day.is_some_and(|value| !(1..=100_000_000).contains(&value))
            || runtime
                .max_tokens_per_day
                .is_some_and(|value| !(1..=1_000_000_000_000).contains(&value))
            || runtime.max_quota_wait_seconds.is_some_and(|value| !(1..=604_800).contains(&value))
            || !(1..=128).contains(&runtime.max_concurrent_requests)
            || !(1..=3_600).contains(&runtime.cooldown_base_seconds)
            || runtime.cooldown_max_seconds < runtime.cooldown_base_seconds
            || runtime.cooldown_max_seconds > 86_400
        {
            return Err(DefaultsError::Invalid(
                "ai.runtime contient une valeur hors limites".to_owned(),
            ));
        }

        let tokenizer = &ai.tokenizer;
        if !matches!(
            tokenizer.backend.as_str(),
            "provider_estimate"
                | "provider-estimate"
                | "tiktoken"
                | "hugging_face"
                | "hugging-face"
                | "sentence_piece"
                | "sentencepiece"
                | "provider_reported"
                | "provider-reported"
        ) || !matches!(
            tokenizer.counting_scope.as_str(),
            "text_only"
                | "text-only"
                | "chat_messages"
                | "chat-messages"
                | "chat_messages_and_tools"
                | "chat-messages-and-tools"
                | "provider_specific"
                | "provider-specific"
        ) || tokenizer.uncertainty_percent > 100
        {
            return Err(DefaultsError::Invalid(
                "ai.tokenizer contient une valeur inconnue ou hors limites".to_owned(),
            ));
        }
        for (name, value) in [
            ("encoding", tokenizer.encoding.as_deref()),
            ("tokenizer_file", tokenizer.tokenizer_file.as_deref()),
            ("revision", tokenizer.revision.as_deref()),
        ] {
            if value.is_some_and(|value| {
                value.trim().is_empty()
                    || value.len() > 4_096
                    || value.chars().any(char::is_control)
            }) {
                return Err(DefaultsError::Invalid(format!("ai.tokenizer.{name} est invalide")));
            }
        }
        if tokenizer.sha256.as_deref().is_some_and(|hash| {
            hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err(DefaultsError::Invalid(
                "ai.tokenizer.sha256 doit contenir 64 caractères hexadécimaux".to_owned(),
            ));
        }
        if tokenizer.backend == "tiktoken"
            && !matches!(
                tokenizer.encoding.as_deref(),
                Some("cl100k_base" | "p50k_base" | "p50k_edit" | "r50k_base" | "o200k_base")
            )
        {
            return Err(DefaultsError::Invalid(
                "ai.tokenizer.encoding doit désigner un encodage tiktoken pris en charge"
                    .to_owned(),
            ));
        }
        if matches!(
            tokenizer.backend.as_str(),
            "hugging_face" | "hugging-face" | "sentence_piece" | "sentencepiece"
        ) && (tokenizer.tokenizer_file.as_deref().is_none_or(str::is_empty)
            || tokenizer.sha256.as_deref().is_none_or(|hash| {
                hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            }))
        {
            return Err(DefaultsError::Invalid(
                "ai.tokenizer exige tokenizer_file et une empreinte SHA-256 valide pour ce backend"
                    .to_owned(),
            ));
        }

        let estimation = &ai.output_estimation;
        if [
            estimation.single_shot_output_percent,
            estimation.map_output_percent,
            estimation.reduce_output_percent,
            estimation.expected_output_percent_of_input,
            estimation.reduce_group_shrink_percent,
        ]
        .into_iter()
        .any(|value| value > 100)
            || estimation.output_escalation_multiplier <= 1
        {
            return Err(DefaultsError::Invalid(
                "ai.output_estimation contient une valeur hors limites".to_owned(),
            ));
        }

        if ai.model_contract.schema_version != 1
            || !matches!(
                ai.model_contract.context_accounting.as_str(),
                "shared_window"
                    | "shared-window"
                    | "separate_input_output"
                    | "separate-input-output"
            )
            || !(1..=100).contains(&ai.model_contract.context_utilization_percent)
            || !(1..=100).contains(&ai.model_contract.output_utilization_percent)
            || ai.model_contract.max_estimation_error_percent > 100
            || ((matches!(tokenizer.backend.as_str(), "provider_estimate" | "provider-estimate")
                || tokenizer.allow_estimator_fallback)
                && tokenizer.uncertainty_percent > ai.model_contract.max_estimation_error_percent)
        {
            return Err(DefaultsError::Invalid(
                "ai.model_contract contient une valeur hors limites ou incompatible avec l'incertitude du tokenizer".to_owned(),
            ));
        }

        let budget = &ai.token_budget;
        let divisors = [
            budget.context_overhead_divisor,
            budget.single_shot_input_context_divisor,
            budget.single_shot_output_capacity_divisor,
            budget.single_shot_output_compression_divisor,
            budget.map_input_context_divisor,
            budget.map_output_capacity_divisor,
            budget.reduce_input_context_divisor,
            budget.reduce_output_capacity_divisor,
            budget.reduce_fan_in_multiplier,
            budget.reduce_fan_in_divisor,
            budget.tokens_per_byte_numerator,
            budget.tokens_per_byte_denominator,
        ];
        if divisors.contains(&0) {
            return Err(DefaultsError::Invalid(
                "ai.token_budget exige des ratios strictement positifs".to_owned(),
            ));
        }

        let retry = &ai.retry;
        if retry.max_attempts == 0
            || retry.base_delay_ms == 0
            || retry.base_delay_ms > retry.max_delay_ms
            || retry.max_retry_after_seconds > 86_400
            || retry.jitter_percent > 50
        {
            return Err(DefaultsError::Invalid(
                "ai.retry contient une valeur hors limites".to_owned(),
            ));
        }
        if !(1..=600).contains(&ai.discovery.local_details_budget_seconds) {
            return Err(DefaultsError::Invalid(
                "ai.discovery.local_details_budget_seconds doit être compris entre 1 et 600"
                    .to_owned(),
            ));
        }
        if !(1..=50).contains(&ai.registry.backups_kept) {
            return Err(DefaultsError::Invalid(
                "ai.registry.backups_kept doit être compris entre 1 et 50".to_owned(),
            ));
        }
        let presets = &ai.ollama.context_window_presets;
        if presets.is_empty()
            || presets.len() > 8
            || presets.first().is_some_and(|first| *first == 0)
            || presets.last().is_some_and(|last| *last > 4_194_304)
            || presets.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(DefaultsError::Invalid(
                "ai.ollama.context_window_presets doit lister de 1 à 8 tailles croissantes, entre 1 et 4 194 304 tokens"
                    .to_owned(),
            ));
        }

        for (name, value) in [
            ("anthropic", &ai.base_urls.anthropic),
            ("gemini", &ai.base_urls.gemini),
            ("openai", &ai.base_urls.openai),
            ("openai_compatible", &ai.base_urls.openai_compatible),
            ("ollama", &ai.base_urls.ollama),
            ("llama_cpp", &ai.base_urls.llama_cpp),
        ] {
            if !(value.starts_with("http://") || value.starts_with("https://"))
                || value.chars().any(char::is_control)
            {
                return Err(DefaultsError::Invalid(format!("ai.base_urls.{name} est invalide")));
            }
        }
        let pages = &ai.provider_pages;
        for (name, page) in
            [("gemini", &pages.gemini), ("anthropic", &pages.anthropic), ("openai", &pages.openai)]
        {
            for (field, value) in [("api_keys", &page.api_keys), ("rate_limits", &page.rate_limits)]
            {
                if !value.starts_with("https://") || value.chars().any(char::is_control) {
                    return Err(DefaultsError::Invalid(format!(
                        "ai.provider_pages.{name}.{field} doit être une URL HTTPS"
                    )));
                }
            }
        }
        Ok(())
    }

    fn validate_llm(&self) -> Result<(), DefaultsError> {
        let llm = &self.llm;
        if !(1..=600).contains(&llm.generation.timeout_seconds)
            || !llm.generation.temperature.is_finite()
            || !(0.0..=2.0).contains(&llm.generation.temperature)
        {
            return Err(DefaultsError::Invalid(
                "llm.generation contient une valeur hors limites".to_owned(),
            ));
        }
        let runtime = &llm.runtime;
        if runtime.max_requests_per_minute.is_some_and(|value| !(1..=10_000).contains(&value))
            || runtime
                .max_tokens_per_minute
                .is_some_and(|value| !(1..=1_000_000_000).contains(&value))
            || !(1..=128).contains(&runtime.max_concurrent_requests)
            || !(1..=3_600).contains(&runtime.cooldown_base_seconds)
            || runtime.cooldown_max_seconds < runtime.cooldown_base_seconds
            || runtime.cooldown_max_seconds > 86_400
        {
            return Err(DefaultsError::Invalid(
                "llm.runtime contient une valeur hors limites".to_owned(),
            ));
        }
        let tokenizer = &llm.tokenizer;
        if !matches!(
            tokenizer.backend.as_str(),
            "provider_estimate"
                | "tiktoken"
                | "hugging_face"
                | "sentence_piece"
                | "provider_reported"
        ) || !matches!(
            tokenizer.counting_scope.as_str(),
            "text_only"
                | "text-only"
                | "chat_messages"
                | "chat-messages"
                | "chat_messages_and_tools"
                | "chat-messages-and-tools"
                | "provider_specific"
                | "provider-specific"
        ) || tokenizer.uncertainty_percent > 100
        {
            return Err(DefaultsError::Invalid(
                "llm.tokenizer contient une valeur inconnue ou hors limites".to_owned(),
            ));
        }
        if llm.model_contract.schema_version != 1
            || !matches!(
                llm.model_contract.context_accounting.as_str(),
                "shared_window"
                    | "shared-window"
                    | "separate_input_output"
                    | "separate-input-output"
            )
            || !(1..=100).contains(&llm.model_contract.context_utilization_percent)
            || !(1..=100).contains(&llm.model_contract.output_utilization_percent)
            || llm.model_contract.max_estimation_error_percent > 100
        {
            return Err(DefaultsError::Invalid(
                "llm.model_contract contient une valeur hors limites".to_owned(),
            ));
        }
        let estimation = &llm.output_estimation;
        if [
            estimation.single_shot_output_percent,
            estimation.map_output_percent,
            estimation.reduce_output_percent,
            estimation.expected_output_percent_of_input,
            estimation.reduce_group_shrink_percent,
        ]
        .into_iter()
        .any(|value| value > 100)
            || estimation.output_escalation_multiplier <= 1
        {
            return Err(DefaultsError::Invalid(
                "llm.output_estimation contient une valeur hors limites".to_owned(),
            ));
        }
        if llm.tokenizer.uncertainty_percent > llm.model_contract.max_estimation_error_percent {
            return Err(DefaultsError::Invalid("llm.tokenizer.uncertainty_percent dépasse llm.model_contract.max_estimation_error_percent".to_owned()));
        }
        let digest = &llm.digest_budget;
        let digest_divisors = [
            digest.context_overhead_divisor,
            digest.single_shot_input_context_divisor,
            digest.single_shot_output_capacity_divisor,
            digest.single_shot_output_compression_divisor,
            digest.map_input_context_divisor,
            digest.map_output_capacity_divisor,
            digest.reduce_input_context_divisor,
            digest.reduce_output_capacity_divisor,
            digest.reduce_fan_in_multiplier,
            digest.reduce_fan_in_divisor,
            digest.tokens_per_byte_numerator,
            digest.tokens_per_byte_denominator,
        ];
        if digest_divisors.contains(&0) {
            return Err(DefaultsError::Invalid(
                "llm.digest_budget exige des ratios strictement positifs".to_owned(),
            ));
        }
        let retry = &llm.retry;
        if !(1..=10).contains(&retry.max_attempts)
            || retry.base_delay_ms == 0
            || retry.base_delay_ms > retry.max_delay_ms
            || retry.max_delay_ms > 60_000
            || retry.max_retry_after_seconds > 3_600
            || retry.jitter_percent > 50
        {
            return Err(DefaultsError::Invalid(
                "llm.retry contient une valeur hors limites".to_owned(),
            ));
        }
        for (name, value) in [
            ("anthropic", &llm.base_urls.anthropic),
            ("gemini", &llm.base_urls.gemini),
            ("openai", &llm.base_urls.openai),
            ("openai_compatible", &llm.base_urls.openai_compatible),
            ("ollama", &llm.base_urls.ollama),
            ("llama_cpp", &llm.base_urls.llama_cpp),
        ] {
            if !(value.starts_with("http://") || value.starts_with("https://"))
                || value.chars().any(char::is_control)
            {
                return Err(DefaultsError::Invalid(format!("llm.base_urls.{name} est invalide")));
            }
        }
        Ok(())
    }

    fn validate_pdf_theme(&self) -> Result<(), DefaultsError> {
        let theme = &self.pdf.theme;
        if theme.name.is_empty()
            || theme.version != 1
            || !matches!(theme.page.size.as_str(), "a4" | "a5" | "letter")
            || !matches!(theme.page.orientation.as_str(), "portrait" | "landscape")
            || !matches!(
                theme.element_defaults.layout.as_str(),
                "auto" | "card" | "formula_block" | "code_block"
            )
            || !(1..=4).contains(&theme.element_defaults.columns)
            || theme.element_defaults.spacing.trim().is_empty()
            || !theme.typography.line_spacing.is_finite()
            || !(1.0..=3.0).contains(&theme.typography.line_spacing)
        {
            return Err(DefaultsError::Invalid(
                "pdf.theme contient une valeur invalide".to_owned(),
            ));
        }
        for (field, color) in [
            ("text", &theme.colors.text),
            ("accent", &theme.colors.accent),
            ("border", &theme.colors.border),
            ("card", &theme.colors.card),
        ] {
            if color.len() != 7
                || !color.starts_with('#')
                || !color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(DefaultsError::Invalid(format!(
                    "pdf.theme.colors.{field} doit être au format #RRGGBB"
                )));
            }
        }
        Ok(())
    }
}
