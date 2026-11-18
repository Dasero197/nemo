# Dépendances techniques ajoutées

Versions résolues dans `Cargo.lock` ; les fonctionnalités activées sont déclarées dans les manifestes Cargo.

| Crate | Version | Usage dans Nemo | Référence officielle |
|---|---:|---|---|
| `keyring` | 3.6.3 | Coffre système, Secret Service Linux synchronisé, backend natif macOS/Windows et chiffrement Rust | [Documentation](https://docs.rs/keyring/3.6.3/keyring/) · [fonctionnalités](https://docs.rs/crate/keyring/3.6.3/features) |
| `fs2` | 0.4.3 | Mesure de l'espace disque disponible avant les écritures estimables | [Documentation](https://docs.rs/fs2/0.4.3/fs2/) |
| `rpassword` | 7.5.5 | Saisie masquée des secrets dans les commandes de configuration | [Documentation](https://docs.rs/rpassword/7.5.5/rpassword/) |

Les contrôles d'espace utilisent la taille exacte pour les contenus connus et une estimation avec marge pour les sauvegardes/restaurations. Ils ne remplacent pas la gestion des erreurs d'écriture si le volume change ou se remplit concurremment.
