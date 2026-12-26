//! Limites de quota, de concurrence et de cooldown déclarées par un profil.
use super::*;

/// Plus grande valeur qu'un entier TOML peut porter.
const MAX_RUNTIME_LIMIT: u64 = i64::MAX as u64;

/// Limites d'exécution non secrètes appliquées par le gestionnaire runtime.
///
/// Les quotas RPM/TPM restent optionnels : Nemo ne déduit jamais les limites
/// commerciales d'un fournisseur. La concurrence est bornée à une requête par
/// défaut afin de préserver les profils existants sans présumer de leur quota.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderRuntimeConfig {
    /// Nombre maximal de requêtes admises sur une fenêtre glissante de 60 secondes.
    pub max_requests_per_minute: Option<u32>,
    /// Budget maximal de tokens estimés/confirmés sur une fenêtre glissante de 60 secondes.
    pub max_tokens_per_minute: Option<u64>,
    /// Nombre maximal d'appels simultanés pour ce profil.
    pub max_concurrent_requests: u32,
    /// Cooldown de base après un échec admissible définitif.
    pub cooldown_base_seconds: u64,
    /// Plafond du cooldown exponentiel local.
    pub cooldown_max_seconds: u64,
    /// Requêtes admises par jour, si le compte en impose (voir `daily_reset_timezone`).
    pub max_requests_per_day: Option<u32>,
    /// Tokens admis par jour, si le compte en impose (voir `daily_reset_timezone`).
    pub max_tokens_per_day: Option<u64>,
    /// Fuseau IANA dans lequel le fournisseur remet ses quotas journaliers à zéro
    /// (par exemple `America/Los_Angeles`, `Europe/Paris`, `UTC`). Avec ce fuseau,
    /// la journée de quota commence à `daily_reset_time` dans ce fuseau. Sans
    /// fuseau, la journée est une fenêtre glissante de 24 heures : plus prudente,
    /// mais en retard sur la remise à zéro réelle.
    pub daily_reset_timezone: Option<String>,
    /// Heure locale (`HH:MM`, dans `daily_reset_timezone`) de la remise à zéro
    /// des quotas journaliers. `None` : minuit. Exige `daily_reset_timezone`.
    pub daily_reset_time: Option<String>,
    /// Attente maximale acceptée sur une limite locale avant d'abandonner la route
    /// (la chaîne fallback essaie alors la suivante). `None` : attente illimitée.
    pub max_quota_wait_seconds: Option<u64>,
    /// Groupe de quotas partagé : les profils d'un même compte fournisseur
    /// déclarent le même groupe et partagent leurs compteurs. Par défaut, le
    /// groupe est l'identifiant du profil.
    pub quota_group: Option<String>,
}

impl Default for ProviderRuntimeConfig {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().ai.runtime;
        Self {
            max_requests_per_minute: defaults.max_requests_per_minute,
            max_tokens_per_minute: defaults.max_tokens_per_minute,
            max_concurrent_requests: defaults.max_concurrent_requests,
            cooldown_base_seconds: defaults.cooldown_base_seconds,
            cooldown_max_seconds: defaults.cooldown_max_seconds,
            max_requests_per_day: defaults.max_requests_per_day,
            max_tokens_per_day: defaults.max_tokens_per_day,
            daily_reset_timezone: None,
            daily_reset_time: None,
            max_quota_wait_seconds: defaults.max_quota_wait_seconds,
            quota_group: None,
        }
    }
}

impl ProviderRuntimeConfig {
    /// Clé des compteurs partagés : le groupe déclaré ou, à défaut, le profil.
    #[must_use]
    pub fn quota_key<'a>(&'a self, profile_id: &'a str) -> &'a str {
        self.quota_group.as_deref().unwrap_or(profile_id)
    }

    /// Remise à zéro calendaire des quotas journaliers : fuseau et heure locale.
    /// `None` sans fuseau (ou réglage illisible) : fenêtre glissante de 24 heures.
    #[must_use]
    pub fn daily_reset(&self) -> Option<(chrono_tz::Tz, chrono::NaiveTime)> {
        let zone = self.daily_reset_timezone.as_deref()?.parse::<chrono_tz::Tz>().ok()?;
        let time = match self.daily_reset_time.as_deref() {
            Some(time) => chrono::NaiveTime::parse_from_str(time, "%H:%M").ok()?,
            None => chrono::NaiveTime::MIN,
        };
        Some((zone, time))
    }

