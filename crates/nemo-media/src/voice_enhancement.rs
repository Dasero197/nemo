//! Débruitage vocal neuronal : modèles RNNoise épinglés du magasin de
//! ressources, et exécutable `deep-filter` de DeepFilterNet3 (sous-module
//! `deep_filter`).
//!
//! RNNoise s'exécute dans FFmpeg, par le filtre `arnndn` ; seuls ses modèles
//! (`.rnnn`, environ 300 Kio chacun) sont téléchargés. Les six modèles du dépôt
//! `richardpl/arnndn-models` sont épinglés (commit, taille, SHA-256) et
//! installés ensemble sous `<ressources>/audio-models/rnnoise/<commit>/`, avec
//! le reçu du magasin. Un modèle est revérifié avant chaque usage : la
//! vérification d'un fichier de 300 Kio reste instantanée.

use nemo_fs::ReadablePath;
use std::{
    fs,
    path::{Path, PathBuf},
};

use nemo_core::{CoreError, CoreResult, ExecutionProgress, ProgressCallback, RnnoiseModel};
use nemo_deps::{
    DepsError, ResourceId, ResourceKey, ResourceStore, Target,
    integrity::{Digest, verify_file},
    resource_key,
    store::ReceiptSource,
    transfer::{DownloadRequest, HttpClient},
};
use serde::Serialize;

/// Dépôt des modèles RNNoise au format du filtre `arnndn` de FFmpeg.
pub const RNNOISE_MODELS_REPOSITORY: &str = "richardpl/arnndn-models";
/// Commit immuable du dépôt ; jamais une branche.
pub const RNNOISE_MODELS_REVISION: &str = "0fda24c46d78f0207d820bb970fbe85c1971b39c";
/// Clé des modèles RNNoise dans le magasin de ressources.
pub const RNNOISE_STORE_KEY: &str = "audio-models/rnnoise";

/// Provenance des modèles, écrite dans `NOTICE.txt` à côté d'eux.
///
/// Le texte ne contient que de la provenance (dépôt, commit, taille et
/// empreinte de chaque fichier, tirées des épingles pour qu'elles ne divergent
/// jamais) et des liens vers les licences d'origine : Nemo n'énonce aucune
/// licence à la place des auteurs. Le commit de `richardpl/arnndn-models` est
/// immuable ; les liens vers `xiph/rnnoise` et `GregorR/rnnoise-models` suivent
/// leur branche par défaut, aucun commit n'étant épinglé pour eux.
fn rnnoise_notice(pins: &[PinnedModel]) -> String {
    use std::fmt::Write as _;

    let mut text = format!(
        "Modèles RNNoise pour le filtre arnndn de FFmpeg.\n\
         Source : https://github.com/{RNNOISE_MODELS_REPOSITORY}/tree/{RNNOISE_MODELS_REVISION}\n\
         \n\
         Fichiers (nom, taille, SHA-256) :\n"
    );
    for pin in pins {
        let _ = writeln!(text, "  {}  {} octets  {}", pin.model.file_name(), pin.size, pin.sha256);
    }
    let _ = write!(
        text,
        "\n\
         Origine, d'après le README du dépôt : std.rnnn est le modèle fourni à \
         l'origine avec RNNoise (Xiph) ; les autres modèles ont été créés par \
         Gregor Richards.\n\
         \n\
         Licences et conditions d'utilisation, à consulter chez les auteurs :\n  \
         https://github.com/{RNNOISE_MODELS_REPOSITORY}/tree/{RNNOISE_MODELS_REVISION}\n  \
         https://github.com/xiph/rnnoise/blob/main/COPYING\n  \
         https://github.com/GregorR/rnnoise-models\n\
         \n\
         Les conditions d'utilisation de chaque modèle sont celles de son dépôt \
         d'origine ; consulte-les avant toute redistribution.\n"
    );
    text
}

/// Modèle épinglé : taille et empreinte SHA-256 au commit épinglé.
#[derive(Clone)]
struct PinnedModel {
    model: RnnoiseModel,
    size: u64,
    sha256: &'static str,
}

