//! Validation des URL de base des fournisseurs.
use super::*;

/// Schéma et hôte d'une adresse dont la structure est valide.
struct Endpoint<'a> {
    scheme: &'a str,
    host: &'a str,
}

/// Vérifie la structure d'une adresse (hôte, port, caractères interdits) sans
/// juger son schéma.
fn parse_endpoint(value: &str) -> Result<Endpoint<'_>, ProviderConfigError> {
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
    if let Some(port) = port
        && (port.is_empty() || port.parse::<u16>().ok().is_none_or(|value| value == 0))
    {
        return Err(ProviderConfigError::Invalid("port de base_url invalide".to_owned()));
    }
    Ok(Endpoint { scheme, host })
}

/// L'hôte est la machine elle-même.
fn is_loopback_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1" || host == "::1"
}

/// Vérifie l'adresse d'un serveur : structure, schéma et, pour HTTP, la
/// permission de ne pas chiffrer. HTTP n'est accepté sans permission que pour
/// la machine elle-même.
pub fn validate_base_url(
    value: &str,
    allow_insecure_http: bool,
) -> Result<(), ProviderConfigError> {
    let Endpoint { scheme, host } = parse_endpoint(value)?;
    if scheme == "https" {
        return Ok(());
    }
    if scheme == "http" && (is_loopback_host(host) || allow_insecure_http) {
        return Ok(());
    }
    Err(ProviderConfigError::InsecureHttp)
}

/// À quel point l'adresse d'un serveur protège la clé et les textes envoyés.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseUrlSecurity {
    /// Connexion chiffrée.
    Https,
    /// HTTP vers la machine elle-même : rien ne quitte l'ordinateur.
    Loopback,
    /// HTTP en clair vers une machine du réseau local (réseau privé, adresse
    /// locale au lien, nom `.local`, `.lan`, `.home.arpa` ou sans point).
    PrivateNetworkHttp,
    /// HTTP en clair vers un serveur qui peut être n'importe où sur Internet.
    PublicHttp,
}

/// Classe l'adresse d'un serveur. À appeler sur une adresse que
/// [`validate_base_url`] accepte avec `allow_insecure_http` ; une adresse qui
/// n'a pas la forme attendue est classée `PublicHttp`, jamais comme sûre.
#[must_use]
pub fn base_url_security(value: &str) -> BaseUrlSecurity {
    let Ok(Endpoint { scheme, host }) = parse_endpoint(value) else {
        return BaseUrlSecurity::PublicHttp;
    };
    if scheme == "https" {
        return BaseUrlSecurity::Https;
    }
    if is_loopback_host(host) {
        return BaseUrlSecurity::Loopback;
    }
    if is_private_host(host) {
        BaseUrlSecurity::PrivateNetworkHttp
    } else {
        BaseUrlSecurity::PublicHttp
    }
}

fn is_private_host(host: &str) -> bool {
    if let Ok(address) = host.parse::<std::net::Ipv4Addr>() {
        let [first, second, ..] = address.octets();
        return address.is_private()
            || address.is_loopback()
            || address.is_link_local()
            || (first == 100 && (64..=127).contains(&second));
    }
    if let Ok(address) = host.parse::<std::net::Ipv6Addr>() {
        let first = address.segments()[0];
        return address.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80;
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    // Un seul nom sans point est local, sauf s'il s'écrit comme un nombre : les
    // clients résolvent `134744072` ou `0x08080808` en une adresse IPv4 publique.
    let numeric = name.starts_with("0x") || name.bytes().all(|byte| byte.is_ascii_digit());
    (!name.contains('.') && !numeric)
        || name.ends_with(".local")
        || name.ends_with(".lan")
        || name.ends_with(".home.arpa")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_classified_by_how_far_the_traffic_travels() {
        use BaseUrlSecurity::{Https, Loopback, PrivateNetworkHttp, PublicHttp};
        let table = [
            ("https://api.openai.com/v1", Https),
            ("https://192.168.1.5", Https),
            ("http://localhost:11434", Loopback),
            ("http://api.localhost", Loopback),
            ("http://127.0.0.1:8080", Loopback),
            ("http://[::1]:8080", Loopback),
            ("http://127.0.0.2:8080", PrivateNetworkHttp),
            ("http://192.168.1.5:8080/v1", PrivateNetworkHttp),
            ("http://10.0.0.7", PrivateNetworkHttp),
            ("http://172.16.0.1", PrivateNetworkHttp),
            ("http://172.31.255.1", PrivateNetworkHttp),
            ("http://100.64.0.1", PrivateNetworkHttp),
            ("http://100.127.255.1", PrivateNetworkHttp),
            ("http://169.254.10.10", PrivateNetworkHttp),
            ("http://[fd00::1]:8080", PrivateNetworkHttp),
            ("http://[fe80::1]:8080", PrivateNetworkHttp),
            ("http://printer.local:631", PrivateNetworkHttp),
            ("http://nas:8080", PrivateNetworkHttp),
            ("http://serveur.lan", PrivateNetworkHttp),
            ("http://box.home.arpa", PrivateNetworkHttp),
            ("http://NAS.LOCAL", PrivateNetworkHttp),
            ("http://8.8.8.8", PublicHttp),
            ("http://134744072", PublicHttp),
            ("http://0x08080808", PublicHttp),
            ("http://example.com/v1", PublicHttp),
            ("http://172.32.0.1", PublicHttp),
            ("http://172.15.0.1", PublicHttp),
            ("http://100.128.0.1", PublicHttp),
            ("http://100.63.0.1", PublicHttp),
            ("http://[2001:db8::1]", PublicHttp),
            ("http://evil.local.example.com", PublicHttp),
            ("not an address", PublicHttp),
            ("", PublicHttp),
        ];
        for (address, expected) in table {
            assert_eq!(base_url_security(address), expected, "{address}");
        }
    }

    #[test]
    fn http_is_accepted_without_permission_only_for_the_machine_itself() {
        assert!(validate_base_url("http://localhost:11434", false).is_ok());
        assert!(matches!(
            validate_base_url("http://192.168.1.5:8080", false),
            Err(ProviderConfigError::InsecureHttp)
        ));
        // Aucune commande ni option de l'interface dans le message de la bibliothèque.
        let message = ProviderConfigError::InsecureHttp.to_string();
        assert!(!message.contains("--") && !message.contains("nemo "), "{message}");
        assert!(validate_base_url("http://192.168.1.5:8080", true).is_ok());
        assert!(validate_base_url("ftp://192.168.1.5", true).is_err());
    }
}
