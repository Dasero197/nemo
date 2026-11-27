// Internal helpers for the service layer.
use super::*;

pub(super) fn digest_calibration_path(
    provider: &str,
    model: &str,
    tokenizer_version: &str,
) -> PathBuf {
    let identity = format!("{provider}\0{model}\0{tokenizer_version}");
    let digest = format!("{:x}", Sha256::digest(identity.as_bytes()));
    PathBuf::from(".nemo/digests/calibration").join(format!("{digest}.json"))
}

pub(super) fn read_digest_calibration(
    vault: &Vault,
    provider: &str,
    model: &str,
    tokenizer_version: &str,
) -> Result<Option<DigestCalibrationArtifact>, AppError> {
    let relative_path = digest_calibration_path(provider, model, tokenizer_version);
    let absolute_path = vault.resolve_relative(&relative_path)?;
    let metadata = match fs::symlink_metadata(&absolute_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CoreError::Persistence(format!(
                "inspection du calibrage digest {} : {error}",
                relative_path.display()
            ))
            .into());
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(CoreError::Persistence(format!(
            "artefact de calibrage non régulier : {}",
            relative_path.display()
        ))
        .into());
    }
    let bytes = read_regular_file_limited(&absolute_path, MAX_DIGEST_CALIBRATION_BYTES)?;
    let calibration: DigestCalibrationArtifact =
        serde_json::from_slice(&bytes).map_err(|error| {
            CoreError::Persistence(format!("artefact de calibrage digest invalide : {error}"))
        })?;
    if calibration.schema_version != DIGEST_CALIBRATION_SCHEMA_VERSION
        || calibration.provider != provider
        || calibration.model != model
        || calibration.tokenizer_version != tokenizer_version
        || calibration.records.len() > MAX_DIGEST_CALIBRATION_RECORDS
    {
        return Err(CoreError::Persistence(
            "identité ou version incompatible dans l'artefact de calibrage digest".to_owned(),
        )
        .into());
    }
    Ok(Some(calibration))
}

pub(super) fn persist_digest_calibration_records(
    vault: &Vault,
    records: &[AdaptiveUsageRecord],
) -> Result<(), AppError> {
    let mut groups = BTreeMap::<(String, String, String), Vec<AdaptiveUsageRecord>>::new();
    for record in records {
        groups
            .entry((
                record.provider.clone(),
                record.model.clone(),
                record.tokenizer_version.clone(),
            ))
            .or_default()
            .push(record.clone());
    }
    for ((provider, model, tokenizer_version), mut new_records) in groups {
        let relative_path = digest_calibration_path(&provider, &model, &tokenizer_version);
        if let Some(existing) =
            read_digest_calibration(vault, &provider, &model, &tokenizer_version)?
        {
            new_records.splice(0..0, existing.records);
        }
        if new_records.len() > MAX_DIGEST_CALIBRATION_RECORDS {
            let excess = new_records.len() - MAX_DIGEST_CALIBRATION_RECORDS;
            new_records.drain(..excess);
        }
        let calibration = DigestCalibrationArtifact {
            schema_version: DIGEST_CALIBRATION_SCHEMA_VERSION,
            provider,
            model,
            tokenizer_version,
            records: new_records,
        };
        let bytes = serde_json::to_vec_pretty(&calibration).map_err(|error| {
            CoreError::Persistence(format!("sérialisation du calibrage digest : {error}"))
        })?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_DIGEST_CALIBRATION_BYTES {
            return Err(CoreError::Persistence(
                "l'artefact de calibrage digest dépasse sa taille maximale".to_owned(),
            )
            .into());
        }
        vault.write_atomic(&relative_path, &bytes)?;
    }
    Ok(())
}

pub(super) fn apply_digest_calibration(
    vault: &Vault,
    profile: &ProviderProfile,
) -> Result<(ProviderProfile, Option<u8>), AppError> {
    let tokenizer_version = profile.digest_tokenizer_id();
    let Some(calibration) =
        read_digest_calibration(vault, profile.kind.as_str(), &profile.model, &tokenizer_version)?
    else {
        return Ok((profile.clone(), None));
    };
    let output_ratios = calibration
        .records
        .iter()
        .filter_map(|record| {
            let input = record.estimated_input_tokens;
            let output = record.actual_output_tokens?;
            (input > 0).then(|| output.saturating_mul(100).saturating_add(input - 1) / input)
        })
        .collect::<Vec<_>>();
    let observed_truncation = calibration.records.iter().any(|record| {
        record.stage == "reduce"
            && record
                .finish_reason
                .as_deref()
                .is_some_and(|reason| reason.eq_ignore_ascii_case("max_tokens"))
    });
    let calibrated_ratio = percentile_stats(&output_ratios).map(|stats| {
        let shrink_percent = if observed_truncation {
            u64::from(profile.model_contract.output_estimation.reduce_group_shrink_percent)
        } else {
            0
        };
        u8::try_from(stats.p95.saturating_add(shrink_percent).min(100)).unwrap_or(100)
    });
    let mut effective_profile = profile.clone();
    if let Some(ratio) = calibrated_ratio {
        effective_profile.model_contract.output_estimation.expected_output_percent_of_input =
            effective_profile
                .model_contract
                .output_estimation
                .expected_output_percent_of_input
                .max(ratio);
    }
    Ok((effective_profile, calibrated_ratio))
}

pub(super) fn collect_digest_usage_records(
    vault: &Vault,
    generation_mode: DigestGenerationMode,
    response_index_path: &Path,
    single_shot_usage_paths: &[String],
) -> Result<Vec<AdaptiveUsageRecord>, AppError> {
    let values = if generation_mode == DigestGenerationMode::SingleShot {
        single_shot_usage_paths
            .iter()
            .map(|path| {
                let absolute_path = vault.resolve_relative(path)?;
                let bytes =
                    read_regular_file_limited(&absolute_path, MAX_DIGEST_CALIBRATION_BYTES)?;
                serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|error| {
                    CoreError::Persistence(format!("artefact d'usage one-shot invalide : {error}"))
                        .into()
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?
    } else {
        let absolute_path = vault.resolve_relative(response_index_path)?;
        let bytes = read_regular_file_limited(&absolute_path, MAX_DIGEST_REVIEW_ARTIFACT_BYTES)?;
        let response_index: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|error| {
                CoreError::Persistence(format!("index d'usage Map-Reduce invalide : {error}"))
            })?;
        response_index["attempts"].as_array().cloned().unwrap_or_default()
    };
    values
        .into_iter()
        .map(|value| {
            serde_json::from_value(value).map_err(|error| {
                CoreError::Persistence(format!(
                    "enregistrement d'usage digest incomplet ou invalide : {error}"
                ))
                .into()
            })
        })
        .collect()
}