    /// Valide les limites sans supposer les quotas réels du fournisseur.
    pub fn validate(&self) -> Result<(), ProviderConfigError> {
        for (subject, clear, value) in [
            (
                "--rpm (runtime.max_requests_per_minute)",
                Some("--clear-rpm"),
                self.max_requests_per_minute.map(u64::from),
            ),
            (
                "--tpm (runtime.max_tokens_per_minute)",
                Some("--clear-tpm"),
                self.max_tokens_per_minute,
            ),
            (
                "--rpd (runtime.max_requests_per_day)",
                Some("--clear-rpd"),
                self.max_requests_per_day.map(u64::from),
            ),
            ("runtime.max_tokens_per_day", None, self.max_tokens_per_day),
            ("runtime.max_quota_wait_seconds", None, self.max_quota_wait_seconds),
        ] {
            if value == Some(0) {
                let way_out = match clear {
                    Some(clear) => format!(" ; pour retirer la limite, utilise {clear}"),
                    None => {
                        " ; donne une valeur positive ou retire cette limite du profil".to_owned()
                    }
                };
                return Err(ProviderConfigError::Invalid(format!(
                    "{subject} doit être strictement positif, reçu 0{way_out}"
                )));
            }
        }
        // TOML ne lit pas d'entier au-delà de `i64::MAX` : une valeur plus grande
        // écrirait un fichier que plus aucune commande ne peut relire.
        for (name, option, value) in [
            ("max_tokens_per_minute", Some("--tpm"), self.max_tokens_per_minute),
            (
                "cooldown_base_seconds",
                Some("--cooldown-base-seconds"),
                Some(self.cooldown_base_seconds),
            ),
            (
                "cooldown_max_seconds",
                Some("--cooldown-max-seconds"),
                Some(self.cooldown_max_seconds),
            ),
            ("max_tokens_per_day", None, self.max_tokens_per_day),
            ("max_quota_wait_seconds", None, self.max_quota_wait_seconds),
        ] {
            if value.is_some_and(|value| value > MAX_RUNTIME_LIMIT) {
                let subject = match option {
                    Some(option) => format!("{option} (runtime.{name})"),
                    None => format!("runtime.{name}"),
                };
                return Err(ProviderConfigError::Invalid(format!(
                    "{subject} ne peut pas dépasser {MAX_RUNTIME_LIMIT}"
                )));
            }
        }
        if let Some(zone) = &self.daily_reset_timezone
            && zone.parse::<chrono_tz::Tz>().is_err()
        {
            return Err(ProviderConfigError::Invalid(format!(
                "--daily-reset-timezone `{zone}` : fuseau inconnu (attendu un nom IANA, par exemple America/Los_Angeles, Europe/Paris ou UTC)"
            )));
        }
        if let Some(time) = &self.daily_reset_time {
            if self.daily_reset_timezone.is_none() {
                return Err(ProviderConfigError::Invalid(
                    "--daily-reset-time exige un fuseau : ajoute --daily-reset-timezone <fuseau> (par exemple Europe/Paris), ou retire l'heure avec --clear-daily-reset"
                        .to_owned(),
                ));
            }
            if chrono::NaiveTime::parse_from_str(time, "%H:%M").is_err() {
                return Err(ProviderConfigError::Invalid(format!(
                    "--daily-reset-time `{time}` : heure invalide (attendu HH:MM, par exemple 00:00 ou 07:30)"
                )));
            }
        }
        if let Some(group) = &self.quota_group
            && (group.trim().is_empty()
                || group.len() > 64
                || !group
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')))
        {
            return Err(ProviderConfigError::Invalid(
                "runtime.quota_group doit contenir 1 à 64 caractères ASCII (lettres, chiffres, - _ .)"
                    .to_owned(),
            ));
        }
        if self.max_concurrent_requests == 0 {
            return Err(ProviderConfigError::Invalid(
                "--concurrency (runtime.max_concurrent_requests) doit être strictement positif, reçu 0"
                    .to_owned(),
            ));
        }
        if self.cooldown_base_seconds == 0 {
            return Err(ProviderConfigError::Invalid(
                "--cooldown-base-seconds (runtime.cooldown_base_seconds) doit être strictement positif, reçu 0"
                    .to_owned(),
            ));
        }
        if self.cooldown_max_seconds < self.cooldown_base_seconds {
            return Err(ProviderConfigError::Invalid(format!(
                "--cooldown-max-seconds (runtime.cooldown_max_seconds) doit être supérieur ou égal à --cooldown-base-seconds ({}), reçu {}",
                self.cooldown_base_seconds, self.cooldown_max_seconds
            )));
        }
        Ok(())
    }
}
