//! A throwaway PostgreSQL in Docker or Podman for the tests (decision 0028).
//!
//! `cargo xtask db up` starts `postgres:18` (pinned by digest under `[images]` in
//! `gate/tools.toml`) on a free loopback port and prints the `LOOM_TEST_DATABASE_URL` for it;
//! `cargo xtask db down` removes every container the helper started, which it finds by the label
//! [`LABEL`]. The `test` and `coverage` parts of the gate call [`database_url`]: when the variable
//! is set (CI) they use it, otherwise they start a container that the returned [`Ephemeral`]
//! removes when it is dropped, also after a failure.
//!
//! The runtime chooses the host port (`-p 127.0.0.1::5432`), so a port that Windows reserves or
//! another program uses is never in the way, and nothing but this machine can connect.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::process::CargoCommand;
use crate::tools::load_image;

/// The variable the tests read the database URL from.
pub const URL_VARIABLE: &str = "LOOM_TEST_DATABASE_URL";

/// The label of every container the helper starts; `down` removes exactly these.
pub const LABEL: &str = "loom.xtask=db";

/// How long `up` waits for the database, and how often it asks.
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const READY_INTERVAL: Duration = Duration::from_millis(250);

/// Why the database could not be started or removed.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// Neither Docker nor Podman is on the `PATH`.
    #[error(
        "no container runtime: neither `docker` nor `podman` is on the PATH; install one, or set \
         {URL_VARIABLE} to the URL of a PostgreSQL that tests may fill with throwaway databases"
    )]
    NoRuntime,
    /// A runtime command did not start or did not succeed.
    #[error("`{command}` failed: {detail}")]
    Command {
        /// The command as typed.
        command: String,
        /// The exit status and stderr, or why it did not start.
        detail: String,
    },
    /// `port` answered with something that has no port in it.
    #[error("cannot read the host port from {output:?}")]
    Port {
        /// What the runtime wrote.
        output: String,
    },
    /// The database did not accept connections in time; its container was removed.
    #[error("the database was not ready after 30 s; its container was removed")]
    NotReady,
    /// The pinned image could not be read from `gate/tools.toml`.
    #[error(transparent)]
    Image(Box<crate::Error>),
}

/// The container runtime to use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Runtime {
    /// `docker`.
    Docker,
    /// `podman`.
    Podman,
}

impl Runtime {
    /// The program that is run.
    #[must_use]
    pub const fn program(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }

    /// The runtime on the `PATH`: Docker if there is one, else Podman.
    ///
    /// # Errors
    ///
    /// [`DbError::NoRuntime`] when there is neither.
    pub fn detect() -> Result<Self, DbError> {
        Self::detect_in(std::env::var_os("PATH").as_deref())
    }

    /// [`Runtime::detect`] on the search path `path` instead of the `PATH`.
    fn detect_in(path: Option<&OsStr>) -> Result<Self, DbError> {
        let cwd = std::env::current_dir().unwrap_or_default();
        [Self::Docker, Self::Podman]
            .into_iter()
            .find(|runtime| which::which_in(runtime.program(), path, &cwd).is_ok())
            .ok_or(DbError::NoRuntime)
    }
}

/// A started container. It is removed when this is dropped, unless [`Ephemeral::into_url`] kept it.
#[derive(Debug)]
pub struct Ephemeral {
    runtime: Runtime,
    id: String,
    url: String,
    keep: bool,
}

impl Ephemeral {
    /// The URL of the database, `postgres://postgres@127.0.0.1:<port>/postgres`.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The URL, leaving the container running: `db up` hands it to a person, who runs `db down`.
    #[must_use]
    pub fn into_url(mut self) -> String {
        self.keep = true;
        std::mem::take(&mut self.url)
    }
}

impl Drop for Ephemeral {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        if let Err(error) = run_runtime(self.runtime, &["rm", "-f", &self.id]) {
            tracing::warn!(%error, id = %self.id, "could not remove the throwaway database");
        }
    }
}

