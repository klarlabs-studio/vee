//! The folder of the per-user configuration has to be an absolute path: the
//! XDG base directory specification says to ignore any other value.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod support;

struct Machine {
    directory: tempfile::TempDir,
}

impl Machine {
    /// A machine whose only AI backend is a fake Codex CLI.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let bin = directory.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(directory.path().join("repository")).unwrap();
        let codex = bin.join("codex");
        fs::write(&codex, "#!/bin/sh\necho 'codex-cli 9.9.9'\n").unwrap();
        fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
        let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|directory| directory.join("git"))
            .find(|candidate| candidate.is_file())
            .unwrap();
        symlink(git, bin.join("git")).unwrap();
        let machine = Self { directory };
        assert!(Command::new("git")
            .args(["init", "-q"])
            .current_dir(machine.path("repository"))
            .status()
            .unwrap()
            .success());
        machine
    }

    fn path(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.directory.path().join(relative)
    }

    /// `vee init` writes the user configuration where Vee looks for it.
    fn init(&self, xdg_config_home: Option<&str>, home: &Path) -> Output {
        let mut command = support::vee();
        command
            .current_dir(self.path("repository"))
            .arg("init")
            .env("PATH", self.path("bin"))
            .env("OLLAMA_HOST", "127.0.0.1:9")
            .env("HOME", home)
            .env_remove("VEE_CONFIG")
            .env_remove("XDG_CONFIG_HOME");
        if let Some(value) = xdg_config_home {
            command.env("XDG_CONFIG_HOME", value);
        }
        command.output().unwrap()
    }

    fn in_repository(&self) -> Vec<PathBuf> {
        ["vee", ".config", "settings"]
            .into_iter()
            .map(|name| self.path("repository").join(name))
            .filter(|path| path.exists())
            .collect()
    }
}

#[test]
fn an_empty_or_relative_xdg_config_home_is_ignored() {
    for value in ["", "settings", "./settings"] {
        let machine = Machine::new();
        let output = machine.init(Some(value), &machine.path("home"));
        assert!(
            output.status.success(),
            "{value:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(machine.in_repository(), [] as [PathBuf; 0], "{value:?}");
        assert!(
            machine.path("home/.config/vee/config.yaml").exists(),
            "{value:?}: HOME is used instead"
        );
    }
}

#[test]
fn an_empty_or_relative_home_names_no_location() {
    for value in ["", "settings"] {
        let machine = Machine::new();
        machine.init(None, Path::new(value));
        assert_eq!(machine.in_repository(), [] as [PathBuf; 0], "{value:?}");
    }
}
