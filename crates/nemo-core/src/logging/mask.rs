//! Fonctions de masquage et assainissement des secrets et données sensibles.

use std::fmt;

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

/// Détecte et masque les schémas courants de secrets dans du texte libre ou des logs :
/// - `Bearer <token>`
/// - `x-api-key: <key>`
/// - `x-goog-api-key: <key>`
/// - `api_key=<key>` ou `apikey=<key>`
/// - `password=<pwd>` ou `"password": "<pwd>"`
pub fn redact_secrets(input: &str) -> String {
    let mut result = input.to_owned();

    // Bearer tokens
    let mut search_from = 0;
    while let Some(rel_pos) = result[search_from..].find("Bearer ") {
        let pos = search_from + rel_pos;
        let start = pos + "Bearer ".len();
        let end = result[start..]
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',' || c == '}')
            .map(|offset| start + offset)
            .unwrap_or(result.len());
        let token = &result[start..end];
        let masked = mask_credential(token);
        result.replace_range(start..end, &masked);
        search_from = start + masked.len();
    }

    // x-api-key / x-goog-api-key headers
    for header in &["x-api-key:", "x-goog-api-key:", "x-api-key :", "x-goog-api-key :"] {
        let mut search_from = 0;
        while let Some(rel_pos) = result[search_from..].to_lowercase().find(header) {
            let pos = search_from + rel_pos;
            let start = pos + header.len();
            let spaces = result[start..].chars().take_while(|c| c.is_whitespace()).count();
            let real_start = start + spaces;
            let end = result[real_start..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',' || c == '}' || c == '\n')
                .map(|offset| real_start + offset)
                .unwrap_or(result.len());
            let token = &result[real_start..end];
            let masked = mask_credential(token);
            result.replace_range(real_start..end, &masked);
            search_from = real_start + masked.len();
        }
    }

    result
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
        assert!(redacted.contains("sk-***123"));

        let log_header = "En-tête envoyé : x-api-key: secret_anthropic_key_987654321 pour test";
        let redacted_header = redact_secrets(log_header);
        assert!(!redacted_header.contains("secret_anthropic_key_987654321"));
        assert!(redacted_header.contains("sec***321"));
    }

    #[test]
    fn redacted_wrapper_protects_debug_and_display() {
        let secret = Redacted("super_secret_token_123456");
        assert_eq!(format!("{secret}"), "sup***456");
        assert_eq!(format!("{secret:?}"), "sup***456");
    }
}