/// The arguments of `<runtime> run` that start the database from `image`. The port is published
/// on loopback only, and the runtime picks the free host port.
fn run_args(image: &str) -> Vec<String> {
    [
        "run",
        "-d",
        "--rm",
        "-p",
        "127.0.0.1::5432",
        "--label",
        LABEL,
        "-e",
        "POSTGRES_HOST_AUTH_METHOD=trust",
        image,
    ]
    .map(str::to_owned)
    .to_vec()
}

/// The URL for the first line of `docker port` output, such as `127.0.0.1:49153` or
/// `0.0.0.0:49153` (a second line for IPv6 is ignored). The host is always loopback.
fn url_from_port_output(output: &str) -> Result<String, DbError> {
    let port = output
        .lines()
        .next()
        .and_then(|line| line.trim().rsplit_once(':'))
        .map(|(_, port)| port)
        .filter(|port| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| DbError::Port {
            output: output.to_owned(),
        })?;
    Ok(format!("postgres://postgres@127.0.0.1:{port}/postgres"))
}

/// Runs `<runtime> <args>` and returns its stdout.
fn run_runtime(runtime: Runtime, args: &[&str]) -> Result<String, DbError> {
    let command = || {
        std::iter::once(runtime.program())
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let output = Command::new(runtime.program())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| DbError::Command {
            command: command(),
            detail: error.to_string(),
        })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(DbError::Command {
        command: command(),
        detail: match output.status.code() {
            Some(code) => format!("exited with status {code}: {}", stderr.trim()),
            None => format!("ended by a signal: {}", stderr.trim()),
        },
    })
}

/// Starts the database from `image` and waits until it accepts connections.
///
/// # Errors
///
/// Fails when the runtime fails, or with [`DbError::NotReady`] after 30 s; the container is
/// removed in both cases.
pub fn up(runtime: Runtime, image: &str) -> Result<Ephemeral, DbError> {
    let args = run_args(image);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let id = run_runtime(runtime, &args)?.trim().to_owned();
    // From here the guard removes the container on every way out.
    let mut started = Ephemeral {
        runtime,
        id,
        url: String::new(),
        keep: false,
    };
    let port = run_runtime(runtime, &["port", &started.id, "5432/tcp"])?;
    started.url = url_from_port_output(&port)?;
    wait_ready(&started)?;
    Ok(started)
}

/// Asks `pg_isready` over TCP inside the container: the image first runs a temporary server that
/// listens on a socket only, which a socket check would take for the real one.
fn wait_ready(db: &Ephemeral) -> Result<(), DbError> {
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        let ready = run_runtime(
            db.runtime,
            &[
                "exec",
                &db.id,
                "pg_isready",
                "-h",
                "127.0.0.1",
                "-U",
                "postgres",
            ],
        );
        if ready.is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(DbError::NotReady);
        }
        std::thread::sleep(READY_INTERVAL);
    }
}

/// Removes every container with the label [`LABEL`] and returns how many there were.
///
/// # Errors
///
/// Fails when the runtime fails.
pub fn down(runtime: Runtime) -> Result<usize, DbError> {
    let filter = format!("label={LABEL}");
    let listed = run_runtime(runtime, &["ps", "-aq", "--filter", &filter])?;
    let ids: Vec<&str> = listed.split_whitespace().collect();
    if ids.is_empty() {
        return Ok(0);
    }
    let mut args = vec!["rm", "-f"];
    args.extend(&ids);
    run_runtime(runtime, &args)?;
    Ok(ids.len())
}

/// The database the tests use: [`URL_VARIABLE`] when it is set (and no guard), else a started
/// container's URL and its guard. Keep the guard until the tests are done.
///
/// # Errors
///
/// Fails when the variable is unset and no container can be started, or `gate/tools.toml` has no
/// image.
pub fn database_url(root: &Path) -> Result<(String, Option<Ephemeral>), DbError> {
    if let Some(url) = std::env::var(URL_VARIABLE)
        .ok()
        .filter(|url| !url.is_empty())
    {
        return Ok((url, None));
    }
    let image = load_image(root, "postgres").map_err(|error| DbError::Image(Box::new(error)))?;
    let db = up(Runtime::detect()?, &image)?;
    Ok((db.url().to_owned(), Some(db)))
}

