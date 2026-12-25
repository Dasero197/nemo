use super::*;

/// État d'un traitement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}
impl JobState {
    /// Valeur stable utilisée dans SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Libellé français d'un traitement dans cet état.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Queued => "en attente",
            Self::Running => "en cours",
            Self::Succeeded => "terminé",
            Self::Failed => "échoué",
            Self::Cancelled => "annulé",
            Self::Interrupted => "interrompu",
        }
    }

    /// Vérifie les transitions d'état autorisées.
    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Queued => matches!(next, Self::Running | Self::Cancelled | Self::Interrupted),
            Self::Running => {
                matches!(next, Self::Succeeded | Self::Failed | Self::Cancelled | Self::Interrupted)
            }
            // Un job échoué ou interrompu peut être relancé, ou abandonné explicitement.
            Self::Failed | Self::Interrupted => {
                matches!(next, Self::Queued | Self::Running | Self::Cancelled)
            }
            Self::Succeeded | Self::Cancelled => false,
        }
    }
}
impl fmt::Display for JobState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}
impl FromStr for JobState {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "interrupted" => Ok(Self::Interrupted),
            _ => Err(DomainError::invalid_field("processing_job.state", value)),
        }
    }
}
