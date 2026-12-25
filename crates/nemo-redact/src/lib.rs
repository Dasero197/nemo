//! Masquage des secrets et données sensibles avant journalisation ou affichage.
//!
//! Crate primitive sans dépendance : `nemo-core` (journaux, événements applicatifs) et
//! `nemo-ai` (événements et erreurs fournisseur) partagent ainsi une seule règle de
//! masquage, corrigée en un seul endroit. Elle porte aussi la table unique des caractères
//! invisibles : un texte affiché ou comparé ne doit pas cacher de caractère sans rendu, et
//! `nemo-ai`, qui n'a le droit de s'appuyer que sur des primitives précises, la partage ainsi
//! avec `nemo-search`.
#![forbid(unsafe_code)]

mod invisible;

pub use invisible::{is_invisible_format, is_joiner_or_selector, is_without_glyph};

use std::fmt;

const SENSITIVE_KEYS: &[&str] = &[
    "aws_secret_access_key",
    "aws-secret-access-key",
    "aws_access_key_id",
    "aws-access-key-id",
    "proxy-authorization",
    "x-goog-api-key",
    "x-api-key",
    "authorization",
    "session_token",
    "session-token",
    "sessiontoken",
    "refresh_token",
    "refresh-token",
    "refreshtoken",
    "access_token",
    "access-token",
    "accesstoken",
    "client_secret",
    "client-secret",
    "clientsecret",
    "privatekey",
    "private_key",
    "private-key",
    "secret_access_key",
    "secret-access-key",
    "secretaccesskey",
    "secret_key",
    "secret-key",
    "secretkey",
    "api_secret",
    "api-secret",
    "apisecret",
    "auth_token",
    "auth-token",
    "authtoken",
    "api_key",
    "api-key",
    "apikey",
    "credential",
    "credentials",
    "password",
    "passwd",
    "secret",
    "token",
];

/// Valeur d'exemple d'un conseil (`export OPENAI_API_KEY="…"`) : la place où
/// coller le secret, pas un secret ; elle reste lisible.
const PLACEHOLDER: &str = "…";

/// Nombre minimal de caractères pour laisser voir les extrémités d'un secret masqué.
const MIN_CHARS_FOR_VISIBLE_ENDS: usize = 16;

/// Masque une valeur de secret (comme une clé API).
///
/// Les trois premiers et trois derniers caractères ne restent visibles qu'à partir de
/// 16 caractères ; une valeur plus courte est entièrement remplacée par `***`.
pub fn mask_credential(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return "<vide>".to_owned();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let len = chars.len();
    if len < MIN_CHARS_FOR_VISIBLE_ENDS {
        "***".to_owned()
    } else {
        let prefix: String = chars.iter().take(3).collect();
        let suffix: String = chars.iter().skip(len.saturating_sub(3)).collect();
        format!("{prefix}***{suffix}")
    }
}

/// Détecte et masque les secrets dans les en-têtes, les paramètres et les objets JSON.
///
/// Les noms de champs sont reconnus sans tenir compte de la casse, seuls ou en suffixe
/// d'un nom plus long (`OPENAI_API_KEY`, `my-token`, `clientSecret`). Les valeurs entre
/// guillemets, échappés ou non (`{\"api_key\":\"…\"}`), conservent leurs délimiteurs ;
/// les valeurs non citées s'arrêtent à la frontière du champ ou du paramètre suivant.
/// Les formes `Bearer <token>` sont aussi traitées lorsqu'elles apparaissent seules
/// dans un message.
pub fn redact_secrets(input: &str) -> String {
    let assigned = redact_sensitive_assignments(input);
    redact_bearer_tokens(&assigned)
}

fn redact_sensitive_assignments(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut copied_until = 0;
    let mut cursor = 0;

    while let Some((value_start, value_end)) = find_sensitive_assignment(input, cursor) {
        output.push_str(&input[copied_until..value_start]);
        output.push_str(&mask_credential(&input[value_start..value_end]));
        copied_until = value_end;
        cursor = value_end;
    }

    output.push_str(&input[copied_until..]);
    output
}

/// Renvoie la prochaine valeur non vide affectée à un nom sensible.
fn find_sensitive_assignment(input: &str, from: usize) -> Option<(usize, usize)> {
    let mut cursor = from;

    while let Some(character) = input.get(cursor..).and_then(|rest| rest.chars().next()) {
        if !is_key_part(character) {
            cursor += character.len_utf8();
            continue;
        }
        let name_start = cursor;
        let name_end = key_run_end(input, name_start);
        cursor = name_end;
        if !is_sensitive_name(&input[name_start..name_end]) {
            continue;
        }
        if let Some((value_start, value_end)) = assignment_value(input, name_end)
            && value_start < value_end
            && &input[value_start..value_end] != PLACEHOLDER
        {
            return Some((value_start, value_end));
        }
    }

    None
}