const PINNED_MODELS: [PinnedModel; 6] = [
    PinnedModel {
        model: RnnoiseModel::Std,
        size: 302_903,
        sha256: "6b8943dc4a9b6b24425873992a44f29c0577503276456af46a8854774faeb294",
    },
    PinnedModel {
        model: RnnoiseModel::Sh,
        size: 297_646,
        sha256: "70bb6685eb0c2a1d18e2918dca3fbfbd39317010b1802eb1b6ea73a92f3fdec0",
    },
    PinnedModel {
        model: RnnoiseModel::Bd,
        size: 299_693,
        sha256: "ae3f7411e1e6a884f839a4a145c394408398f09854dbc1216ee02faafc98a17b",
    },
    PinnedModel {
        model: RnnoiseModel::Cb,
        size: 299_741,
        sha256: "f1357c4e5be9dee8467bead486dfced2d75b640c26ad0b594fa7f102322371d9",
    },
    PinnedModel {
        model: RnnoiseModel::Lq,
        size: 297_041,
        sha256: "1957528b752799fddf06270bc5469af7cf54c3badc358544ae2abed730943ff9",
    },
    PinnedModel {
        model: RnnoiseModel::Mp,
        size: 296_861,
        sha256: "4e84a448a4baf937992aaf4d10c8258007ec5d24219b6647dfd5fb4b563ad231",
    },
];

/// Commande qui installe les modèles RNNoise, citée par chaque erreur.
pub const RNNOISE_INSTALL_COMMAND: &str = "nemo deps voice-enhancement install rnnoise";

/// Résultat de l'installation des modèles RNNoise.
#[derive(Debug, Clone, Serialize)]
pub struct RnnoiseModelsReport {
    /// Dépôt d'origine des modèles.
    pub repository: &'static str,
    /// Révision épinglée du dépôt.
    pub revision: &'static str,
    /// Dossier où les modèles sont installés.
    pub directory: PathBuf,
    /// Noms des modèles installés.
    pub models: Vec<&'static str>,
    /// `downloaded` ou `already_installed`.
    pub status: &'static str,
}

/// Racine du magasin de ressources de l'utilisateur.
pub fn user_resources_root() -> CoreResult<PathBuf> {
    nemo_config::user_resources_directory().map_err(|error| CoreError::Conflict(error.to_string()))
}

/// Dossier des modèles RNNoise épinglés. Calcul pur, sans accès disque.
#[must_use]
pub fn rnnoise_models_directory(resources_root: &Path) -> PathBuf {
    resources_root.join(RNNOISE_STORE_KEY).join(RNNOISE_MODELS_REVISION)
}

fn pinned(model: RnnoiseModel) -> CoreResult<&'static PinnedModel> {
    pinned_in(&PINNED_MODELS, model)
}

fn pinned_in(pins: &[PinnedModel], model: RnnoiseModel) -> CoreResult<&PinnedModel> {
    pins.iter().find(|pinned| pinned.model == model).ok_or_else(|| {
        CoreError::Conflict(format!("modèle RNNoise {} absent du catalogue", model.as_str()))
    })
}

fn deps_error(error: DepsError) -> CoreError {
    CoreError::Conflict(error.to_string())
}

/// Vérifie qu'un chemin est un dossier réel, pas un lien symbolique.
fn ensure_real_directory(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(format!("{} n'est pas un dossier réel", path.readable())),
        Err(error) => Err(format!("{} : {error}", path.readable())),
    }
}

fn verify_pinned(directory: &Path, pinned: &PinnedModel) -> Result<PathBuf, String> {
    let path = directory.join(pinned.model.file_name());
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(format!("{} n'est pas un fichier régulier", path.readable())),
        Err(error) => return Err(format!("{} : {error}", path.readable())),
    }
    let digest = Digest::sha256(pinned.sha256).map_err(|error| error.to_string())?;
    verify_file(&path, &digest, Some(pinned.size)).map_err(|error| error.to_string())?;
    Ok(path)
}

/// Vérifie le modèle RNNoise installé (dossier réel, fichier régulier, taille
/// et SHA-256 épinglés) et retourne son chemin. L'erreur cite la commande
/// d'installation.
pub fn verify_rnnoise_model(resources_root: &Path, model: RnnoiseModel) -> CoreResult<PathBuf> {
    with_pins(|pins| verify_model_in(resources_root, pins, model))
}

#[cfg(test)]
thread_local! {
    /// Catalogue de remplacement du fil de test : les vrais modèles pèsent
    /// 300 Ko chacun et leur empreinte ne se fabrique pas.
    static TEST_PINS: std::cell::RefCell<Option<Vec<PinnedModel>>> =
        const { std::cell::RefCell::new(None) };
}

