//! The decider's socket reaches into a run's rootless container (spec §8 risk 1): a Unix socket
//! the test process creates in a run directory, mounted at `/loom/decider.sock` in P03's pinned
//! test image with `--userns=keep-id`, answers a connection from inside. Linux only (decision
//! 0011); the image is pulled by its pinned digest (decision 0014).
#![cfg(target_os = "linux")]
// Test code throughout.
#![cfg(test)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::process::Command;
use std::thread;

/// P03's test image (`crates/loom-run/tests/support/podman.rs`), pinned by the digest of its
/// multi-arch index.
const TEST_IMAGE: &str = "docker.io/library/debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0";

/// Where a run's container finds the decider's socket.
const CONTAINER_SOCKET: &str = "/loom/decider.sock";

/// The image's `perl-base` speaks Unix sockets: it sends one line and prints the reply line.
const CLIENT: &str = "use IO::Socket::UNIX; \
    my $s = IO::Socket::UNIX->new(Peer => $ARGV[0]) or die \"connect: $!\"; \
    print $s \"ping\\n\"; my $reply = <$s>; print $reply;";

#[test]
fn a_socket_of_the_run_dir_answers_from_inside_a_rootless_container() {
    let run_dir = tempfile::tempdir().expect("tempdir");
    let socket = run_dir.path().join("decider.sock");
    let listener = UnixListener::bind(&socket).expect("bind the socket");
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("a connection");
        let mut line = String::new();
        BufReader::new(&stream)
            .read_line(&mut line)
            .expect("read a line");
        (&stream).write_all(b"pong\n").expect("reply");
        line
    });

    let out = Command::new("podman")
        .args([
            "run",
            "--rm",
            "--userns=keep-id",
            "--network=none",
            "--volume",
            &format!("{}:{CONTAINER_SOCKET}", socket.display()),
            TEST_IMAGE,
            "perl",
            "-e",
            CLIENT,
            CONTAINER_SOCKET,
        ])
        .output()
        .expect("podman runs");

    assert!(
        out.status.success(),
        "the container could not use the socket: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "pong\n");
    assert_eq!(server.join().expect("the server thread"), "ping\n");
}
