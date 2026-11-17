use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::DomainError;

macro_rules! define_id {
    ($name:ident) => {
        /// Identifiant persistant UUIDv7 d'une entité Nemo.
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// Génère un identifiant UUIDv7.
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            /// Construit l'identifiant depuis un UUID préexistant.
            #[must_use]
            pub const fn from_uuid(value: Uuid) -> Self {
                Self(value)
            }

            /// Retourne la valeur UUID sous-jacente.
            #[must_use]
            pub const fn as_uuid(self) -> Uuid {
                self.0
            }

            /// Référence courte stable pour l'affichage et la résolution CLI.
            ///
            /// Elle combine un préfixe temporel et le suffixe aléatoire de l'UUIDv7
            /// afin d'éviter les collisions fréquentes entre identifiants créés
            /// dans la même milliseconde.
            #[must_use]
            pub fn short_ref(self) -> String {
                short_ref(self.0)
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }

        impl FromStr for $name {
            type Err = DomainError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(value)
                    .map(Self)
                    .map_err(|error| DomainError::invalid_field("id", error.to_string()))
            }
        }
    };
}

define_id!(YearId);
define_id!(CourseId);
define_id!(SessionId);
define_id!(MaterialId);
define_id!(JobId);
define_id!(RunId);
define_id!(TopicId);
define_id!(TopicRelationId);
define_id!(TopicSuggestionId);
define_id!(QuestionId);
define_id!(QuestionVersionId);
define_id!(QuizPlanId);
define_id!(QuizSessionId);
define_id!(ReviewIterationId);

/// Construit la référence courte canonique depuis un UUID sérialisé.
///
/// Retourne `None` si la valeur ne représente pas un UUID valide.
#[must_use]
pub fn short_ref_from_str(value: &str) -> Option<String> {
    Uuid::parse_str(value).ok().map(short_ref)
}

fn short_ref(value: Uuid) -> String {
    let simple = value.simple().to_string();
    // UUID = 32 caractères hexadécimaux : 4 caractères temporels + 12
    // caractères du suffixe UUIDv7, qui porte l'essentiel de l'aléa.
    format!("{}{}", &simple[..4], &simple[20..])
}
