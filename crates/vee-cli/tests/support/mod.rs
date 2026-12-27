//! Shared helpers for the `vee` integration tests.

use std::path::PathBuf;
use std::process::Command;

/// A private per-user config that only vouches for the test's own checkout
/// (`trusted_base: working-tree`): the test repositories have no remote to
/// trust. `tests/trusted_config.rs` covers what happens without it.
#[allow(dead_code)]
pub fn private_user_config() -> PathBuf {
    static DIRECTORY: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let directory = tempfile::tempdir().unwrap();
            std::fs::write(
                directory.path().join("config.yaml"),
                "version: 1\ntrusted_base: working-tree\n",
            )
            .unwrap();
            directory
        })
        .path()
        .join("config.yaml")
}

/// Remove developer-specific overrides from this test process: the per-user
/// provider config points at [`private_user_config`] and an inherited
/// `VEE_OFFLINE` is dropped. Call it before using application code in-process
/// so that code agrees with the `vee` subprocesses on configuration digests.
#[allow(dead_code)] // Not every test binary runs application code in-process.
pub fn isolate_process_environment() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::env::set_var("VEE_CONFIG", private_user_config());
        std::env::remove_var("VEE_OFFLINE");
    });
}

/// The `vee` binary with no developer-specific overrides (see
/// [`isolate_process_environment`]), so a developer's own configuration cannot
/// change test results. `VEE_RUST_ANALYZER` and `VEE_TSSERVER` stay inherited
/// because they only locate analyzer tools. Tests that need a user config set
/// `VEE_CONFIG` on the returned command.
#[allow(dead_code)]
pub fn vee() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vee"));
    command
        .env("VEE_CONFIG", private_user_config())
        .env_remove("VEE_OFFLINE");
    command
}

/// [`vee`] with a user config that allows applying approved patches without
/// a terminal, as an owner may set up for automation.
#[allow(dead_code)]
pub fn vee_applying_without_terminal() -> Command {
    static DIRECTORY: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let config = DIRECTORY
        .get_or_init(|| {
            let directory = tempfile::tempdir().unwrap();
            std::fs::write(
                directory.path().join("config.yaml"),
                "version: 1\ntrusted_base: working-tree\npatches: { allow_noninteractive_apply: true }\n",
            )
            .unwrap();
            directory
        })
        .path()
        .join("config.yaml");
    let mut command = vee();
    command.env("VEE_CONFIG", config);
    command
}

/// A per-user config that trusts what is committed on `main`, for
/// `vee mcp serve`, which does not accept `trusted_base: working-tree`.
#[allow(dead_code)]
pub fn user_config_trusting_main() -> PathBuf {
    static DIRECTORY: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let directory = tempfile::tempdir().unwrap();
            std::fs::write(
                directory.path().join("config.yaml"),
                "version: 1\ntrusted_base: { ref: main }\n",
            )
            .unwrap();
            directory
        })
        .path()
        .join("config.yaml")
}
