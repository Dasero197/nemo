//! Compilation d'une ressource depuis une source épinglée.

use super::managed::{create_dir, install_executable, remove_download};
use super::*;

impl<'a> Installer<'a> {
    pub(super) fn source_build(
        &self,
        id: ResourceId,
        build: &SourceBuild,
        lock: &ResourceLock,
        run: &mut Run<'_>,
    ) -> Result<Installed> {
        let digest = Digest::sha256(build.sha256)?;
        let archive = self.fetch(id, build.url, &digest, None, lock, run)?;
        let work = self.store.work_directory(lock)?;
        let sources = work.path().join("src");
        let output_dir = work.path().join("build");
        create_dir(&sources)?;
        extract(&archive, build.format, &sources, self.limits)?;
        let root = sources.join(crate::archive::safe_relative_path(build.root)?);
        if !std::fs::symlink_metadata(&root).is_ok_and(|metadata| metadata.is_dir()) {
            return Err(DepsError::new(
                ErrorKind::InvalidArchive,
                format!("dossier source {} absent de l'archive", build.root),
            ));
        }
        let jobs = std::thread::available_parallelism()
            .map(std::num::NonZero::get)
            .unwrap_or(2)
            .to_string();
        for step in build.steps {
            let command =
                self.build_command(step, &root, &output_dir, &jobs).current_dir(work.path());
            self.run_command(id, &command, run)?;
        }
        let produced = output_dir.join(crate::archive::safe_relative_path(build.output)?);
        let staging = self.store.staging(lock)?;
        let entry_point = format!("bin/{}", build.file_name);
        install_executable(&produced, &staging.path().join(&entry_point))?;
        self.check_entry_point(id, &staging.path().join(&entry_point))?;
        let installed = self.store.publish(
            lock,
            staging,
            build.version.trim_start_matches('v'),
            &self.inspector.environment().target.to_string(),
            ReceiptSource {
                kind: "build".to_owned(),
                location: format!("{}#{}", build.url, build.commit),
                digest: Some(digest.to_string()),
            },
            Some(&entry_point),
        )?;
        remove_download(&archive);
        Ok(installed)
    }

    fn build_command(
        &self,
        step: &BuildStep,
        source: &Path,
        build: &Path,
        jobs: &str,
    ) -> CommandSpec {
        // Le programme est résolu comme une ressource du catalogue (version
        // gérée, binaire explicite ou PATH) quand il en est une.
        let program = find_by_executable(step.program)
            .and_then(|spec| self.inspector.locate(spec.id))
            .map_or_else(|| PathBuf::from(step.program), |located| located.program);
        let args = step.args.iter().map(|argument| {
            argument
                .replace("{source}", &source.to_string_lossy())
                .replace("{build}", &build.to_string_lossy())
                .replace("{jobs}", jobs)
        });
        CommandSpec::new(program.into_os_string()).args(args)
    }
}
