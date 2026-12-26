//! Validation des chemins d'entrée et de sortie transmis à `whisper-cli`.

use nemo_fs::ReadablePath;
use std::{ffi::OsStr, fs, io, path::Path};

use nemo_core::CoreResult;

use crate::process::external_error;

pub(crate) fn validate_regular_file(path: &Path, label: &str) -> CoreResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        external_error("validate_input", format!("accès au {label} {} : {error}", path.readable()))
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
        return Err(external_error(
            "validate_input",
            format!("le {label} doit être un fichier régulier non vide : {}", path.readable()),
        ));
    }
    Ok(())
}

pub(crate) fn validate_output_path(output_json: &Path) -> CoreResult<()> {
    if !output_json
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return Err(external_error("validate_output", "la sortie doit porter l'extension `.json`"));
    }
    let parent =
        output_json.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent_metadata = fs::metadata(parent).map_err(|error| {
        external_error(
            "validate_output",
            format!("dossier de sortie {} : {error}", parent.readable()),
        )
    })?;
    if !parent_metadata.is_dir() {
        return Err(external_error(
            "validate_output",
            "le dossier de sortie n'est pas un répertoire",
        ));
    }
    match fs::symlink_metadata(output_json) {
        Ok(_) => Err(external_error(
            "validate_output",
            format!("la sortie existe déjà : {}", output_json.readable()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(external_error(
            "validate_output",
            format!("vérification de {} : {error}", output_json.readable()),
        )),
    }
}
