//! Détection des chaînes d'outils de compilation (compilateur C++, outils de build).

use super::*;

impl<'a> Inspector<'a> {
    fn xcode_tool(&self, tool: &str) -> Option<PathBuf> {
        let developer = self.env.vars.get("DEVELOPER_DIR").map(PathBuf::from).or_else(|| {
            let output = self.runner.probe(&CommandSpec::new("xcode-select").arg("-p"))?;
            output.success.then(|| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
        })?;
        let candidate = developer.join("usr").join("bin").join(tool);
        candidate.is_file().then_some(candidate)
    }

    fn visual_studio_cpp(&self) -> bool {
        let Some(program_files) = self.env.vars.get("ProgramFiles(x86)") else {
            return false;
        };
        let vswhere = PathBuf::from(program_files)
            .join("Microsoft Visual Studio")
            .join("Installer")
            .join("vswhere.exe");
        self.runner
            .probe(&CommandSpec::new(vswhere).args([
                "-latest",
                "-products",
                "*",
                "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                "-property",
                "installationPath",
            ]))
            .is_some_and(|output| output.success && !output.stdout.is_empty())
    }

    fn toolchain(&self, present: bool, detail: &str) -> ResourceState {
        if present {
            ResourceState::Present {
                origin: Origin::Toolchain,
                program: None,
                detail: detail.to_owned(),
            }
        } else {
            ResourceState::Missing
        }
    }

    pub(super) fn observe_cpp(&self) -> ResourceState {
        match self.env.target.os {
            Os::Linux => {
                let found = ["c++", "g++", "clang++"]
                    .into_iter()
                    .find(|name| self.probe_ok(*name, &["--version"]));
                self.toolchain(found.is_some(), found.unwrap_or_default())
            }
            Os::Macos => {
                let present = self
                    .xcode_tool("clang++")
                    .is_some_and(|tool| self.probe_ok(tool, &["--version"]));
                self.toolchain(present, "Xcode Command Line Tools")
            }
            Os::Windows => {
                self.toolchain(self.visual_studio_cpp(), "Visual Studio Build Tools (C++ x64)")
            }
        }
    }

    pub(super) fn observe_build_tools(&self) -> ResourceState {
        match self.env.target.os {
            Os::Linux => self.toolchain(self.probe_ok("make", &["--version"]), "make"),
            Os::Macos => {
                // BSD make des Xcode Command Line Tools ne connaît pas --version.
                let present = self.xcode_tool("make").is_some_and(|tool| {
                    self.probe_ok(tool.clone(), &["--version"])
                        || self.probe_ok(tool, &["-V", ".MAKE.VERSION"])
                });
                self.toolchain(present, "make (Xcode)")
            }
            Os::Windows => {
                self.toolchain(self.visual_studio_cpp(), "MSBuild (Visual Studio Build Tools)")
            }
        }
    }
}
