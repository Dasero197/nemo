//! Chargement et validation du paquet Digest préparé d'une séance.

use super::*;
use nemo_fs::ReadablePath;

/// Sous-dossier (ignoré par l'inventaire des paquets) des index de préparation.
pub(super) const PREPARED_PACKET_INDEX_DIRECTORY: &str = "index";
/// Paquet actif de la séance : le dernier préparé ou réutilisé.
pub(super) const PREPARED_PACKET_ACTIVE_FILE: &str = "active.json";
const MAX_PREPARED_PACKET_POINTER_BYTES: u64 = 4 * 1024;

/// Pointeur persistant vers un paquet (index par empreinte ou paquet actif).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PreparedPacketPointer {
    pub(super) packet_id: String,
    pub(super) input_fingerprint: String,
}

fn is_hex_fingerprint(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Erreur d'une séance sans paquet préparé : elle nomme la commande qui en crée un.
fn no_prepared_packet_error(session_id: &str) -> CoreError {
    let reference =
        nemo_domain::short_ref_from_str(session_id).unwrap_or_else(|| session_id.to_owned());
    CoreError::Conflict(format!(
        "aucun paquet digest préparé pour la séance {reference} ; lance d'abord `nemo digest prepare <séance>`"
    ))
}

impl NemoApp {
    pub(super) fn load_prepared_digest_packet(
        &self,
        session_id: &str,
        packet_reference: Option<&str>,
    ) -> Result<(DigestPreparedPacket, String, String), AppError> {
        let directory_relative = PathBuf::from(".nemo/digests/prepared").join(session_id);
        let directory = self.vault.resolve_relative(&directory_relative)?;
        let metadata = fs::symlink_metadata(&directory).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                no_prepared_packet_error(session_id)
            } else {
                CoreError::Persistence(format!(
                    "lecture du dossier des paquets digest de cette séance : {error}"
                ))
            }
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(CoreError::Conflict(
                "le dossier des paquets digest doit être un répertoire réel".to_owned(),
            )
            .into());
        }

        let entries = fs::read_dir(&directory).map_err(|error| {
            CoreError::Persistence(format!("lecture des paquets digest : {error}"))
        })?;
        let mut candidates = Vec::new();
        let mut entries_seen = 0_usize;
        let mut scan_bytes = 0_u64;
        for entry in entries {
            entries_seen = entries_seen.saturating_add(1);
            if entries_seen > MAX_PREPARED_PACKET_FILES {
                return Err(CoreError::Conflict(format!(
                    "plus de {MAX_PREPARED_PACKET_FILES} entrées dans les paquets digest ; supprime les anciens paquets de {}",
                    directory_relative.readable()
                ))
                .into());
            }
            let entry = entry.map_err(|error| {
                CoreError::Persistence(format!("lecture d'un paquet digest : {error}"))
            })?;
            let file_type = entry.file_type().map_err(|error| {
                CoreError::Persistence(format!("inspection d'un paquet digest : {error}"))
            })?;
            if !file_type.is_file() {
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                continue;
            }
            let entry_metadata = entry.metadata().map_err(|error| {
                CoreError::Persistence(format!(
                    "inspection de la taille d'un paquet digest : {error}"
                ))
            })?;
            scan_bytes = scan_bytes.checked_add(entry_metadata.len()).ok_or_else(|| {
                CoreError::Conflict("la taille cumulée des paquets digest déborde".to_owned())
            })?;
            if scan_bytes > MAX_PREPARED_PACKET_SCAN_BYTES {
                return Err(CoreError::Conflict(format!(
                    "l'analyse des paquets digest dépasse la limite de {} Mio ; supprime les anciens paquets de {}",
                    MAX_PREPARED_PACKET_SCAN_BYTES / (1024 * 1024),
                    directory_relative.readable()
                ))
                .into());
            }
            let relative = directory_relative.join(entry.file_name());
            let absolute = self.vault.resolve_relative(&relative)?;
            let fingerprint_before = Vault::fingerprint_file(&absolute)?;
            let bytes = read_regular_file_limited(&absolute, MAX_PREPARED_PACKET_BYTES)?;
            let fingerprint_after = Vault::fingerprint_file(&absolute)?;
            if fingerprint_before.sha256 != fingerprint_after.sha256
                || fingerprint_before.size_bytes != fingerprint_after.size_bytes
            {
                return Err(CoreError::Conflict(
                    "le paquet digest a été modifié pendant sa lecture".to_owned(),
                )
                .into());
            }
            // Un fichier étranger (copie de sauvegarde, paquet d'une autre
            // version) est ignoré : il ne doit pas bloquer `digest run`. Le
            // paquet retenu est relu et revalidé plus bas.
            let ignore = |reason: &str| {
                tracing::warn!(file = %relative.readable(), reason, "fichier ignoré parmi les paquets digest");
            };
            let Ok(packet) = serde_json::from_slice::<DigestPreparedPacket>(&bytes) else {
                ignore("JSON de paquet invalide");
                continue;
            };
            let filename_id = path.file_stem().and_then(|value| value.to_str()).unwrap_or_default();
            if packet.packet_id != filename_id {
                ignore("identifiant différent du nom de fichier");
                continue;
            }
            if packet.session_id != session_id
                || packet.schema_version != 2
                || packet.status != "prepared_for_ai_generation"
            {
                ignore("version, séance ou état incompatible");
                continue;
            }
            let Ok(created_at) = DateTime::parse_from_rfc3339(&packet.created_at) else {
                ignore("date de création invalide");
                continue;
            };
            candidates.push(PreparedDigestPacketCandidate {
                created_at,
                packet_id: packet.packet_id,
                relative_path: relative.to_string_lossy().replace('\\', "/"),
                sha256: fingerprint_before.sha256,
            });
        }

        let selected = if let Some(reference) = packet_reference {
            let mut matches = candidates
                .into_iter()
                .filter(|candidate| id_matches(&candidate.packet_id, reference))
                .collect::<Vec<_>>();
            match matches.len() {
                0 => {
                    return Err(CoreError::NotFound {
                        entity: "paquet digest",
                        reference: reference.to_owned(),
                    }
                    .into());
                }
                1 => matches.pop().ok_or_else(|| {
                    CoreError::Conflict(
                        "la sélection du paquet digest a échoué ; relance la commande avec un identifiant plus long (`nemo digest runs list`)"
                            .to_owned(),
                    )
                })?,
                _ => return Err(CoreError::Conflict(format!(
                    "référence de paquet ambiguë : `{reference}` ; utilise un identifiant plus long"
                ))
                .into()),
            }
        } else if let Some(active) = self
            .read_prepared_packet_pointer(session_id, PREPARED_PACKET_ACTIVE_FILE)?
            .and_then(|pointer| {
                candidates.iter().position(|candidate| candidate.packet_id == pointer.packet_id)
            })
        {
            // Paquet actif : le dernier préparé ou réutilisé par `digest prepare`.
            candidates.swap_remove(active)
        } else {
            candidates
                .into_iter()
                .max_by(|left, right| {
                    left.created_at
                        .cmp(&right.created_at)
                        .then_with(|| left.packet_id.cmp(&right.packet_id))
                })
                .ok_or_else(|| no_prepared_packet_error(session_id))?
        };

        let selected_relative = PathBuf::from(&selected.relative_path);
        let selected_absolute = self.vault.resolve_relative(&selected_relative)?;
        let selected_fingerprint_before = Vault::fingerprint_file(&selected_absolute)?;
        if selected_fingerprint_before.sha256 != selected.sha256 {
            return Err(CoreError::Conflict(
                "le paquet digest sélectionné a changé depuis son inspection".to_owned(),
            )
            .into());
        }
        let selected_bytes =
            read_regular_file_limited(&selected_absolute, MAX_PREPARED_PACKET_BYTES)?;
        let selected_fingerprint_after = Vault::fingerprint_file(&selected_absolute)?;
        if selected_fingerprint_before.sha256 != selected_fingerprint_after.sha256
            || selected_fingerprint_before.size_bytes != selected_fingerprint_after.size_bytes
        {
            return Err(CoreError::Conflict(
                "le paquet digest sélectionné a été modifié pendant sa lecture".to_owned(),
            )
            .into());
        }
        let packet: DigestPreparedPacket =
            serde_json::from_slice(&selected_bytes).map_err(|error| {
                CoreError::Persistence(format!("paquet digest sélectionné invalide : {error}"))
            })?;
        if packet.packet_id != selected.packet_id
            || packet.session_id != session_id
            || packet.schema_version != 2
            || packet.status != "prepared_for_ai_generation"
        {
            return Err(CoreError::Conflict(
                "le paquet digest sélectionné ne correspond plus à son entrée inspectée".to_owned(),
            )
            .into());
        }
        Ok((packet, selected.relative_path, selected.sha256))
    }

    /// Paquet de la séance portant cette empreinte, s'il existe encore intact.
    /// Un index périmé (paquet absent, modifié ou d'une autre empreinte) est
    /// ignoré : le paquet est alors simplement reconstruit.
    pub(super) fn find_prepared_packet_by_fingerprint(
        &self,
        session_id: &str,
        input_fingerprint: &str,
    ) -> Result<Option<DigestPreparedPacket>, AppError> {
        let Some(pointer) =
            self.read_prepared_packet_pointer(session_id, &format!("{input_fingerprint}.json"))?
        else {
            return Ok(None);
        };
        if pointer.input_fingerprint != input_fingerprint {
            return Ok(None);
        }
        let relative = PathBuf::from(".nemo/digests/prepared")
            .join(session_id)
            .join(format!("{}.json", pointer.packet_id));
        let absolute = self.vault.resolve_relative(&relative)?;
        if !absolute.is_file() {
            return Ok(None);
        }
        let bytes = read_regular_file_limited(&absolute, MAX_PREPARED_PACKET_BYTES)?;
        let Ok(packet) = serde_json::from_slice::<DigestPreparedPacket>(&bytes) else {
            return Ok(None);
        };
        let intact = packet.packet_id == pointer.packet_id
            && packet.session_id == session_id
            && packet.schema_version == 2
            && packet.status == "prepared_for_ai_generation"
            && packet.input_fingerprint.as_deref() == Some(input_fingerprint);
        Ok(intact.then_some(packet))
    }

    /// Lit un pointeur de l'index des paquets ; absent ou illisible vaut `None`.
    pub(super) fn read_prepared_packet_pointer(
        &self,
        session_id: &str,
        file_name: &str,
    ) -> Result<Option<PreparedPacketPointer>, AppError> {
        let relative = PathBuf::from(".nemo/digests/prepared")
            .join(session_id)
            .join(PREPARED_PACKET_INDEX_DIRECTORY)
            .join(file_name);
        let absolute = self.vault.resolve_relative(&relative)?;
        if !absolute.is_file() {
            return Ok(None);
        }
        let bytes = read_regular_file_limited(&absolute, MAX_PREPARED_PACKET_POINTER_BYTES)?;
        let pointer =
            serde_json::from_slice::<PreparedPacketPointer>(&bytes).ok().filter(|pointer| {
                is_hex_fingerprint(&pointer.input_fingerprint)
                    && Uuid::parse_str(&pointer.packet_id).is_ok()
            });
        Ok(pointer)
    }

    pub(super) fn write_prepared_packet_pointer(
        &self,
        session_id: &str,
        file_name: &str,
        packet_id: &str,
        input_fingerprint: &str,
    ) -> Result<(), AppError> {
        let relative = PathBuf::from(".nemo/digests/prepared")
            .join(session_id)
            .join(PREPARED_PACKET_INDEX_DIRECTORY)
            .join(file_name);
        let pointer = PreparedPacketPointer {
            packet_id: packet_id.to_owned(),
            input_fingerprint: input_fingerprint.to_owned(),
        };
        let bytes = serde_json::to_vec_pretty(&pointer).map_err(|error| {
            CoreError::Persistence(format!("sérialisation de l'index des paquets : {error}"))
        })?;
        self.vault.write_atomic(&relative, &bytes)?;
        Ok(())
    }
}
