//! Process adapter: runs reviewer provider CLIs and trusted verification
//! commands as bounded subprocesses, with timeouts, cancellation, output
//! limits, secret redaction, and process-group cleanup.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use vee_core::paths::CanonicalPath as _;
use vee_core::*;

pub fn execute_verification(
    snapshot_id: &str,
    profile_id: &str,
    working_directory: &Path,
    profile: &VerificationProfile,
) -> Result<VerificationRun, String> {
    Ok(execute_verification_capture(snapshot_id, profile_id, working_directory, profile)?.run)
}

pub fn execute_verification_capture(
    snapshot_id: &str,
    profile_id: &str,
    working_directory: &Path,
    profile: &VerificationProfile,
) -> Result<VerificationExecution, String> {
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    if profile.executable.trim().is_empty() || profile.timeout_seconds == 0 {
        return Err("verification executable and positive timeout are required".into());
    }
    let environment =
        resolve_environment_allowlist(&profile.env_allowlist, |name| std::env::var(name).ok())?;
    let executable = resolve_verification_executable(&profile.executable, working_directory)?;
    let executable_digest = digest_file(&executable)?;
    let executable_identity = verification_executable_identity(&profile.executable, &executable);
    let environment_digests = environment
        .iter()
        .map(|(name, value)| (name, digest(value.as_bytes())))
        .collect::<Vec<_>>();
    let command_digest = verification_invocation_digest(
        profile,
        &executable_identity,
        &executable_digest,
        &environment_digests,
    )?;
    let mut command = Command::new(&executable);
    command.args(&profile.args);
    configure_process_group(&mut command);
    let child = command
        .env_clear()
        .envs(platform_environment())
        .envs(environment.iter().cloned())
        .current_dir(working_directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = Program::start(child)
        .map_err(|error| format!("starting verification profile {profile_id}: {error}"))?;
    let limit = profile.output_limit_bytes;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let stdout = Capture::start(stdout, limit);
    let stderr = Capture::start(stderr, limit);
    let started = Instant::now();
    let mut status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break if status.success() {
                VerificationStatus::Passed
            } else {
                VerificationStatus::Failed
            };
        }
        if started.elapsed() >= Duration::from_secs(profile.timeout_seconds) {
            terminate_process_tree(&mut child, &[&stdout.pipe, &stderr.pipe]);
            break VerificationStatus::TimedOut;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let exit_code = child
        .try_wait()
        .ok()
        .flatten()
        .and_then(|status| status.code());
    // Cut output must not count: the missing part may hold the failure.
    if !closed_in_time(&[&stdout.pipe, &stderr.pipe]) && status != VerificationStatus::TimedOut {
        return Err(output_still_open("verification", exit_code));
    }
    let mut stdout = stdout.bytes();
    let mut stderr = stderr.bytes();
    if status == VerificationStatus::Failed
        && is_known_incomplete_verification_output(&stdout, &stderr)
    {
        status = VerificationStatus::Incomplete;
    }
    if stdout.len().saturating_add(stderr.len()) > limit {
        return Err("verification output exceeded configured limit".into());
    }
    if digest_file(&executable)? != executable_digest {
        return Err("verification executable changed while the command was running".into());
    }
    let current_environment =
        resolve_environment_allowlist(&profile.env_allowlist, |name| std::env::var(name).ok())?;
    let current_environment_digests = current_environment
        .iter()
        .map(|(name, value)| (name, digest(value.as_bytes())))
        .collect::<Vec<_>>();
    if current_environment_digests != environment_digests {
        return Err("verification environment changed while the command was running".into());
    }
    redact_output_values(&mut stdout, &environment);
    redact_output_values(&mut stderr, &environment);
    let stdout_digest = digest(&stdout);
    let stderr_digest = digest(&stderr);
    let run_id = digest(
        &serde_json::to_vec(&(
            snapshot_id,
            profile_id,
            &command_digest,
            status,
            exit_code,
            &stdout_digest,
            &stderr_digest,
        ))
        .map_err(|error| error.to_string())?,
    );
    Ok(VerificationExecution {
        run: VerificationRun {
            schema_version: SCHEMA_VERSION,
            run_id,
            snapshot_id: snapshot_id.into(),
            profile_id: profile_id.into(),
            finding_id: None,
            targets: Vec::new(),
            command_digest,
            status,
            exit_code,
            stdout_digest,
            stderr_digest,
            stdout_artifact: None,
            stderr_artifact: None,
        },
        stdout,
        stderr,
    })
}

/// Classify well-known offline dependency-resolution failures as incomplete
/// verification, not failing tests. Markers are deliberately narrow: generic
/// nonzero exits remain test failures, and the raw output remains available.
fn is_known_incomplete_verification_output(stdout: &[u8], stderr: &[u8]) -> bool {
    const MARKERS: [&str; 3] = [
        "module lookup disabled by GOPROXY",
        "module lookup disabled by GOSUMDB",
        "attempting to make an HTTP request, but --offline was specified",
    ];
    MARKERS.iter().any(|marker| {
        stdout
            .windows(marker.len())
            .any(|window| window == marker.as_bytes())
            || stderr
                .windows(marker.len())
                .any(|window| window == marker.as_bytes())
    })
}

/// Fingerprint the configured invocation together with the resolved executable bytes and
/// digests of present allowlisted environment values. Raw environment values are never returned.
pub fn verification_command_digest(
    profile: &VerificationProfile,
    working_directory: &Path,
) -> Result<String, String> {
    let environment =
        resolve_environment_allowlist(&profile.env_allowlist, |name| std::env::var(name).ok())?;
    let executable = resolve_verification_executable(&profile.executable, working_directory)?;
    let executable_digest = digest_file(&executable)?;
    let executable_identity = verification_executable_identity(&profile.executable, &executable);
    let environment_digests = environment
        .iter()
        .map(|(name, value)| (name, digest(value.as_bytes())))
        .collect::<Vec<_>>();
    verification_invocation_digest(
        profile,
        &executable_identity,
        &executable_digest,
        &environment_digests,
    )
}

fn verification_invocation_digest(
    profile: &VerificationProfile,
    executable_identity: &str,
    executable_digest: &str,
    environment_digests: &[(&String, String)],
) -> Result<String, String> {
    Ok(digest(
        &serde_json::to_vec(&(
            "vee-verification-invocation-v2",
            profile,
            executable_identity,
            executable_digest,
            environment_digests,
        ))
        .map_err(|error| error.to_string())?,
    ))
}

fn verification_executable_identity(requested: &str, resolved: &Path) -> String {
    let path = Path::new(requested);
    if path.is_absolute() || path.components().count() > 1 {
        requested.replace('\\', "/")
    } else {
        resolved.to_string_lossy().replace('\\', "/")
    }
}

fn resolve_verification_executable(
    executable: &str,
    working_directory: &Path,
) -> Result<PathBuf, String> {
    resolve_executable_with_path(
        "verification",
        executable,
        working_directory,
        std::env::var_os("PATH"),
    )
}

fn default_verification_search_path() -> std::ffi::OsString {
    #[cfg(unix)]
    {
        "/usr/bin:/bin".into()
    }
    #[cfg(windows)]
    {
        let system_root = std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("WINDIR"))
            .unwrap_or_else(|| r"C:\Windows".into());
        let system32 = PathBuf::from(&system_root).join("System32");
        std::env::join_paths([system32, PathBuf::from(system_root)]).unwrap_or_default()
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::ffi::OsString::new()
    }
}

