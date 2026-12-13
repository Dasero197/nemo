//! Masquage local des secrets avant leur exposition dans les événements IA : la règle
//! commune de `nemo-redact`, partagée avec les journaux de `nemo-core`.

pub(crate) use nemo_redact::redact_secrets;