fn key_run_end(input: &str, from: usize) -> usize {
    input[from..]
        .char_indices()
        .find(|(_, character)| !is_key_part(*character))
        .map_or(input.len(), |(offset, _)| from + offset)
}

/// Un nom est sensible s'il vaut une clé connue ou s'il s'y termine après un séparateur
/// (`_`, `-`) ou une frontière camelCase.
fn is_sensitive_name(name: &str) -> bool {
    SENSITIVE_KEYS.iter().any(|key| {
        let Some(split) = name.len().checked_sub(key.len()) else {
            return false;
        };
        let (Some(head), Some(suffix)) = (name.get(..split), name.get(split..)) else {
            return false;
        };
        if !suffix.eq_ignore_ascii_case(key) {
            return false;
        }
        match (head.chars().next_back(), suffix.chars().next()) {
            (None, _) | (Some('_' | '-'), _) => true,
            (Some(previous), Some(first)) => {
                (previous.is_ascii_lowercase() || previous.is_ascii_digit())
                    && first.is_ascii_uppercase()
            }
            (Some(_), None) => false,
        }
    })
}

/// Lit le séparateur et la valeur qui suivent un nom, guillemets échappés compris.
fn assignment_value(input: &str, name_end: usize) -> Option<(usize, usize)> {
    let mut separator = name_end;
    skip_opening_quote(input, &mut separator);
    skip_whitespace(input, &mut separator);
    let separator_char = input[separator..].chars().next()?;
    if !matches!(separator_char, ':' | '=') {
        return None;
    }

    let mut value_start = separator + separator_char.len_utf8();
    skip_whitespace(input, &mut value_start);
    let (start, end, quoted) = value_span(input, value_start)?;
    if quoted {
        return Some((start, end));
    }

    let scheme = &input[start..end];
    if scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic") {
        let mut credential_start = end;
        skip_whitespace(input, &mut credential_start);
        if credential_start > end
            && let Some((credential, credential_end, _)) = value_span(input, credential_start)
            && credential < credential_end
        {
            return Some((credential, credential_end));
        }
    }
    Some((start, end))
}

/// Passe un guillemet ouvrant, éventuellement échappé par `\`.
fn skip_opening_quote(input: &str, cursor: &mut usize) {
    let mut characters = input[*cursor..].chars();
    match (characters.next(), characters.next()) {
        (Some('\\'), Some(quote @ ('"' | '\''))) => *cursor += 1 + quote.len_utf8(),
        (Some(quote @ ('"' | '\'')), _) => *cursor += quote.len_utf8(),
        _ => {}
    }
}

/// Délimite le contenu d'une valeur : `(début, fin, entre_guillemets)`.
fn value_span(input: &str, at: usize) -> Option<(usize, usize, bool)> {
    let mut characters = input.get(at..)?.chars();
    match (characters.next()?, characters.next()) {
        ('\\', Some(quote @ ('"' | '\''))) => {
            let start = at + 1 + quote.len_utf8();
            let closing = format!("\\{quote}");
            let end = input[start..].find(&closing).map_or(input.len(), |offset| start + offset);
            Some((start, end, true))
        }
        (quote @ ('"' | '\''), _) => {
            let start = at + quote.len_utf8();
            let end = find_closing_quote(input, start, quote).unwrap_or(input.len());
            Some((start, end, true))
        }
        _ => Some((at, find_unquoted_value_end(input, at), false)),
    }
}

fn redact_bearer_tokens(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut copied_until = 0;
    let mut cursor = 0;
    const BEARER: &str = "Bearer";

    while cursor < input.len() {
        let previous_is_key_part = input[..cursor].chars().next_back().is_some_and(is_key_part);
        let candidate = input.get(cursor..cursor + BEARER.len());
        let matches_bearer = candidate.is_some_and(|value| value.eq_ignore_ascii_case(BEARER));

        if !previous_is_key_part && matches_bearer {
            let keyword_end = cursor + BEARER.len();
            let mut value_start = keyword_end;
            if input[keyword_end..].chars().next().is_some_and(char::is_whitespace) {
                skip_whitespace(input, &mut value_start);
                if value_start < input.len() {
                    let first_value_char = match input[value_start..].chars().next() {
                        Some(character) => character,
                        None => {
                            cursor = next_char_boundary(input, cursor);
                            continue;
                        }
                    };
                    let (content_start, value_end) = if matches!(first_value_char, '"' | '\'') {
                        let quote = first_value_char;
                        value_start += quote.len_utf8();
                        (
                            value_start,
                            find_closing_quote(input, value_start, quote).unwrap_or(input.len()),
                        )
                    } else {
                        (value_start, find_unquoted_value_end(input, value_start))
                    };

                    if content_start < value_end
                        && !is_already_masked(&input[content_start..value_end])
                    {
                        output.push_str(&input[copied_until..content_start]);
                        output.push_str(&mask_credential(&input[content_start..value_end]));
                        copied_until = value_end;
                        cursor = value_end;
                        continue;
                    }
                }
            }
        }

        cursor = next_char_boundary(input, cursor);
    }

    output.push_str(&input[copied_until..]);
    output
}

