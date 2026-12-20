//! Validation des URL de base des fournisseurs.
use super::*;

pub(in crate::providers) fn validate_base_url(
    value: &str,
    allow_insecure_http: bool,
) -> Result<(), ProviderConfigError> {
    if value.is_empty() || value.len() > 2_048 || value.chars().any(char::is_whitespace) {
        return Err(ProviderConfigError::Invalid("base_url vide ou invalide".to_owned()));
    }
    if value.contains('#') || value.contains('?') || value.contains('@') {
        return Err(ProviderConfigError::Invalid(
            "base_url ne doit contenir ni fragment, ni query string, ni identifiants intégrés"
                .to_owned(),
        ));
    }
    let Some((scheme, remainder)) = value.split_once("://") else {
        return Err(ProviderConfigError::Invalid(
            "base_url doit commencer par https:// (ou http:// pour localhost)".to_owned(),
        ));
    };
    let authority = remainder.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.starts_with(':') || authority.ends_with(':') {
        return Err(ProviderConfigError::Invalid("hôte ou port de base_url invalide".to_owned()));
    }
    let (host, port) = if authority.starts_with('[') {
        let (bracketed_host, suffix) = authority.split_once(']').ok_or_else(|| {
            ProviderConfigError::Invalid("adresse IPv6 de base_url invalide".to_owned())
        })?;
        let port = if suffix.is_empty() {
            None
        } else if let Some(value) = suffix.strip_prefix(':') {
            Some(value)
        } else {
            return Err(ProviderConfigError::Invalid(
                "suffixe d'hôte de base_url invalide".to_owned(),
            ));
        };
        (bracketed_host.trim_start_matches('['), port)
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return Err(ProviderConfigError::Invalid(
                "les adresses IPv6 doivent être entourées de crochets".to_owned(),
            ));
        }
        (host, Some(port))
    } else {
        (authority, None)
    };
    if host.is_empty() {
        return Err(ProviderConfigError::Invalid("hôte de base_url vide".to_owned()));
    }
    if host.contains(':') {
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(ProviderConfigError::Invalid(
                "adresse IPv6 de base_url invalide".to_owned(),
            ));
        }
    } else if !host.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
    {
        return Err(ProviderConfigError::Invalid("nom d'hôte de base_url invalide".to_owned()));
    }
    if let Some(port) = port {
        if port.is_empty() || port.parse::<u16>().ok().is_none_or(|value| value == 0) {
            return Err(ProviderConfigError::Invalid("port de base_url invalide".to_owned()));
        }
    }
    if scheme == "https" {
        return Ok(());
    }
    let normalized_host = host.to_ascii_lowercase();
    let loopback = normalized_host == "localhost"
        || normalized_host.ends_with(".localhost")
        || normalized_host == "127.0.0.1"
        || normalized_host == "::1";
    if scheme == "http" && (loopback || allow_insecure_http) {
        return Ok(());
    }
    Err(ProviderConfigError::Invalid(
        "les endpoints distants doivent utiliser HTTPS ; pour autoriser explicitement HTTP sur un endpoint de confiance, ajoute --allow-insecure-http (trafic non chiffré)".to_owned(),
    ))
}
