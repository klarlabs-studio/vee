//! Where `vee` looks for the per-user configuration, as the README says it.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;

mod support;

/// Run `vee init` on a machine whose only AI backend is a fake Codex CLI, so
/// that it writes the user configuration, and return that machine's folder.
fn init_with(configure: impl Fn(&mut Command, &Path)) -> tempfile::TempDir {
    let machine = tempfile::tempdir().unwrap();
    let bin = machine.path().join("bin");
    let repository = machine.path().join("repository");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&repository).unwrap();
    let codex = bin.join("codex");
    fs::write(&codex, "#!/bin/sh\necho 'codex-cli 9.9.9'\n").unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    symlink(git, bin.join("git")).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repository)
        .status()
        .unwrap()
        .success());

    let mut command = support::vee();
    command
        .current_dir(&repository)
        .arg("init")
        .env("PATH", &bin)
        .env("OLLAMA_HOST", "127.0.0.1:9")
        .env("HOME", machine.path().join("home"))
        .env_remove("VEE_CONFIG")
        .env_remove("XDG_CONFIG_HOME");
    configure(&mut command, machine.path());
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    machine
}

const IN_HOME: &str = "home/.config/vee/config.yaml";
const IN_XDG: &str = "xdg/vee/config.yaml";
const NAMED: &str = "named.yaml";

fn written(machine: &tempfile::TempDir) -> Vec<&'static str> {
    [IN_HOME, IN_XDG, NAMED]
        .into_iter()
        .filter(|path| machine.path().join(path).exists())
        .collect()
}

#[test]
fn home_is_used_when_nothing_else_is_set() {
    assert_eq!(written(&init_with(|_, _| {})), [IN_HOME]);
}

/// A throwaway HOME alone does not isolate a script where XDG_CONFIG_HOME is
/// exported (#204).
#[test]
fn xdg_config_home_goes_before_home() {
    let machine = init_with(|command, machine| {
        command.env("XDG_CONFIG_HOME", machine.join("xdg"));
    });
    assert_eq!(written(&machine), [IN_XDG]);
}

#[test]
fn vee_config_goes_before_both() {
    let machine = init_with(|command, machine| {
        command
            .env("XDG_CONFIG_HOME", machine.join("xdg"))
            .env("VEE_CONFIG", machine.join(NAMED));
    });
    assert_eq!(written(&machine), [NAMED]);
}