/// Vrai pour une valeur produite par `mask_credential`, que le second passage ne retouche pas.
fn is_already_masked(value: &str) -> bool {
    value == "<vide>"
        || value.split_once("***").is_some_and(|(prefix, suffix)| {
            prefix.chars().count() <= 3 && suffix.chars().count() <= 3
        })
}

fn is_key_part(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
}

fn skip_whitespace(input: &str, cursor: &mut usize) {
    while let Some(character) = input[*cursor..].chars().next() {
        if !character.is_whitespace() {
            break;
        }
        *cursor += character.len_utf8();
    }
}

fn next_char_boundary(input: &str, cursor: usize) -> usize {
    input[cursor..].chars().next().map_or(input.len(), |character| cursor + character.len_utf8())
}

fn find_closing_quote(input: &str, from: usize, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (offset, character) in input[from..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match character {
            '\\' => escaped = true,
            character if character == quote => return Some(from + offset),
            _ => {}
        }
    }
    None
}

fn find_unquoted_value_end(input: &str, from: usize) -> usize {
    input[from..]
        .char_indices()
        .find(|(_, character)| {
            character.is_whitespace()
                || matches!(character, ',' | ';' | '}' | ']' | ')' | '&' | '"' | '\'')
        })
        .map_or(input.len(), |(offset, _)| from + offset)
}

/// Enveloppe protégeant une valeur contre l'affichage accidentel via `Debug` ou `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Redacted<T>(pub T);

impl<T: AsRef<str>> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", mask_credential(self.0.as_ref()))
    }
}