/// The database of the tests of one run: the environment that points the test processes at it,
/// and the guard that removes it. Keep the value until the tests are done.
#[derive(Debug)]
pub struct TestDatabase {
    /// Variables to set on the child commands: [`URL_VARIABLE`] for a database that was started,
    /// nothing when the variable is already set, since the children inherit it.
    pub env: Vec<(String, String)>,
    /// The started container, removed when this is dropped; `None` when the variable was set.
    pub guard: Option<Ephemeral>,
}

/// The [`TestDatabase`] for this run.
///
/// # Errors
///
/// As [`database_url`].
pub fn test_database(root: &Path) -> Result<TestDatabase, DbError> {
    let (url, guard) = database_url(root)?;
    let env = if guard.is_some() {
        vec![(URL_VARIABLE.to_owned(), url)]
    } else {
        Vec::new()
    };
    Ok(TestDatabase { env, guard })
}

/// `commands` with `env` added to the environment of each.
#[must_use]
pub fn with_env(commands: Vec<CargoCommand>, env: &[(String, String)]) -> Vec<CargoCommand> {
    commands
        .into_iter()
        .map(|mut command| {
            command.env.extend(env.iter().cloned());
            command
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder with a fake program for each of `names`, and the search path that holds only it.
    fn path_with(
        names: &[&str],
    ) -> Result<(tempfile::TempDir, std::ffi::OsString), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        for name in names {
            let file = dir.path().join(if cfg!(windows) {
                format!("{name}.exe")
            } else {
                (*name).to_owned()
            });
            std::fs::write(&file, "")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
            }
        }
        let path = std::env::join_paths([dir.path()])?;
        Ok((dir, path))
    }

    #[test]
    fn detect_prefers_docker_then_podman() -> TestResult {
        let (_both, path) = path_with(&["docker", "podman"])?;
        assert_eq!(Runtime::detect_in(Some(&path))?, Runtime::Docker);
        let (_podman, path) = path_with(&["podman"])?;
        assert_eq!(Runtime::detect_in(Some(&path))?, Runtime::Podman);
        let (_none, path) = path_with(&[])?;
        let Err(error) = Runtime::detect_in(Some(&path)) else {
            return Err("a runtime was found on an empty path".into());
        };
        assert!(matches!(error, DbError::NoRuntime));
        let message = error.to_string();
        for word in ["docker", "podman", "LOOM_TEST_DATABASE_URL"] {
            assert!(message.contains(word), "{message}");
        }
        Ok(())
    }

    #[test]
    fn run_args_bind_loopback_only() -> TestResult {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let image = load_image(&root, "postgres")?;
        let args = run_args(&image);
        let has_pair = |a: &str, b: &str| args.windows(2).any(|w| w[0] == a && w[1] == b);
        assert!(has_pair("-p", "127.0.0.1::5432"), "{args:?}");
        assert!(has_pair("--label", "loom.xtask=db"), "{args:?}");
        assert!(
            has_pair("-e", "POSTGRES_HOST_AUTH_METHOD=trust"),
            "{args:?}"
        );
        assert!(args.contains(&"--rm".to_owned()), "{args:?}");
        assert_eq!(args.last(), Some(&image));
        assert!(image.contains("postgres:18@sha256:"), "{image}");
        Ok(())
    }

    #[test]
    fn url_from_port_output_takes_the_first_line() -> Result<(), DbError> {
        let want = "postgres://postgres@127.0.0.1:49153/postgres";
        assert_eq!(url_from_port_output("127.0.0.1:49153\n")?, want);
        assert_eq!(url_from_port_output("0.0.0.0:49153\n[::]:49153\n")?, want);
        assert!(matches!(
            url_from_port_output("nothing\n"),
            Err(DbError::Port { .. })
        ));
        Ok(())
    }

    #[test]
    fn env_is_added_to_every_command() {
        let command = CargoCommand {
            args: vec!["test".to_owned()],
            env: vec![("A".to_owned(), "1".to_owned())],
            env_remove: Vec::new(),
        };
        let env = [("B".to_owned(), "2".to_owned())];
        let out = with_env(vec![command.clone(), command], &env);
        assert!(out.iter().all(|c| c.env.len() == 2 && c.env[1].0 == "B"));
    }
}