/// Exécute `work` avec le catalogue épinglé (celui du fil de test, s'il en a un).
fn with_pins<T>(work: impl FnOnce(&[PinnedModel]) -> T) -> T {
    #[cfg(test)]
    if let Some(pins) = TEST_PINS.with(|pins| pins.borrow().clone()) {
        return work(&pins);
    }
    work(&PINNED_MODELS)
}

fn verify_model_in(
    resources_root: &Path,
    pins: &[PinnedModel],
    model: RnnoiseModel,
) -> CoreResult<PathBuf> {
    let pinned = pinned_in(pins, model)?;
    let directory = rnnoise_models_directory(resources_root);
    ensure_real_directory(&directory).and_then(|()| verify_pinned(&directory, pinned)).map_err(
        |error| {
            CoreError::Conflict(format!(
                "modèle RNNoise {} absent ou invalide ({error}) ; installe-le avec \
                 `{RNNOISE_INSTALL_COMMAND}`",
                model.as_str()
            ))
        },
    )
}

/// Modèles RNNoise installés et intègres, ou la raison de leur absence.
pub fn verify_rnnoise_models(resources_root: &Path) -> CoreResult<PathBuf> {
    verify_models_in(resources_root, &PINNED_MODELS)
}

fn verify_models_in(resources_root: &Path, pins: &[PinnedModel]) -> CoreResult<PathBuf> {
    for pinned in pins {
        verify_model_in(resources_root, pins, pinned.model)?;
    }
    Ok(rnnoise_models_directory(resources_root))
}

/// Vrai si le magasin de ressources gère les modèles RNNoise (reçu d'installation
/// présent), même incomplets ou altérés. Un dossier de version sans reçu, laissé par
/// une installation interrompue, n'est pas une installation de Nemo : il se lit
/// « absent » et une réinstallation le remplace.
#[must_use]
pub fn rnnoise_models_present(resources_root: &Path) -> bool {
    ResourceKey::new(RNNOISE_STORE_KEY)
        .is_ok_and(|key| ResourceStore::new(resources_root).is_managed(&key))
}

/// État des ressources d'un débruiteur vocal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceEnhancementResourceState {
    /// Ressources intègres et utilisables.
    Installed,
    /// Ressources absentes.
    Missing,
    /// Ressources présentes mais altérées ou refusées à la vérification.
    Damaged,
    /// L'outil qui doit exécuter le débruiteur ne le peut pas, sans que Nemo ait
    /// rien altéré : FFmpeg sans le filtre `arnndn` (réinstaller les modèles ne
    /// change rien), ou `deep-filter` du système trop ancien ou désigné par
    /// `NEMO_DEEP_FILTER_BIN` sans fonctionner.
    Unusable,
}

/// Résultat de l'inspection d'un débruiteur vocal : la seule source de vérité
/// de l'état affiché et du contrôle avant un travail.
#[derive(Debug, Clone, Serialize)]
pub struct VoiceEnhancementInspection {
    /// État des ressources.
    pub state: VoiceEnhancementResourceState,
    /// Source des ressources : révision épinglée ou version de l'exécutable.
    pub source: String,
    /// Dossier des ressources, ou de l'exécutable trouvé.
    pub directory: PathBuf,
    /// Phrase qui explique l'état et, au besoin, la commande qui le corrige.
    pub detail: String,
    /// Vrai quand la ressource est celle épinglée par Nemo et vérifiée contre
    /// son empreinte ; faux pour un exécutable fourni par l'utilisateur.
    pub pinned: bool,
}

/// Inspecte les modèles RNNoise du magasin : tous, ou le seul `model`. Ne
/// regarde pas FFmpeg (voir `FfmpegAudioEngine::inspect_voice_enhancement`).
#[must_use]
pub fn inspect_rnnoise_models(
    resources_root: &Path,
    model: Option<RnnoiseModel>,
) -> VoiceEnhancementInspection {
    with_pins(|pins| inspect_models_in(resources_root, pins, model))
}