impl<T: AsRef<str>> fmt::Display for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", mask_credential(self.0.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_short_and_long_secrets() {
        assert_eq!(mask_credential(""), "<vide>");
        assert_eq!(mask_credential("abc"), "***");
        assert_eq!(mask_credential("123456"), "***");
        assert_eq!(mask_credential("sk-1234567890abcdef"), "sk-***def");
    }

    #[test]
    fn redact_bearer_and_headers_in_text() {
        let log =
            "Requête vers https://api.openai.com avec Bearer sk-proj-1234567890abcdef123 terminé";
        let redacted = redact_secrets(log);
        assert!(!redacted.contains("sk-proj-1234567890abcdef123"));
        assert!(redacted.contains("Bearer sk-***123"));

        let log_header = "En-tête envoyé : x-api-key: secret_anthropic_key_987654321 pour test";
        let redacted_header = redact_secrets(log_header);
        assert!(!redacted_header.contains("secret_anthropic_key_987654321"));
        assert!(redacted_header.contains("sec***321"));
    }

    #[test]
    fn redact_assignment_and_json_secret_fields_case_insensitively() {
        let cases = [
            ("api_key=api_key_secret_value_123", "api_key_secret_value_123"),
            ("apikey : api_key_secret_value_123", "api_key_secret_value_123"),
            ("API-KEY=api_key_secret_value_123", "api_key_secret_value_123"),
            ("password = 'password_secret_value_123'", "password_secret_value_123"),
            ("{\"password\":\"password_secret_value_123\"}", "password_secret_value_123"),
            ("{\"API-KEY\" : \"quoted_json_secret_value_123\"}", "quoted_json_secret_value_123"),
            ("{\"client_secret\": \"client_secret_value_123\"}", "client_secret_value_123"),
            ("{\"api_secret\": \"api_secret_value_123\"}", "api_secret_value_123"),
            ("clientSecret=camel_secret_value_123", "camel_secret_value_123"),
            ("sessionToken=session_token_secret_123", "session_token_secret_123"),
            ("privateKey=private_key_secret_value_123", "private_key_secret_value_123"),
            ("secretKey=secret_key_secret_value_123", "secret_key_secret_value_123"),
            ("authToken=auth_token_secret_value_123", "auth_token_secret_value_123"),
            ("AWS_SECRET_ACCESS_KEY=aws_secret_value_123", "aws_secret_value_123"),
            ("token=Bearer bearer_assignment_secret_123", "bearer_assignment_secret_123"),
            (
                "access_token=access_token_secret_value_123&scope=read",
                "access_token_secret_value_123",
            ),
            ("x-goog-api-key : google_secret_value_123", "google_secret_value_123"),
            ("X-API-Key: api_header_secret_123", "api_header_secret_123"),
            (
                "Authorization: Basic authorization_secret_value_123",
                "authorization_secret_value_123",
            ),
            (
                "Authorization: Bearer authorization_bearer_secret_123",
                "authorization_bearer_secret_123",
            ),
            (
                "Authorization: Basic \"basic_authorization_secret_123\"",
                "basic_authorization_secret_123",
            ),
            ("Proxy-Authorization: Bearer proxy_secret_value_123", "proxy_secret_value_123"),
        ];

        for (sample, secret) in cases {
            let redacted = redact_secrets(sample);
            assert!(!redacted.contains(secret), "{sample}: {redacted}");
        }

        let bearer = redact_secrets("Authorization: Bearer authorization_secret_value_123");
        assert!(bearer.starts_with("Authorization: Bearer "));
        assert!(!bearer.contains("authorization_secret_value_123"));
        assert!(bearer.contains("aut***123"));
    }

    #[test]
    fn redact_secrets_without_corrupting_unicode_or_neighboring_field_names() {
        let sample =
            "étiquette password=秘密のパスワード password_hint=ordinary passwordless=public";
        let redacted = redact_secrets(sample);
        assert!(!redacted.contains("秘密のパスワード"));
        assert!(redacted.contains("password_hint=ordinary"));
        assert!(redacted.contains("passwordless=public"));
        assert!(redacted.starts_with("étiquette password="));
    }

    #[test]
    fn redact_prefixed_names_escaped_json_and_short_secrets() {
        let cases = [
            ("invalid OPENAI_API_KEY=sk-proj-prefixed-value-123", "sk-proj-prefixed-value-123"),
            ("GEMINI_API_KEY: gemini-prefixed-value-123", "gemini-prefixed-value-123"),
            ("openai_api_key=\"quoted-prefixed-value-123\"", "quoted-prefixed-value-123"),
            ("my-token=dash-prefixed-value-123", "dash-prefixed-value-123"),
            ("openaiApiKey=camel-prefixed-value-123", "camel-prefixed-value-123"),
            (r#"{\"api_key\":\"escaped-json-value-123\"}"#, "escaped-json-value-123"),
            (r#"{\"password\" : \"escaped-spaced-value-123\"}"#, "escaped-spaced-value-123"),
            ("password=hunter2", "hunter2"),
        ];

        for (sample, secret) in cases {
            let redacted = redact_secrets(sample);
            assert!(!redacted.contains(secret), "{sample}: {redacted}");
        }

        let escaped = redact_secrets(r#"{\"api_key\":\"escaped-json-value-123\",\"n\":1}"#);
        assert_eq!(escaped, r#"{\"api_key\":\"esc***123\",\"n\":1}"#);
        assert_eq!(mask_credential("hunter2"), "***");
        assert_eq!(mask_credential("fifteen-chars-1"), "***");
        assert_eq!(mask_credential("sixteen-chars-12"), "six***-12");
        assert_eq!(redact_secrets("passwordless=public"), "passwordless=public");
        assert_eq!(redact_secrets("password_hint=ordinary"), "password_hint=ordinary");
    }

    #[test]
    fn redact_escaped_json_strings_and_multiple_secrets() {
        let sample = r#"{"api_key":"first-secret-value-123","password":"second-\"quoted\"-secret-value-456"}"#;
        let redacted = redact_secrets(sample);
        assert!(!redacted.contains("first-secret-value-123"));
        assert!(!redacted.contains("second-secret-value-456"));
        assert!(redacted.contains("\"api_key\":\"fir***123\""));
        assert!(redacted.contains("\"password\":\"sec***456\""));
    }

    #[test]
    fn a_placeholder_value_stays_readable_and_a_real_one_is_masked() {
        for advice in [
            r#"définis-la (`export OPENAI_API_KEY="…"`)"#,
            r#"définis-la (`$env:OPENAI_API_KEY = "…"`)"#,
            r#"définis-la (`set "OPENAI_API_KEY=…"`)"#,
        ] {
            assert_eq!(redact_secrets(advice), advice);
        }
        assert_eq!(redact_secrets("OPENAI_API_KEY=…x"), "OPENAI_API_KEY=***");
        assert_eq!(
            redact_secrets(r#"export OPENAI_API_KEY="sk…""#),
            r#"export OPENAI_API_KEY="***""#
        );
    }

    #[test]
    fn redacted_wrapper_protects_debug_and_display() {
        let secret = Redacted("super_secret_token_123456");
        assert_eq!(format!("{secret}"), "sup***456");
        assert_eq!(format!("{secret:?}"), "sup***456");
    }
}