/// The files that may run as `path`. On Windows a name without an extension
/// runs only with one of the `PATHEXT` extensions, never as itself, so an
/// extensionless shell shim beside `cargo.exe` is not chosen.
fn executable_candidates(path: &Path) -> Vec<PathBuf> {
    #[cfg(windows)]
    if path.extension().is_none() {
        let extensions =
            std::env::var_os("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
        return extensions
            .to_string_lossy()
            .split(';')
            .filter(|extension| !extension.is_empty())
            .map(|extension| {
                let mut candidate = path.as_os_str().to_owned();
                candidate.push(extension);
                PathBuf::from(candidate)
            })
            .collect();
    }
    vec![path.to_path_buf()]
}

/// Resolves `executable` to an absolute path: relative to `working_directory`
/// when it has a path component, otherwise on `path` (the system default when
/// unset). Child processes start with a cleared environment, so bare names must
/// be resolved against this process's search path before spawning. `role`
/// names the executable in errors.
fn resolve_executable_with_path(
    role: &str,
    executable: &str,
    working_directory: &Path,
    path: Option<std::ffi::OsString>,
) -> Result<PathBuf, String> {
    let requested = Path::new(executable);
    let has_path_component = requested.components().count() > 1 || requested.is_absolute();
    let mut candidates = Vec::new();
    if has_path_component {
        let explicit_path = if requested.is_absolute() {
            requested.to_path_buf()
        } else {
            working_directory.join(requested)
        };
        candidates.extend(executable_candidates(&explicit_path));
    } else {
        let search_path = path.unwrap_or_else(default_verification_search_path);
        for directory in std::env::split_paths(&search_path) {
            let directory = if directory.is_absolute() {
                directory
            } else {
                working_directory.join(directory)
            };
            candidates.extend(executable_candidates(&directory.join(requested)));
        }
    }
    if let Some(candidate) = first_executable_candidate(candidates)? {
        let absolute = if candidate.is_absolute() {
            candidate
        } else {
            std::env::current_dir()
                .map_err(|error| error.to_string())?
                .join(candidate)
        };
        if std::fs::symlink_metadata(&absolute)
            .map_err(|error| error.to_string())?
            .file_type()
            .is_symlink()
        {
            // Preserve argv[0] for command-name-dispatching shims such as
            // rustup's `cargo` and `rustc` symlinks. File reads still follow
            // the link, so executable hashing binds the underlying bytes.
            return Ok(absolute);
        }
        return absolute.canonical().map_err(|error| {
            format!(
                "resolving {role} executable {}: {error}",
                absolute.display()
            )
        });
    }
    Err(format!(
        "{role} executable {executable:?} was not found as an executable file"
    ))
}

fn first_executable_candidate(
    candidates: impl IntoIterator<Item = PathBuf>,
) -> Result<Option<PathBuf>, String> {
    for candidate in candidates {
        if candidate.is_file() && is_executable_file(&candidate)? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn is_executable_file(path: &Path) -> Result<bool, String> {
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }
    // Elsewhere any regular file may run; the candidate list already limits
    // Windows to PATHEXT extensions.
    #[cfg(not(unix))]
    {
        Ok(metadata.is_file())
    }
}

fn digest_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|error| {
        format!(
            "reading verification executable {}: {error}",
            path.display()
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(format!("sha256:{digest}"))
}

fn redact_output_values(output: &mut Vec<u8>, environment: &[(String, String)]) {
    let mut values: Vec<&[u8]> = environment
        .iter()
        .map(|(_, value)| value.as_bytes())
        .filter(|value| !value.is_empty())
        .collect();
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    for secret in values {
        let mut redacted = Vec::with_capacity(output.len());
        let mut cursor = 0;
        while cursor < output.len() {
            if output[cursor..].starts_with(secret) {
                redacted.extend_from_slice(b"[REDACTED]");
                cursor += secret.len();
            } else {
                redacted.push(output[cursor]);
                cursor += 1;
            }
        }
        *output = redacted;
    }
}

pub fn execute_provider(request: &ProviderRequest) -> Result<ProviderResult, String> {
    execute_provider_cancellable(request, None)
}

/// Run a provider and fail on a non-zero exit, summarizing its stderr.
pub fn execute_provider_cancellable(
    request: &ProviderRequest,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
) -> Result<ProviderResult, String> {
    let result = execute_provider_reporting_exit(request, cancellation)?;
    if result.exit_code != Some(0) {
        return Err(provider_exit_error(&result, &request.environment));
    }
    Ok(result)
}

/// The error for a provider that exited unsuccessfully: its exit status and a
/// redacted, bounded summary of stderr.
pub fn provider_exit_error(result: &ProviderResult, environment: &[(String, String)]) -> String {
    let mut stderr = result.stderr.clone();
    redact_output_values(&mut stderr, environment);
    let detail = String::from_utf8_lossy(&stderr);
    let detail = detail
        .rsplit_once("Error:")
        .map(|(_, message)| format!("Error:{}", message.trim()))
        .unwrap_or_else(|| {
            if detail.trim().is_empty() {
                String::new()
            } else {
                format!("provider wrote {} bytes of stderr", stderr.len())
            }
        });
    let detail: String = detail.chars().take(2048).collect();
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!("; stderr: {detail}")
    };
    format!(
        "provider exited with {}{detail}",
        result
            .exit_code
            .map_or("signal".into(), |code| code.to_string()),
    )
}

/// Redact configured environment values from provider output.
pub fn redact_provider_output(output: &mut Vec<u8>, environment: &[(String, String)]) {
    redact_output_values(output, environment);
}

/// Starts a provider in its own process group and in an empty directory,
/// which lasts as long as the returned guard.
fn start_provider(request: &ProviderRequest) -> Result<(Program, tempfile::TempDir), String> {
    use std::process::{Command, Stdio};
    if request.executable.trim().is_empty() {
        return Err("provider executable is empty".into());
    }
    if request.kind != ProviderKind::Cli {
        return Err("provider-specific requests must use their adapter".into());
    }
    let executable = resolve_executable_with_path(
        "provider",
        &request.executable,
        &request.working_directory,
        std::env::var_os("PATH"),
    )?;
    let isolated_directory = tempfile::tempdir()
        .map_err(|error| format!("creating provider working directory: {error}"))?;
    let mut command = Command::new(executable);
    command.args(&request.args);
    command.current_dir(isolated_directory.path());
    configure_process_group(&mut command);
    let started = command
        .env_clear()
        .envs(platform_environment())
        .envs(request.environment.iter().cloned())
        // A shell would set PWD to the directory it starts a program in.
        // Without it, Claude Code ignores the MCP tools it is given, so set
        // it to the real working directory, after anything a request passes.
        .env("PWD", isolated_directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = Program::start(started).map_err(|e| format!("starting provider: {e}"))?;
    Ok((child, isolated_directory))
}

/// Run a provider and return its output whatever its exit status, so an adapter
/// can read a failure reason the provider reports on stdout. `exit_code` is
/// `None` when the provider was ended by a signal.
pub fn execute_provider_reporting_exit(
    request: &ProviderRequest,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
) -> Result<ProviderResult, String> {
    use std::{
        io::Write,
        thread,
        time::{Duration, Instant},
    };
    let (mut child, _isolated_directory) = start_provider(request)?;
    let mut input = child.stdin.take().expect("piped stdin");
    let request_input = request.stdin.clone();
    let input = Pipe::start(move || {
        let _ = input.write_all(&request_input);
    });
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let limit = request.output_limit_bytes;
    let stdout = Capture::start(stdout, limit);
    let stderr = Capture::start(stderr, limit);
    let pipes = [&input, &stdout.pipe, &stderr.pipe];
    let started = Instant::now();
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("waiting for provider: {e}"))?
        {
            if !closed_in_time(&[&stdout.pipe, &stderr.pipe]) {
                return Err(output_still_open("provider", status.code()));
            }
            let stdout = stdout.bytes();
            let stderr = stderr.bytes();
            if stdout.len() + stderr.len() > request.output_limit_bytes {
                return Err(format!(
                    "provider output exceeded configured limit (stdout {} bytes, stderr {} bytes, limit {} bytes)",
                    stdout.len(),
                    stderr.len(),
                    request.output_limit_bytes
                ));
            }
            return Ok(ProviderResult {
                stdout,
                stderr,
                exit_code: status.code(),
                usage: None,
                session_tools: None,
            });
        }
        if cancellation.is_some_and(|token| token.is_cancelled()) {
            terminate_process_tree(&mut child, &pipes);
            return Err("provider execution cancelled".into());
        }
        if started.elapsed() >= Duration::from_secs(request.timeout_seconds) {
            terminate_process_tree(&mut child, &pipes);
            return Err("provider timed out".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// What a provider's input gets after a line of its output.
#[derive(Debug, PartialEq, Eq)]
pub enum Turn {
    /// Nothing yet.
    Wait,
    /// These bytes; more may follow.
    Send(Vec<u8>),
    /// These bytes, and then the end of the input.
    SendLast(Vec<u8>),
}

/// Run a provider that is spoken to in turns: `request.stdin` first, then what
/// `next` answers to each line the provider prints. An error of `next` ends
/// the provider at once, so nothing more reaches it.
pub fn execute_provider_in_turns(
    request: &ProviderRequest,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
    next: &mut dyn FnMut(&str) -> Result<Turn, String>,
) -> Result<ProviderResult, String> {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    let (mut child, _isolated_directory) = start_provider(request)?;
    let mut input = child.stdin.take().expect("piped stdin");
    let (to_input, writes) = mpsc::channel::<Vec<u8>>();
    // Dropping the sender ends the thread, and with it the input.
    let input = Pipe::start(move || {
        for bytes in writes {
            if input
                .write_all(&bytes)
                .and_then(|()| input.flush())
                .is_err()
            {
                break;
            }
        }
    });
    let mut to_input = Some(to_input);
    if let Some(sender) = &to_input {
        let _ = sender.send(request.stdin.clone());
    }
    let limit = request.output_limit_bytes;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (to_lines, lines) = mpsc::channel::<Vec<u8>>();
    let stdout = Pipe::start(move || {
        let mut reader = BufReader::new(stdout.take((limit + 1) as u64));
        loop {
            let mut line = Vec::new();
            match reader.read_until(b'\n', &mut line) {
                Ok(read) if read > 0 && to_lines.send(line).is_ok() => {}
                _ => break,
            }
        }
    });
    let stderr = Capture::start(stderr, limit);
    let started = Instant::now();
    let mut output = Vec::new();
    let mut failure = None;
    let mut status = None;
    let mut ended: Option<Instant> = None;
    loop {
        match lines.recv_timeout(Duration::from_millis(20)) {
            Ok(line) => {
                output.extend_from_slice(&line);
                if output.len() > limit {
                    failure = Some(format!(
                        "provider output exceeded configured limit ({limit} bytes)"
                    ));
                    break;
                }
                let (bytes, last) = match next(&String::from_utf8_lossy(&line)) {
                    Ok(Turn::Wait) => continue,
                    Ok(Turn::Send(bytes)) => (bytes, false),
                    Ok(Turn::SendLast(bytes)) => (bytes, true),
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                };
                if let Some(sender) = &to_input {
                    let _ = sender.send(bytes);
                }
                if last {
                    to_input = None;
                }
            }
            // The provider closed its output: every line has been seen.
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        // It ended, and a child of its own may still hold the output open.
        if status.is_none() {
            status = child
                .try_wait()
                .map_err(|error| format!("waiting for provider: {error}"))?;
            ended = status.map(|_| Instant::now());
        }
        if ended.is_some_and(|ended| ended.elapsed() >= PIPE_GRACE) {
            break;
        }
        if cancellation.is_some_and(|token| token.is_cancelled()) {
            failure = Some("provider execution cancelled".into());
            break;
        }
        if ended.is_none() && started.elapsed() >= Duration::from_secs(request.timeout_seconds) {
            failure = Some("provider timed out".into());
            break;
        }
    }
    drop(to_input);
    while failure.is_none() && status.is_none() {
        status = child
            .try_wait()
            .map_err(|error| format!("waiting for provider: {error}"))?;
        if status.is_none() {
            if cancellation.is_some_and(|token| token.is_cancelled()) {
                failure = Some("provider execution cancelled".into());
            } else if started.elapsed() >= Duration::from_secs(request.timeout_seconds) {
                failure = Some("provider timed out".into());
            } else {
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
    drop(lines);
    if let Some(error) = failure {
        // After its end the number of its process group may be someone else's.
        if status.is_none() {
            terminate_process_tree(&mut child, &[&input, &stdout, &stderr.pipe]);
        }
        return Err(error);
    }
    let exit_code = status.and_then(|status| status.code());
    if !closed_in_time(&[&stdout, &stderr.pipe]) {
        return Err(output_still_open("provider", exit_code));
    }
    let stderr = stderr.bytes();
    if output.len() + stderr.len() > limit {
        return Err(format!(
            "provider output exceeded configured limit (stdout {} bytes, stderr {} bytes, limit {limit} bytes)",
            output.len(),
            stderr.len(),
        ));
    }
    Ok(ProviderResult {
        stdout: output,
        stderr,
        exit_code,
        usage: None,
        session_tools: None,
    })
}

/// Variables that Windows programs need to start (`SYSTEMROOT`), find
/// temporary and per-user directories (`TEMP`, `LOCALAPPDATA`, ...), and
/// resolve executables (`PATHEXT`). None carries credentials. Child processes
/// that otherwise start from an empty environment receive these, below any
/// explicitly allowed variables. Empty elsewhere, where `PATH` and `HOME` are
/// enough and are allowed explicitly.
pub const PLATFORM_ENVIRONMENT: &[&str] = if cfg!(windows) {
    &[
        "SYSTEMROOT",
        "SYSTEMDRIVE",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMW6432",
        "COMMONPROGRAMFILES",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ]
} else {
    &[]
};

/// The [`PLATFORM_ENVIRONMENT`] variables this process has, for
/// `Command::envs` right after `env_clear` and before explicitly allowed
/// variables.
/// Spawn a command, retrying briefly while the executable is busy.
///
/// Linux refuses to execute a file that any process still holds open for
/// writing (`ETXTBSY`). That happens when an executable was just written or
/// updated, including when a concurrent `fork` briefly inherits the writer's
/// descriptor. The condition clears within milliseconds.
fn spawn_retrying_busy_executable(
    command: &mut std::process::Command,
) -> std::io::Result<std::process::Child> {
    const ATTEMPTS: u32 = 6;
    let mut attempt = 1;
    loop {
        match command.spawn() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < ATTEMPTS =>
            {
                std::thread::sleep(std::time::Duration::from_millis(25 * u64::from(attempt)));
                attempt += 1;
            }
            result => return result,
        }
    }
}

pub fn platform_environment() -> Vec<(&'static str, std::ffi::OsString)> {
    PLATFORM_ENVIRONMENT
        .iter()
        .filter_map(|name| Some((*name, std::env::var_os(name)?)))
        .collect()
}

/// A started program, with what is needed to stop the programs it starts too:
/// on unix its process group, on Windows a job object.
struct Program {
    child: std::process::Child,
    /// `None` when Windows refused one; then only the program itself is
    /// stopped.
    #[cfg(windows)]
    job: Option<job::Job>,
}

impl Program {
    fn start(command: &mut std::process::Command) -> std::io::Result<Self> {
        let child = spawn_retrying_busy_executable(command)?;
        Ok(Self {
            #[cfg(windows)]
            job: job::Job::of(&child),
            child,
        })
    }
}

impl std::ops::Deref for Program {
    type Target = std::process::Child;

    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

impl std::ops::DerefMut for Program {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };

    /// A job object holding a program and every program it starts.
    ///
    /// Closing it stops nothing: like on unix, what a program leaves running
    /// after it ended by itself is its own matter.
    pub(super) struct Job(OwnedHandle);

    impl Job {
        /// Put `child` into a job of its own. What it starts from now on
        /// belongs to the job; what it started in the instant before does not,
        /// and would go on after a stop.
        pub(super) fn of(child: &std::process::Child) -> Option<Self> {
            // SAFETY: both pointers may be null: default security, no name.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return None;
            }
            // SAFETY: the handle was just created, and nothing else owns it.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
            // SAFETY: both handles are open for as long as this call takes.
            let assigned =
                unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), child.as_raw_handle()) };
            (assigned != 0).then_some(job)
        }

        pub(super) fn stop(&self) {
            // SAFETY: the handle is open for as long as `self` lives.
            unsafe {
                TerminateJobObject(self.0.as_raw_handle(), 1);
            }
        }
    }
}

#[cfg(unix)]
fn configure_process_group(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(not(unix))]
fn configure_process_group(_command: &mut std::process::Command) {}

/// How long Vee waits for the pipes of a program that was stopped or has
/// ended. A child that got away may hold them open for as long as it lives.
const PIPE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// A thread at one of a child's pipes. It is never joined: a pipe that stays
/// open would hold Vee.
struct Pipe {
    /// Closed when the thread ends.
    running: std::sync::mpsc::Receiver<()>,
}

impl Pipe {
    fn start(work: impl FnOnce() + Send + 'static) -> Self {
        let (guard, running) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _guard = guard;
            work();
        });
        Self { running }
    }

    /// Whether the thread ended by `deadline`.
    fn ends_by(&self, deadline: std::time::Instant) -> bool {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        self.running.recv_timeout(left) == Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    }
}

/// What a child printed so far, up to one byte more than the limit.
struct Capture {
    bytes: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    pipe: Pipe,
}

impl Capture {
    fn start(source: impl std::io::Read + Send + 'static, limit: usize) -> Self {
        let bytes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let shared = bytes.clone();
        let pipe = Pipe::start(move || {
            let mut source = std::io::Read::take(source, (limit + 1) as u64);
            let mut chunk = [0; 8192];
            loop {
                match std::io::Read::read(&mut source, &mut chunk) {
                    Ok(0) => break,
                    Ok(read) => shared
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .extend_from_slice(&chunk[..read]),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });
        Self { bytes, pipe }
    }

    fn bytes(&self) -> Vec<u8> {
        std::mem::take(&mut *self.bytes.lock().unwrap_or_else(|error| error.into_inner()))
    }
}

/// Wait until the pipes are closed, at most `PIPE_GRACE` for all of them, and
/// say whether they were.
fn closed_in_time(pipes: &[&Pipe]) -> bool {
    let deadline = std::time::Instant::now() + PIPE_GRACE;
    pipes.iter().all(|pipe| pipe.ends_by(deadline))
}

/// Why the output of a program that has ended is not used.
fn output_still_open(program: &str, exit_code: Option<i32>) -> String {
    let code = exit_code.map_or_else(|| "none".to_owned(), |code| code.to_string());
    format!(
        "the {program} ended (exit code {code}), but a process it started still holds its output open, so the output may be cut; it is not used"
    )
}

/// Stop the child and everything in its process group, and wait for its pipes,
/// at most `PIPE_GRACE`.
///
/// One signal is not enough: on macOS a child that is being forked at that
/// moment does not get it. So the signal is repeated until the pipes are
/// closed. The child itself is waited for last, because its process group's
/// number is not given to anyone else before that.
#[cfg(unix)]
fn terminate_process_tree(child: &mut Program, pipes: &[&Pipe]) {
    let process_group = child.id() as i32;
    let started = std::time::Instant::now();
    let step = std::time::Duration::from_millis(10);
    loop {
        // SAFETY: kill has no preconditions; the group is the child's own.
        unsafe {
            libc::kill(-process_group, libc::SIGKILL);
        }
        std::thread::sleep(step);
        let now = std::time::Instant::now();
        let closed = pipes.iter().all(|pipe| pipe.ends_by(now));
        // A forked child may hold no pipe, so the signal is sent a few times
        // in any case.
        if (closed && started.elapsed() >= 5 * step) || started.elapsed() >= PIPE_GRACE {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Stop the child and, on Windows, everything in its job.
#[cfg(not(unix))]
fn terminate_process_tree(child: &mut Program, pipes: &[&Pipe]) {
    #[cfg(windows)]
    if let Some(job) = &child.job {
        job.stop();
    }
    let _ = child.kill();
    let _ = child.wait();
    closed_in_time(pipes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_verification_lookup_ignores_extensionless_shims() {
        let directory = tempfile::tempdir().unwrap();
        // A shell shim without an extension, as Git for Windows and some
        // toolchains install, must not shadow the real executable.
        std::fs::write(directory.path().join("tool"), "#!/bin/sh\n").unwrap();
        let system_root = std::env::var_os("SYSTEMROOT").unwrap();
        std::fs::copy(
            PathBuf::from(system_root)
                .join("System32")
                .join("where.exe"),
            directory.path().join("tool.exe"),
        )
        .unwrap();
        let resolved = resolve_executable_with_path(
            "verification",
            "tool",
            directory.path(),
            Some(directory.path().as_os_str().to_owned()),
        )
        .unwrap();
        assert_eq!(
            resolved.file_name().unwrap().to_ascii_lowercase(),
            "tool.exe"
        );
    }

    /// #221: tools installed with npm start through a `.cmd` file, so the
    /// program Vee starts is a shell and the tool its child.
    #[cfg(windows)]
    #[test]
    fn stopping_a_program_stops_what_it_started() {
        use std::time::Duration;
        let survives = |with_job: bool| {
            let directory = tempfile::tempdir().unwrap();
            let file = |name: &str| directory.path().join(name);
            let wait = r"%SYSTEMROOT%\System32\ping.exe -n";
            // The tool says that it runs, and two seconds later that it still does.
            std::fs::write(
                file("tool.cmd"),
                format!("@echo 1> \"%~dp0started\"\r\n@{wait} 3 127.0.0.1 >NUL\r\n@echo 1> \"%~dp0survived\"\r\n"),
            )
            .unwrap();
            std::fs::write(
                file("shim.cmd"),
                format!("@start \"\" /B cmd /C \"%~dp0tool.cmd\"\r\n@{wait} 30 127.0.0.1 >NUL\r\n"),
            )
            .unwrap();
            let mut command = std::process::Command::new(file("shim.cmd"));
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let mut program = Program::start(&mut command).unwrap();
            assert!(program.job.is_some());
            if !with_job {
                program.job = None;
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while !file("started").exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the tool never started"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            terminate_process_tree(&mut program, &[]);
            assert!(!file("survived").exists(), "stopped too late to tell");
            std::thread::sleep(Duration::from_secs(5));
            file("survived").exists()
        };
        assert!(
            survives(false),
            "the tool goes on when only its shell is stopped"
        );
        assert!(!survives(true), "the job stops the tool too");
    }

    #[cfg(windows)]
    #[test]
    fn windows_children_receive_the_platform_environment() {
        let mut command = std::process::Command::new("cmd");
        command
            .args(["/C", "echo %SYSTEMROOT%"])
            .env_clear()
            .envs(platform_environment());
        let output = command.output().unwrap();
        let echoed = String::from_utf8_lossy(&output.stdout);
        assert!(!echoed.contains("%SYSTEMROOT%"), "{echoed}");
        assert!(echoed.to_ascii_lowercase().contains("windows"), "{echoed}");
    }

    #[cfg(unix)]
    #[test]
    fn unix_children_receive_no_implicit_environment() {
        let mut command = std::process::Command::new("/usr/bin/env");
        command.env_clear().envs(platform_environment());
        let output = command.output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    }

    #[cfg(unix)]
    #[test]
    fn verification_path_lookup_skips_non_executable_files() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let earlier = directory.path().join("earlier");
        let later = directory.path().join("later");
        std::fs::create_dir_all(&earlier).unwrap();
        std::fs::create_dir_all(&later).unwrap();
        let earlier_candidate = earlier.join("cargo");
        let later_candidate = later.join("cargo");
        std::fs::write(&earlier_candidate, "not executable").unwrap();
        std::fs::set_permissions(&earlier_candidate, std::fs::Permissions::from_mode(0o644))
            .unwrap();
        std::fs::write(&later_candidate, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&later_candidate, std::fs::Permissions::from_mode(0o755)).unwrap();

        let resolved =
            first_executable_candidate([earlier_candidate, later_candidate.clone()]).unwrap();
        assert_eq!(resolved, Some(later_candidate));
    }

    #[cfg(unix)]
    #[test]
    fn verification_executable_uses_platform_default_when_path_is_unset() {
        let directory = tempfile::tempdir().unwrap();
        let resolved =
            resolve_executable_with_path("verification", "sh", directory.path(), None).unwrap();
        assert!(resolved.ends_with("sh"), "resolved {resolved:?}");
        assert!(resolved.is_absolute());
    }

    #[cfg(unix)]
    #[test]
    fn provider_receives_stdin_without_shell_and_enforces_output_bound() {
        let working_dir = tempfile::tempdir().unwrap();
        let ok = ProviderRequest {
            kind: ProviderKind::Cli,
            executable: "/usr/bin/touch".into(),
            args: vec!["provider-relative-file".into()],
            model: None,
            working_directory: working_dir.path().into(),
            stdin: vec![],
            timeout_seconds: 2,
            output_limit_bytes: 4096,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![("VEE_TEST_ALLOWED".into(), "present".into())],
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        };
        let _result = execute_provider(&ok).unwrap();
        assert!(!working_dir.path().join("provider-relative-file").exists());
        let too_small = ProviderRequest {
            kind: ProviderKind::Cli,
            executable: "/bin/echo".into(),
            args: vec!["this output is too large".into()],
            model: None,
            working_directory: ".".into(),
            stdin: vec![],
            output_limit_bytes: 3,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![],
            timeout_seconds: 2,
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        };
        assert!(execute_provider(&too_small)
            .unwrap_err()
            .contains("output exceeded"));
    }

    #[cfg(unix)]
    #[test]
    fn provider_children_see_their_working_directory_in_pwd() {
        // Reviewer CLIs read the working directory from PWD; a cleared
        // environment must still carry it, matching the real directory.
        let request = ProviderRequest {
            kind: ProviderKind::Cli,
            executable: "/bin/sh".into(),
            args: vec!["-c".into(), r#"printf '%s\n' "$PWD"; /bin/pwd -P"#.into()],
            model: None,
            working_directory: ".".into(),
            stdin: vec![],
            timeout_seconds: 5,
            output_limit_bytes: 4096,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![("PWD".into(), "/not/the/working/directory".into())],
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        };
        let result = execute_provider(&request).unwrap();
        let output = String::from_utf8(result.stdout).unwrap();
        let mut lines = output.lines();
        let (pwd, physical) = (lines.next().unwrap(), lines.next().unwrap());
        // The directory is gone once the provider exits, so compare its
        // unique name rather than canonical paths.
        let name = |path: &str| {
            std::path::Path::new(path)
                .file_name()
                .map(|name| name.to_owned())
        };
        assert_ne!(pwd, "/not/the/working/directory", "{output}");
        assert!(name(pwd).is_some(), "{output}");
        assert_eq!(name(pwd), name(physical), "{output}");
    }

    #[cfg(unix)]
    #[test]
    fn relative_provider_executable_resolves_before_working_directory_isolation() {
        use std::os::unix::fs::PermissionsExt;

        let repository = tempfile::tempdir().unwrap();
        let executable = repository.path().join("tools/provider");
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        std::fs::write(&executable, "#!/bin/sh\nprintf provider-ok\n").unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();

        let result = execute_provider(&ProviderRequest {
            kind: ProviderKind::Cli,
            executable: "./tools/provider".into(),
            args: vec![],
            model: None,
            working_directory: repository.path().into(),
            stdin: vec![],
            timeout_seconds: 2,
            output_limit_bytes: 4096,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![],
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        })
        .unwrap();

        assert_eq!(result.stdout, b"provider-ok");
    }

    #[cfg(unix)]
    #[test]
    fn provider_failure_reports_bounded_redacted_stderr() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("provider");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf 'Error: token=%s\\n' \"$API_TOKEN\" >&2\nexit 7\n",
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();

        let error = execute_provider(&ProviderRequest {
            kind: ProviderKind::Cli,
            executable: executable.to_string_lossy().into_owned(),
            args: vec![],
            model: None,
            working_directory: directory.path().into(),
            stdin: vec![],
            timeout_seconds: 2,
            output_limit_bytes: 4096,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![("API_TOKEN".into(), "secret-value".into())],
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        })
        .unwrap_err();

        assert!(error.contains("provider exited with 7"));
        assert!(error.contains("Error:token=[REDACTED]"));
        assert!(!error.contains("secret-value"));
    }

    #[cfg(unix)]
    #[test]
    fn provider_cancellation_terminates_child_process() {
        let cancellation = tokio_util::sync::CancellationToken::new();
        let child_cancellation = cancellation.clone();
        let cancel_thread = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            child_cancellation.cancel();
        });
        let request = ProviderRequest {
            kind: ProviderKind::Cli,
            executable: "/bin/sleep".into(),
            args: vec!["10".into()],
            model: None,
            working_directory: ".".into(),
            stdin: vec![],
            timeout_seconds: 20,
            output_limit_bytes: 128,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![],
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        };
        let error = execute_provider_cancellable(&request, Some(&cancellation)).unwrap_err();
        cancel_thread.join().unwrap();
        assert!(error.contains("cancelled"));
    }

    #[cfg(unix)]
    #[test]
    fn provider_timeout_terminates_descendant_processes() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("provider-child.pid");
        let request = ProviderRequest {
            kind: ProviderKind::Cli,
            executable: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                format!(
                    "sleep 30 >/dev/null 2>&1 & echo $! > '{}'; wait",
                    pid_file.display()
                ),
            ],
            model: None,
            working_directory: ".".into(),
            stdin: vec![],
            timeout_seconds: 1,
            output_limit_bytes: 128,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![],
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        };
        assert!(execute_provider(&request)
            .unwrap_err()
            .contains("timed out"));
        assert_descendant_stopped(&pid_file);
    }

    #[cfg(unix)]
    #[test]
    fn provider_cancellation_terminates_descendant_processes() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("provider-cancelled-child.pid");
        let cancellation = tokio_util::sync::CancellationToken::new();
        let child_cancellation = cancellation.clone();
        let child_pid_file = pid_file.clone();
        let cancel_thread = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !child_pid_file.exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            child_cancellation.cancel();
        });
        let request = ProviderRequest {
            kind: ProviderKind::Cli,
            executable: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                format!(
                    "sleep 30 >/dev/null 2>&1 & echo $! > '{}'; wait",
                    pid_file.display()
                ),
            ],
            model: None,
            working_directory: ".".into(),
            stdin: vec![],
            timeout_seconds: 10,
            output_limit_bytes: 128,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![],
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        };
        assert!(execute_provider_cancellable(&request, Some(&cancellation))
            .unwrap_err()
            .contains("cancelled"));
        cancel_thread.join().unwrap();
        assert_descendant_stopped(&pid_file);
    }

    #[cfg(unix)]
    #[test]
    fn offline_dependency_resolution_failure_is_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let profile = VerificationProfile {
            egress: Default::default(),
            executable: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "printf 'module lookup disabled by GOPROXY\\n' >&2; exit 1".into(),
            ],
            timeout_seconds: 2,
            output_limit_bytes: 256,
            env_allowlist: vec![],
            sarif: None,
        };
        let run = execute_verification("snapshot-1", "tests", dir.path(), &profile).unwrap();
        assert_eq!(run.status, VerificationStatus::Incomplete);
        assert_eq!(run.exit_code, Some(1));
    }

    #[cfg(unix)]
    #[test]
    fn cargo_offline_dependency_download_failure_is_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let profile = VerificationProfile {
            egress: Default::default(),
            executable: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "printf 'attempting to make an HTTP request, but --offline was specified\\n' >&2; exit 101".into(),
            ],
            timeout_seconds: 2,
            output_limit_bytes: 256,
            env_allowlist: vec![],
            sarif: None,
        };
        let run = execute_verification("snapshot-1", "cargo-tests", dir.path(), &profile).unwrap();
        assert_eq!(run.status, VerificationStatus::Incomplete);
        assert_eq!(run.exit_code, Some(101));
    }

    #[cfg(unix)]
    #[test]
    fn verification_uses_only_configured_environment() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("VEE_VERIFICATION_ALLOWED", "yes");
        let profile = VerificationProfile {
            egress: Default::default(),
            executable: "/usr/bin/env".into(),
            args: vec![],
            env_allowlist: vec!["VEE_VERIFICATION_ALLOWED".into()],
            timeout_seconds: 2,
            output_limit_bytes: 1024,
            sarif: None,
        };
        let run = execute_verification("snapshot", "env", dir.path(), &profile).unwrap();
        std::env::remove_var("VEE_VERIFICATION_ALLOWED");
        assert_eq!(run.status, VerificationStatus::Passed);
        assert_eq!(
            run.stdout_digest,
            digest(b"VEE_VERIFICATION_ALLOWED=[REDACTED]\n")
        );
    }

    #[cfg(unix)]
    #[test]
    fn verification_rejects_output_over_limit() {
        let dir = tempfile::tempdir().unwrap();
        let profile = VerificationProfile {
            egress: Default::default(),
            executable: "/bin/sh".into(),
            args: vec!["-c".into(), "printf 123456789".into()],
            timeout_seconds: 2,
            output_limit_bytes: 4,
            env_allowlist: vec![],
            sarif: None,
        };
        assert!(
            execute_verification("snap", "bounded", dir.path(), &profile)
                .unwrap_err()
                .contains("output exceeded")
        );
    }

    #[test]
    fn verification_logs_redact_allowlisted_environment_values_before_hashing() {
        let mut output = b"token=very-secret-value path=/bin".to_vec();
        redact_output_values(
            &mut output,
            &[
                ("API_TOKEN".into(), "very-secret-value".into()),
                ("PATH".into(), "/bin".into()),
            ],
        );
        assert_eq!(output, b"token=[REDACTED] path=[REDACTED]");
    }

    #[cfg(unix)]
    #[test]
    fn verification_times_out_and_binds_limits_into_command_digest() {
        let dir = tempfile::tempdir().unwrap();
        let profile = VerificationProfile {
            egress: Default::default(),
            executable: "/bin/sleep".into(),
            args: vec!["2".into()],
            timeout_seconds: 1,
            output_limit_bytes: 64,
            env_allowlist: vec![],
            sarif: None,
        };
        let run = execute_verification("snapshot", "slow", dir.path(), &profile).unwrap();
        assert_eq!(run.status, VerificationStatus::TimedOut);
        let changed_limit = VerificationProfile {
            egress: Default::default(),
            output_limit_bytes: 65,
            ..profile
        };
        let other = execute_verification("snapshot", "slow", dir.path(), &changed_limit).unwrap();
        assert_ne!(run.command_digest, other.command_digest);
        let local_profile = VerificationProfile {
            egress: ProviderEgress::Local,
            ..changed_limit
        };
        let local = execute_verification("snapshot", "slow", dir.path(), &local_profile).unwrap();
        assert_ne!(other.command_digest, local.command_digest);
    }

    #[cfg(unix)]
    #[test]
    fn verification_command_digest_tracks_executable_and_environment_without_exposing_values() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("verify.sh");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let profile = VerificationProfile {
            egress: Default::default(),
            executable: "./verify.sh".into(),
            args: vec![],
            timeout_seconds: 5,
            output_limit_bytes: 64,
            env_allowlist: vec!["VEE_TEST_SECRET".into()],
            sarif: None,
        };
        let name = "VEE_TEST_SECRET".to_string();
        let executable_digest = digest_file(&executable).unwrap();
        let executable_identity =
            verification_executable_identity(&profile.executable, &executable);
        let first_environment = vec![(&name, digest(b"secret-one"))];
        let second_environment = vec![(&name, digest(b"secret-two"))];
        let first_with_environment = verification_invocation_digest(
            &profile,
            &executable_identity,
            &executable_digest,
            &first_environment,
        )
        .unwrap();
        let second_with_environment = verification_invocation_digest(
            &profile,
            &executable_identity,
            &executable_digest,
            &second_environment,
        )
        .unwrap();
        assert_ne!(first_with_environment, second_with_environment);
        assert!(!first_with_environment.contains("secret-one"));
        let first = verification_command_digest(&profile, dir.path()).unwrap();
        std::fs::write(&executable, "#!/bin/sh\nexit 1\n").unwrap();
        let second = verification_command_digest(&profile, dir.path()).unwrap();
        assert_ne!(first, second);
        assert!(first.starts_with("sha256:"));
        assert!(second.starts_with("sha256:"));
    }

    #[cfg(unix)]
    #[test]
    fn bare_provider_name_resolves_on_the_parent_path_despite_the_cleared_child_environment() {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let provider = bin.path().join("fake-reviewer");
        std::fs::write(&provider, "#!/bin/sh\necho 1.2.3\n").unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
        let working = tempfile::tempdir().unwrap();
        let search_path = std::env::join_paths([Path::new("/nonexistent"), bin.path()]).unwrap();
        let resolved = resolve_executable_with_path(
            "provider",
            "fake-reviewer",
            working.path(),
            Some(search_path.clone()),
        )
        .unwrap();
        assert_eq!(resolved, provider.canonical().unwrap());
        let missing = resolve_executable_with_path(
            "provider",
            "absent-reviewer",
            working.path(),
            Some(search_path),
        )
        .unwrap_err();
        assert!(
            missing.contains("provider executable \"absent-reviewer\" was not found"),
            "{missing}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn verification_timeout_terminates_descendant_processes() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("verification-child.pid");
        let profile = VerificationProfile {
            egress: Default::default(),
            executable: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                format!(
                    "sleep 30 >/dev/null 2>&1 & echo $! > '{}'; wait",
                    pid_file.display()
                ),
            ],
            timeout_seconds: 1,
            output_limit_bytes: 128,
            env_allowlist: vec![],
            sarif: None,
        };
        let run = execute_verification("snapshot", "descendant", dir.path(), &profile).unwrap();
        assert_eq!(run.status, VerificationStatus::TimedOut);
        assert_descendant_stopped(&pid_file);
    }

    #[cfg(unix)]
    fn assert_descendant_stopped(pid_file: &Path) {
        let pid: i32 = std::fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if !process_is_running(pid) {
                return;
            }
            if std::time::Instant::now() >= deadline {
                if process_is_running(pid) {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
                assert!(
                    !process_is_running(pid),
                    "descendant process {pid} survived timeout"
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[cfg(target_os = "linux")]
    fn process_is_running(pid: i32) -> bool {
        // kill(pid, 0) also succeeds for zombies. Containers with a minimal
        // PID 1 may leave killed grandchildren unreaped, even though they
        // cannot execute or retain resources. Read the kernel state so the
        // process-tree termination assertion checks execution, not reaping.
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            if let Some(state) = stat
                .rsplit_once(") ")
                .and_then(|(_, rest)| rest.chars().next())
            {
                return !matches!(state, 'Z' | 'X');
            }
        }
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn process_is_running(pid: i32) -> bool {
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn spawn_waits_for_an_executable_that_is_still_open_for_writing() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("busy.sh");
        let mut writer = std::fs::File::create(&script).unwrap();
        writer.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            std::process::Command::new(&script)
                .spawn()
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::ExecutableFileBusy,
            "the open writer makes the script busy"
        );
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(40));
            drop(writer);
        });
        let mut child =
            spawn_retrying_busy_executable(&mut std::process::Command::new(&script)).unwrap();
        assert!(child.wait().unwrap().success());
        release.join().unwrap();
    }

    #[cfg(unix)]
    fn shell_request(script: &str) -> ProviderRequest {
        ProviderRequest {
            kind: ProviderKind::Cli,
            executable: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            model: None,
            working_directory: ".".into(),
            stdin: b"first\n".to_vec(),
            timeout_seconds: 2,
            output_limit_bytes: 64,
            context_window_tokens: None,
            max_output_tokens: None,
            environment: vec![],
            reasoning_effort: None,
            sample: None,
            exploration: None,
            web_search: false,
            mcp_servers: Vec::new(),
            unchecked_session_allowed: false,
        }
    }

    #[cfg(unix)]
    fn in_turns(
        script: &str,
        cancellation: Option<&tokio_util::sync::CancellationToken>,
        next: &mut dyn FnMut(&str) -> Result<Turn, String>,
    ) -> Result<ProviderResult, String> {
        let request = shell_request(script);
        execute_provider_in_turns(&request, cancellation, next)
    }

    /// Each answer goes in only after the line it belongs to, and the last one
    /// ends the input.
    #[cfg(unix)]
    #[test]
    fn a_provider_in_turns_gets_each_answer_and_then_the_end_of_its_input() {
        let script = "read a; echo \"got $a\"; read b; echo \"got $b\"; echo \"rest: $(cat)\"";
        let mut seen = Vec::new();
        let result = in_turns(script, None, &mut |line| {
            seen.push(line.to_owned());
            Ok(match line {
                "got first\n" => Turn::Send(b"second\n".to_vec()),
                "got second\n" => Turn::SendLast(b"third".to_vec()),
                _ => Turn::Wait,
            })
        })
        .unwrap();
        assert_eq!(seen, ["got first\n", "got second\n", "rest: third\n"]);
        assert_eq!(result.stdout, seen.concat().into_bytes());
        assert_eq!(result.exit_code, Some(0));
    }

    /// The limits hold in every phase: while the provider prints, while it is
    /// silent, and when it has closed its output and does not end.
    #[cfg(unix)]
    #[test]
    fn a_provider_in_turns_is_stopped_at_every_limit() {
        for (script, reason) in [
            // One long line, and many short ones.
            ("printf '%0200d\\n' 0; sleep 30", "output exceeded"),
            ("while :; do echo more; done", "output exceeded"),
            ("printf '%0200d' 0 >&2", "output exceeded"),
            ("sleep 30", "timed out"),
            ("exec >&- 2>&-; sleep 30", "timed out"),
        ] {
            let started = std::time::Instant::now();
            let error = in_turns(script, None, &mut |_| Ok(Turn::Wait)).unwrap_err();
            assert!(error.contains(reason), "{script}: {error}");
            assert!(started.elapsed().as_secs() < 20, "{script} was not stopped");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_provider_in_turns_can_be_cancelled_before_and_after_it_closed_its_output() {
        for script in ["sleep 30", "exec >&- 2>&-; sleep 30"] {
            let token = tokio_util::sync::CancellationToken::new();
            let later = token.clone();
            let cancel = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(500));
                later.cancel();
            });
            let error = in_turns(script, Some(&token), &mut |_| Ok(Turn::Wait)).unwrap_err();
            cancel.join().unwrap();
            assert!(error.contains("cancelled"), "{script}: {error}");
        }
    }

    /// What `next` refuses ends the provider: nothing more reaches it.
    #[cfg(unix)]
    #[test]
    fn a_refused_turn_ends_the_provider() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("got-more");
        let script = format!("read a; echo hi; read b && touch '{}'", marker.display());
        let error = in_turns(&script, None, &mut |_| Err("not this one".into())).unwrap_err();
        assert_eq!(error, "not this one");
        assert!(!marker.exists());
    }

    /// A child in a session of its own: no signal to the provider's process
    /// group reaches it, and it holds the provider's output open.
    #[cfg(unix)]
    const A_CHILD_THAT_GETS_AWAY: &str =
        "perl -MPOSIX -e 'POSIX::setsid(); sleep 12' & echo started";

    #[cfg(unix)]
    fn verification_profile(script: &str) -> VerificationProfile {
        VerificationProfile {
            egress: Default::default(),
            executable: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            env_allowlist: Vec::new(),
            timeout_seconds: 1,
            output_limit_bytes: 1024,
            sarif: None,
        }
    }

    /// Vee waits only a short time for the output of a program that was
    /// stopped or has ended, whoever still holds it open.
    #[cfg(unix)]
    #[test]
    fn a_child_that_gets_away_does_not_hold_vee() {
        type Run = fn(&str) -> Result<String, String>;
        let in_one_go: Run = |script| {
            let result = execute_provider_cancellable(&shell_request(script), None)?;
            Ok(String::from_utf8(result.stdout).unwrap())
        };
        let turns: Run = |script| {
            let result = in_turns(script, None, &mut |_| Ok(Turn::Wait))?;
            Ok(String::from_utf8(result.stdout).unwrap())
        };
        let verification: Run = |script| {
            let directory = tempfile::tempdir().unwrap();
            let profile = verification_profile(script);
            let done =
                execute_verification_capture("snapshot", "profile", directory.path(), &profile)?;
            let stdout = String::from_utf8_lossy(&done.stdout);
            Ok(format!("{:?} {stdout}", done.run.status))
        };
        let ends = A_CHILD_THAT_GETS_AWAY.to_owned();
        let hangs = format!("{A_CHILD_THAT_GETS_AWAY}; sleep 12");
        std::thread::scope(|scope| {
            for (name, run, script, expected) in [
                ("one go, stopped", in_one_go, &hangs, "timed out"),
                ("one go, ended", in_one_go, &ends, "may be cut"),
                ("in turns, stopped", turns, &hangs, "timed out"),
                ("in turns, ended", turns, &ends, "may be cut"),
                (
                    "verification, stopped",
                    verification,
                    &hangs,
                    "TimedOut started",
                ),
                ("verification, ended", verification, &ends, "may be cut"),
            ] {
                scope.spawn(move || {
                    let started = std::time::Instant::now();
                    let result = run(script).unwrap_or_else(|error| error);
                    let took = started.elapsed().as_secs_f32();
                    assert!(result.contains(expected), "{name}: {result}");
                    assert!(took < 8.0, "{name}: held for {took:.1} s");
                });
            }
        });
    }

    /// The rest of the output comes from a child after the program ended with
    /// success. The first part alone is a valid, shorter answer: it must not
    /// be taken for the whole one.
    #[cfg(unix)]
    const HALF_AN_ANSWER: &str = "perl -MPOSIX -e 'POSIX::setsid(); sleep 5; print qq(and a finding\\n)' & echo 'no findings'; exit 0";

    #[cfg(unix)]
    #[test]
    fn a_cut_answer_of_a_provider_is_an_error() {
        let request = shell_request(HALF_AN_ANSWER);
        let in_one_go = execute_provider_cancellable(&request, None).unwrap_err();
        assert!(in_one_go.contains("(exit code 0)"), "{in_one_go}");
        assert!(in_one_go.contains("not used"), "{in_one_go}");

        let in_turns = in_turns(HALF_AN_ANSWER, None, &mut |_| Ok(Turn::Wait)).unwrap_err();
        assert_eq!(in_turns, in_one_go);
    }

    #[cfg(unix)]
    #[test]
    fn a_verification_with_cut_output_does_not_pass() {
        let directory = tempfile::tempdir().unwrap();
        let mut profile = verification_profile(HALF_AN_ANSWER);
        // Not the time limit: the program ends at once.
        profile.timeout_seconds = 30;
        let error =
            execute_verification("snapshot", "profile", directory.path(), &profile).unwrap_err();
        assert!(
            error.contains("verification ended (exit code 0)"),
            "{error}"
        );
        assert!(error.contains("not used"), "{error}");
    }

    /// A child that closes the output in time does not disturb: the answer is
    /// whole.
    #[cfg(unix)]
    #[test]
    fn an_answer_that_is_whole_in_time_counts() {
        let script = "(sleep 1; echo second) & echo first";
        let result = in_turns(script, None, &mut |_| Ok(Turn::Wait)).unwrap();
        assert_eq!(result.stdout, b"first\nsecond\n");
        let result = execute_provider_cancellable(&shell_request(script), None).unwrap();
        assert_eq!(result.stdout, b"first\nsecond\n");
    }
}