fn inspect_models_in(
    resources_root: &Path,
    pins: &[PinnedModel],
    model: Option<RnnoiseModel>,
) -> VoiceEnhancementInspection {
    use VoiceEnhancementResourceState::{Damaged, Installed, Missing};
    let directory = rnnoise_models_directory(resources_root);
    let source = format!("{RNNOISE_MODELS_REPOSITORY}@{RNNOISE_MODELS_REVISION}");
    let (state, detail) = if !rnnoise_models_present(resources_root) {
        (Missing, format!("modèles RNNoise non installés ; `{RNNOISE_INSTALL_COMMAND}`"))
    } else {
        let checked = match model {
            Some(model) => verify_model_in(resources_root, pins, model).map(|_| ()),
            None => verify_models_in(resources_root, pins).map(|_| ()),
        };
        match (checked, model) {
            (Ok(()), Some(model)) => {
                (Installed, format!("modèle RNNoise {} vérifié", model.as_str()))
            }
            (Ok(()), None) => (Installed, "six modèles RNNoise vérifiés".to_owned()),
            (Err(CoreError::Conflict(message)), _) => (Damaged, message),
            (Err(error), _) => (Damaged, error.to_string()),
        }
    };
    VoiceEnhancementInspection { state, source, directory, detail, pinned: true }
}

/// Inspecte `deep-filter` : l'état, avec la source et le dossier à afficher.
/// `program` impose un exécutable (tests) ; sinon `nemo-deps` le résout.
pub fn inspect_deep_filter_resources(
    program: Option<&Path>,
    resources_root: &Path,
) -> VoiceEnhancementInspection {
    use VoiceEnhancementResourceState::{Damaged, Installed, Missing, Unusable};
    let managed = resources_root.join(resource_key(ResourceId::DeepFilter).as_str());
    let pinned = deep_filter_pinned_source();
    let absent = |state, detail: String| VoiceEnhancementInspection {
        state,
        source: pinned.clone(),
        directory: managed.clone(),
        detail,
        pinned: true,
    };
    match inspect_deep_filter(program, resources_root) {
        Ok(DeepFilterState::Ready(found)) => {
            let directory = found.program.parent().map_or_else(|| managed.clone(), PathBuf::from);
            if found.origin.is_pinned() {
                VoiceEnhancementInspection {
                    state: Installed,
                    directory,
                    detail: format!(
                        "{} vérifié contre l'épingle (sha256:{})",
                        found.program.readable(),
                        found.sha256
                    ),
                    source: format!("{pinned} (épinglé, vérifié)"),
                    pinned: true,
                }
            } else {
                VoiceEnhancementInspection {
                    state: Installed,
                    directory,
                    detail: format!(
                        "{} (sha256:{}) n'est pas la copie épinglée de Nemo ; pour l'installer : \
                         `{DEEP_FILTER_INSTALL_MANAGED_COMMAND}`",
                        found.program.readable(),
                        found.sha256
                    ),
                    source: format!(
                        "{} ({}, non épinglé)",
                        found.version,
                        found.origin.unpinned_label()
                    ),
                    pinned: false,
                }
            }
        }
        Ok(DeepFilterState::Missing) => {
            absent(Missing, format!("deep-filter non installé ; `{DEEP_FILTER_INSTALL_COMMAND}`"))
        }
        // Un exécutable que Nemo n'a pas installé et qu'il ne peut pas utiliser
        // (trop ancien, ne répond pas) n'est pas « altéré » : rien n'a été modifié.
        Ok(DeepFilterState::Unusable(reason)) => {
            absent(Unusable, format!("{reason} ; `{DEEP_FILTER_INSTALL_COMMAND}`"))
        }
        // L'override prime sur toute copie : l'installer ne le répare pas.
        Ok(DeepFilterState::Overridden { variable, reason }) => {
            absent(Unusable, deep_filter::override_guidance(&variable, &reason))
        }
        Ok(DeepFilterState::Damaged(reason)) => {
            absent(Damaged, format!("{reason} ; `{DEEP_FILTER_INSTALL_COMMAND}`"))
        }
        Err(error) => absent(Damaged, error.to_string()),
    }
}

/// Version épinglée par le catalogue pour cette plateforme, pour l'affichage.
fn deep_filter_pinned_source() -> String {
    let version = Target::current()
        .ok()
        .and_then(|target| nemo_deps::pinned_download(ResourceId::DeepFilter, target))
        .map(|pin| pin.version)
        .or_else(|| nemo_deps::find(ResourceId::DeepFilter).and_then(|spec| spec.minimum_version))
        .unwrap_or_default();
    format!("Rikorose/DeepFilterNet {version}")
}

/// Retire les modèles RNNoise du magasin ; `None` s'ils n'y étaient pas.
pub fn remove_rnnoise_models(resources_root: &Path) -> CoreResult<Option<nemo_deps::Removal>> {
    let key = ResourceKey::new(RNNOISE_STORE_KEY).map_err(deps_error)?;
    ResourceStore::new(resources_root).remove(&key).map_err(deps_error)
}

