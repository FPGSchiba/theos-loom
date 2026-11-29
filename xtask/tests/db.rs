//! `cargo xtask db up` and `down` against a real container runtime (Docker or Podman, as CI has).

use std::error::Error;
use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Output};
use std::time::Duration;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn xtask(args: &[&str]) -> TestResult<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .env_remove("GITHUB_ACTIONS")
        .output()?)
}

/// The runtime that is installed, Docker first, as the helper picks it.
fn runtime() -> TestResult<&'static str> {
    for program in ["docker", "podman"] {
        if which::which(program).is_ok() {
            return Ok(program);
        }
    }
    Err("this test needs docker or podman on the PATH".into())
}

/// The ids of the containers the helper started.
fn labelled(runtime: &str) -> TestResult<String> {
    let output = Command::new(runtime)
        .args(["ps", "-aq", "--filter", "label=loom.xtask=db"])
        .output()?;
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

#[test]
fn up_then_down() -> TestResult {
    let runtime = runtime()?;
    let up = xtask(&["db", "up"])?;
    let stdout = String::from_utf8(up.stdout.clone())?;
    // `down` runs before the assertions, so a failure does not leave the container behind.
    let result = (|| -> TestResult {
        assert!(
            up.status.success(),
            "{stdout}{}",
            String::from_utf8_lossy(&up.stderr)
        );
        let url = stdout
            .lines()
            .find_map(|line| line.strip_prefix("LOOM_TEST_DATABASE_URL="))
            .ok_or_else(|| format!("no LOOM_TEST_DATABASE_URL line in {stdout:?}"))?;
        let address = url
            .strip_prefix("postgres://postgres@")
            .and_then(|rest| rest.split('/').next())
            .ok_or_else(|| format!("not the expected URL: {url}"))?;
        assert!(address.starts_with("127.0.0.1:"), "{url}");
        let socket: SocketAddr = address.parse()?;
        TcpStream::connect_timeout(&socket, Duration::from_secs(5))?;
        assert!(
            !labelled(runtime)?.is_empty(),
            "the container is not labelled"
        );
        Ok(())
    })();
    let down = xtask(&["db", "down"])?;
    assert!(
        down.status.success(),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    result?;
    assert_eq!(labelled(runtime)?, "", "down left a container behind");
    Ok(())
}
