//! The local capturer: `loom kit capture` as a process on this machine, in the run's clone (spec
//! §10.8). The capture's logic is the same as in the container; only the sandbox is missing, as
//! with P03's `LocalLauncher` (R-p). For the fake loop and the tests.

use std::path::PathBuf;
use std::process::Stdio;

use tokio::process::Command;
use tokio::time::timeout;

use super::{
    Capture, CaptureError, CaptureSpec, Capturer, check_spec, command_args, make_out, read,
    stderr_head,
};

/// The variables a local capture keeps: what git needs to start and find its own files. No
/// credential, no proxy (spec §10.2: no environment).
const KEPT: [&str; 11] = [
    "PATH",
    "HOME",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "SYSTEMROOT",
    "USERPROFILE",
    "TEMP",
    "TMP",
    "PATHEXT",
    // Coverage builds only: without it an instrumented `loom` writes its profile into the clone,
    // where the slicer's finish (which still reads the clone) finds a stray file. A path, not a
    // secret; drop it once C7 stops reading the clone.
    "LLVM_PROFILE_FILE",
];

/// Runs `program kit capture …` as a local process, in the run's clone, with only the variables
/// of `KEPT` from Loom's environment.
#[derive(Debug, Clone)]
pub struct LocalCapturer {
    program: PathBuf,
}

impl LocalCapturer {
    /// A capturer that runs the `loom` binary at `program`.
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }
}

impl Capturer for LocalCapturer {
    /// Makes the capture folder, runs the command within `spec.limits.timeout` (past it, the
    /// process is killed) and reads the folder.
    async fn capture(&self, spec: &CaptureSpec<'_>) -> Result<Capture, CaptureError> {
        check_spec(spec)?;
        make_out(&spec.out)?;
        let out = spec.out.to_string_lossy().into_owned();
        let mut command = Command::new(&self.program);
        command
            .args(command_args(spec, &out))
            .current_dir(spec.work.mount_source())
            .env_clear()
            .envs(
                KEPT.iter()
                    .filter_map(|&name| Some((name, std::env::var_os(name)?))),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let ran = timeout(spec.limits.timeout, command.output())
            .await
            .map_err(|_| CaptureError::Timeout(spec.limits.timeout))?
            .map_err(|source| CaptureError::Io {
                what: "run",
                path: self.program.clone(),
                source,
            })?;
        if !ran.status.success() {
            return Err(CaptureError::Failed {
                code: ran.status.code(),
                stderr: stderr_head(&ran.stderr),
            });
        }
        read(&spec.out, spec.run, &spec.base, &spec.limits)
    }
}