/// Bail partagé sur les modèles RNNoise pour la durée d'une normalisation :
/// `install` et `remove` refusent de modifier les modèles pendant que FFmpeg les
/// lit. `None` quand le magasin ne contient pas de dossier de modèles : rien à
/// protéger. Échoue tout de suite (`Conflict`) si une installation ou un retrait
/// est en cours.
pub fn lease_rnnoise_models(resources_root: &Path) -> CoreResult<Option<nemo_deps::ResourceLease>> {
    let key = ResourceKey::new(RNNOISE_STORE_KEY).map_err(deps_error)?;
    ResourceStore::new(resources_root)
        .lease(&key)
        .map_err(|error| CoreError::Conflict(error.to_string()))
}

/// Installe les six modèles RNNoise : téléchargements épinglés et vérifiés,
/// puis publication atomique dans le magasin. Des modèles déjà installés et
/// intègres sont seulement revérifiés ; une installation altérée est remplacée.
pub fn install_rnnoise_models(
    resources_root: &Path,
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<RnnoiseModelsReport> {
    install_models_from(
        resources_root,
        &format!("https://raw.githubusercontent.com/{RNNOISE_MODELS_REPOSITORY}"),
        &HttpClient::new().map_err(deps_error)?,
        &PINNED_MODELS,
        progress,
    )
}

fn install_models_from(
    resources_root: &Path,
    base_url: &str,
    http: &HttpClient,
    pins: &[PinnedModel],
    progress: &mut ProgressCallback<'_>,
) -> CoreResult<RnnoiseModelsReport> {
    let _activity = nemo_shutdown::activity("installation des modèles RNNoise");
    if rnnoise_models_present(resources_root) && verify_models_in(resources_root, pins).is_ok() {
        progress(ExecutionProgress::informational(
            "Modèles RNNoise déjà installés ; intégrité confirmée",
        ));
        return Ok(report(resources_root, pins, "already_installed"));
    }

    nemo_fs::create_dir_all_private(resources_root).map_err(|error| {
        CoreError::Persistence(format!("création de {} : {error}", resources_root.readable()))
    })?;
    let store = ResourceStore::new(resources_root);
    let key = ResourceKey::new(RNNOISE_STORE_KEY).map_err(deps_error)?;
    let lock = store.lock(&key).map_err(deps_error)?;
    let downloads = store.downloads(&lock).map_err(deps_error)?.join(RNNOISE_MODELS_REVISION);
    nemo_fs::create_dir_all_private(&downloads).map_err(|error| {
        CoreError::Persistence(format!("création de {} : {error}", downloads.readable()))
    })?;

    let total: u64 = pins.iter().map(|pinned| pinned.size).sum();
    let mut done = 0_u64;
    let cancelled = || nemo_shutdown::token().is_requested();
    for pinned in pins {
        let file_name = pinned.model.file_name();
        let destination = downloads.join(file_name);
        if destination.exists() {
            fs::remove_file(&destination).map_err(|error| {
                CoreError::Persistence(format!("retrait de {} : {error}", destination.readable()))
            })?;
        }
        let url = format!("{base_url}/{RNNOISE_MODELS_REVISION}/{file_name}");
        let digest = Digest::sha256(pinned.sha256).map_err(deps_error)?;
        let request = DownloadRequest {
            url: &url,
            destination: &destination,
            digest: &digest,
            size: Some(pinned.size),
            max_size: pinned.size,
            accept: None,
        };
        let mut report_transfer = |transfer: nemo_deps::transfer::TransferProgress| {
            let received = done.saturating_add(transfer.received);
            let percent = received.saturating_mul(100) / total.max(1);
            progress(ExecutionProgress::percentage(
                u8::try_from(percent.min(100)).unwrap_or(100),
                format!("Téléchargement du modèle RNNoise {file_name}"),
            ));
        };
        http.download(&request, &mut report_transfer, &cancelled).map_err(deps_error)?;
        done = done.saturating_add(pinned.size);
    }

    // Publication atomique : la fin de l'installation n'est pas coupée.
    let _publishing = nemo_shutdown::protect("installation des modèles RNNoise");
    let staging = store.staging(&lock).map_err(deps_error)?;
    for pinned in pins {
        let file_name = pinned.model.file_name();
        let staged = staging.path().join(file_name);
        nemo_fs::rename_retrying(&downloads.join(file_name), &staged).map_err(|error| {
            CoreError::Persistence(format!("préparation de {file_name} : {error}"))
        })?;
        verify_pinned(staging.path(), pinned).map_err(CoreError::Conflict)?;
    }
    fs::write(staging.path().join("NOTICE.txt"), rnnoise_notice(pins)).map_err(|error| {
        CoreError::Persistence(format!("écriture de la notice RNNoise : {error}"))
    })?;
    let target =
        Target::current().map_or_else(|_| "unknown".to_owned(), |target| target.to_string());
    let source = ReceiptSource {
        kind: "download".to_owned(),
        location: format!(
            "https://github.com/{RNNOISE_MODELS_REPOSITORY}@{RNNOISE_MODELS_REVISION}"
        ),
        digest: None,
    };
    store.publish(&lock, staging, RNNOISE_MODELS_REVISION, &target, source, None).map_err(
        |error| CoreError::Persistence(format!("publication des modèles RNNoise : {error}")),
    )?;
    store.prune(&lock).map_err(deps_error)?;
    let _ = fs::remove_dir_all(&downloads);

    verify_models_in(resources_root, pins)?;
    progress(ExecutionProgress::informational(
        "Modèles RNNoise téléchargés, empreintes vérifiées et installés",
    ));
    Ok(report(resources_root, pins, "downloaded"))
}

fn report(
    resources_root: &Path,
    pins: &[PinnedModel],
    status: &'static str,
) -> RnnoiseModelsReport {
    RnnoiseModelsReport {
        repository: RNNOISE_MODELS_REPOSITORY,
        revision: RNNOISE_MODELS_REVISION,
        directory: rnnoise_models_directory(resources_root),
        models: pins.iter().map(|pinned| pinned.model.as_str()).collect(),
        status,
    }
}

/// Version affichée et consignée d'un modèle RNNoise : dépôt, commit et empreinte.
#[must_use]
pub fn rnnoise_model_version(model: RnnoiseModel) -> String {
    let sha256 = pinned(model).map_or("", |pinned| pinned.sha256);
    format!(
        "{RNNOISE_MODELS_REPOSITORY}@{RNNOISE_MODELS_REVISION} {} sha256:{sha256}",
        model.file_name()
    )
}

mod deep_filter;
pub use deep_filter::{
    DEEP_FILTER_INSTALL_COMMAND, DEEP_FILTER_INSTALL_MANAGED_COMMAND, DEEP_FILTER_SAMPLE_RATE_HZ,
    DeepFilterOrigin, DeepFilterProgram, DeepFilterState, deep_filter_arguments,
    inspect_deep_filter, lease_deep_filter, override_guidance, verify_deep_filter,
};

#[cfg(test)]
mod tests;

/// Remplace le catalogue épinglé du fil courant par des modèles factices
/// `<nom>.rnnn` écrits dans `resources_root`, dont le contenu est `<nom>`.
#[cfg(test)]
pub(crate) fn pin_fake_models(resources_root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let directory = rnnoise_models_directory(resources_root);
    fs::create_dir_all(&directory)?;
    let mut pins = Vec::new();
    for pinned in &PINNED_MODELS {
        let body = pinned.model.as_str().as_bytes();
        fs::write(directory.join(pinned.model.file_name()), body)?;
        let mut hasher =
            nemo_deps::integrity::Hasher::new(nemo_deps::integrity::DigestAlgorithm::Sha256, None)?;
        hasher.update(body);
        let sha256 = hasher.finish();
        pins.push(PinnedModel {
            model: pinned.model,
            size: body.len() as u64,
            sha256: Box::leak(sha256.into_boxed_str()),
        });
    }
    mark_models_managed(resources_root)?;
    TEST_PINS.with(|slot| *slot.borrow_mut() = Some(pins));
    Ok(())
}

/// Écrit le pointeur de version du magasin : les modèles du dossier comptent
/// alors comme installés par Nemo, comme après `nemo deps voice-enhancement install`.
#[cfg(test)]
pub(crate) fn mark_models_managed(resources_root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let pointer = resources_root.join(RNNOISE_STORE_KEY).join("current.json");
    fs::write(pointer, format!("{{\"version\":\"{RNNOISE_MODELS_REVISION}\"}}"))?;
    Ok(())
}
