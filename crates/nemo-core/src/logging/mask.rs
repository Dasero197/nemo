//! Fonctions de masquage et assainissement des secrets et données sensibles.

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

/// Masque une valeur de secret (comme une clé API) en ne gardant visibles que les premiers et derniers caractères si possible.
pub fn mask_credential(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return "<vide>".to_owned();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let len = chars.len();
    if len <= 6 {
        "***".to_owned()
    } else {
        let prefix: String = chars.iter().take(3).collect();
        let suffix: String = chars.iter().skip(len.saturating_sub(3)).collect();
        format!("{prefix}***{suffix}")
    }
}

/// Détecte et masque les secrets dans les en-têtes, les paramètres et les objets JSON.
///
/// Les noms de champs sont reconnus sans tenir compte de la casse. Les valeurs entre
/// guillemets conservent leurs délimiteurs ; les valeurs non citées s'arrêtent à la
/// frontière du champ ou du paramètre suivant. Les formes `Bearer <token>` sont aussi
/// traitées lorsqu'elles apparaissent seules dans un message.
pub fn redact_secrets(input: &str) -> String {
    let assigned = redact_sensitive_assignments(input);
    redact_bearer_tokens(&assigned)
}

fn redact_sensitive_assignments(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut copied_until = 0;
    let mut cursor = 0;

    while let Some((key_start, value_start, value_end)) =
        find_sensitive_assignment(input, cursor)
    {
        if value_start == value_end {
            cursor = next_char_boundary(input, key_start);
            continue;
        }

        output.push_str(&input[copied_until..value_start]);
        output.push_str(&mask_credential(&input[value_start..value_end]));
        copied_until = value_end;
        cursor = value_end;
    }

    output.push_str(&input[copied_until..]);
    output
}

fn find_sensitive_assignment(input: &str, from: usize) -> Option<(usize, usize, usize)> {
    let mut cursor = from;

    while cursor < input.len() {
        let previous_is_key_part = input[..cursor]
            .chars()
            .next_back()
            .is_some_and(is_key_part);

        if !previous_is_key_part {
            for key in SENSITIVE_KEYS {
                let Some(candidate) = input.get(cursor..cursor + key.len()) else {
                    continue;
                };
                if !candidate.eq_ignore_ascii_case(key) {
                    continue;
                }

                let key_end = cursor + key.len();
                if input[key_end..].chars().next().is_some_and(is_key_part) {
                    continue;
                }

                let mut separator = key_end;
                if let Some(quote @ ('"' | '\'')) = input[separator..].chars().next() {
                    separator += quote.len_utf8();
                }
                skip_whitespace(input, &mut separator);
                let Some(separator_char) = input[separator..].chars().next() else {
                    continue;
                };
                if !matches!(separator_char, ':' | '=') {
                    continue;
                }

                let mut value_start = separator + separator_char.len_utf8();
                skip_whitespace(input, &mut value_start);
                if value_start >= input.len() {
                    continue;
                }

                let first_value_char = input[value_start..].chars().next()?;
                let value_end = if matches!(first_value_char, '"' | '\'') {
                    let quote = first_value_char;
                    value_start += quote.len_utf8();
                    find_closing_quote(input, value_start, quote).unwrap_or(input.len())
                } else if matches!(*key, "authorization" | "proxy-authorization") {
                    let scheme_end = find_unquoted_value_end(input, value_start);
                    let scheme = &input[value_start..scheme_end];
                    if scheme.eq_ignore_ascii_case("bearer")
                        || scheme.eq_ignore_ascii_case("basic")
                    {
                        let mut credential_start = scheme_end;
                        skip_whitespace(input, &mut credential_start);
                        if credential_start < input.len() {
                            if let Some(quote @ ('"' | '\'')) =
                                input[credential_start..].chars().next()
                            {
                                value_start = credential_start + quote.len_utf8();
                                find_closing_quote(input, value_start, quote)
                                    .unwrap_or(input.len())
                            } else {
                                value_start = credential_start;
                                find_unquoted_value_end(input, credential_start)
                            }
                        } else {
                            scheme_end
                        }
                    } else {
                        scheme_end
                    }
                } else {
                    let scheme_end = find_unquoted_value_end(input, value_start);
                    let scheme = &input[value_start..scheme_end];
                    if scheme.eq_ignore_ascii_case("bearer")
                        || scheme.eq_ignore_ascii_case("basic")
                    {
                        let mut credential_start = scheme_end;
                        skip_whitespace(input, &mut credential_start);
                        if credential_start < input.len() {
                            value_start = credential_start;
                            find_unquoted_value_end(input, credential_start)
                        } else {
                            scheme_end
                        }
                    } else {
                        scheme_end
                    }
                };

                return Some((cursor, value_start, value_end));
            }
        }

        cursor = next_char_boundary(input, cursor);
    }

    None
}

fn redact_bearer_tokens(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut copied_until = 0;
    let mut cursor = 0;
    const BEARER: &str = "Bearer";

    while cursor < input.len() {
        let previous_is_key_part = input[..cursor]
            .chars()
            .next_back()
            .is_some_and(is_key_part);
        let candidate = input.get(cursor..cursor + BEARER.len());
        let matches_bearer = candidate
            .is_some_and(|value| value.eq_ignore_ascii_case(BEARER));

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

                    if content_start < value_end {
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
    input[cursor..]
        .chars()
        .next()
        .map_or(input.len(), |character| cursor + character.len_utf8())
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
        let log = "Requête vers https://api.openai.com avec Bearer sk-proj-1234567890abcdef123 terminé";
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
            (
                "{\"password\":\"password_secret_value_123\"}",
                "password_secret_value_123",
            ),
            (
                "{\"API-KEY\" : \"quoted_json_secret_value_123\"}",
                "quoted_json_secret_value_123",
            ),
            (
                "{\"client_secret\": \"client_secret_value_123\"}",
                "client_secret_value_123",
            ),
            (
                "{\"api_secret\": \"api_secret_value_123\"}",
                "api_secret_value_123",
            ),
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
            (
                "Proxy-Authorization: Bearer proxy_secret_value_123",
                "proxy_secret_value_123",
            ),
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
        let sample = "étiquette password=秘密のパスワード not_password=ordinary passwordless=public";
        let redacted = redact_secrets(sample);
        assert!(!redacted.contains("秘密のパスワード"));
        assert!(redacted.contains("not_password=ordinary"));
        assert!(redacted.contains("passwordless=public"));
        assert!(redacted.starts_with("étiquette password="));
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
    fn redacted_wrapper_protects_debug_and_display() {
        let secret = Redacted("super_secret_token_123456");
        assert_eq!(format!("{secret}"), "sup***456");
        assert_eq!(format!("{secret:?}"), "sup***456");
    }
}
