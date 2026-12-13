//! Décision prise pour chaque document d'un package importé.

use super::*;

/// Décision prise pour un document du package.
pub(super) enum MaterialFate {
    /// Créé tel quel.
    Create,
    /// Déjà présent sous le même identifiant dans le cours cible.
    Present,
    /// Même contenu déjà présent dans le cours cible sous un autre identifiant : les
    /// dérivations importées sont rattachées au document local.
    Reanchor { local: ExchangeRow },
    /// Identifiant déjà utilisé dans un autre cours : nouveau document dans le cours cible.
    NewIdentity { id: String, stored_path: String },
}
