//! Kills a child together with every process it started (Unix only).
//!
//! A child started with [`isolate`] leads a process group of its own, which its children join.
//! A [`GroupKill`] made for it kills that whole group when [`GroupKill::kill`] is called or when
//! it is dropped, unless [`GroupKill::disarm`] was called first. Killing only the child would
//! leave its children (a git's attached auto maintenance: `gc`, `repack`, `pack-objects`)
//! running on.
//!
//! On Windows both are no-ops: only the child itself is killed (`kill_on_drop`, `Child::kill`).
//! Production runs on Linux.

use tokio::process::{Child, Command};

#[cfg(unix)]
use rustix::process::Pid;
/// No process groups on Windows: a guard there is never armed.
#[cfg(not(unix))]
type Pid = std::convert::Infallible;

/// Starts `command`'s child in a process group of its own, led by the child.
pub(crate) fn isolate(command: &mut Command) {
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(not(unix))]
    let _ = command;
}

/// Kills the process group a child leads, on [`GroupKill::kill`] or on drop.
#[derive(Debug)]
pub(crate) struct GroupKill {
    /// The group to kill; `None` once disarmed, or when the child leads no group of its own.
    group: Option<Pid>,
}

impl GroupKill {
    /// A guard for `child`'s group; armed only when `child` leads a group of its own (it was
    /// started with [`isolate`]), so it never kills Loom's own group. Make it before `child`
    /// is waited for, so the group id is known while the pid is certainly the child's.
    pub(crate) fn new(child: &Child) -> Self {
        Self {
            group: own_group(child),
        }
    }

    /// Kills the group with `SIGKILL` and disarms the guard. The child may already be reaped
    /// while a descendant still lives in the group; that is fine, because Linux does not reuse
    /// a pid that is still in use as a live process group id.
    pub(crate) fn kill(&mut self) {
        if let Some(group) = self.group.take() {
            kill_group(group);
        }
    }

    /// Leaves the group alone from now on: the child ended by itself.
    pub(crate) fn disarm(&mut self) {
        self.group = None;
    }
}

impl Drop for GroupKill {
    fn drop(&mut self) {
        self.kill();
    }
}

/// `child`'s pid when it leads a process group of its own.
#[cfg(unix)]
fn own_group(child: &Child) -> Option<Pid> {
    let pid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(Pid::from_raw)?;
    rustix::process::getpgid(Some(pid))
        .is_ok_and(|group| group == pid)
        .then_some(pid)
}

#[cfg(not(unix))]
fn own_group(_child: &Child) -> Option<Pid> {
    None
}

#[cfg(unix)]
fn kill_group(group: Pid) {
    match rustix::process::kill_process_group(group, rustix::process::Signal::KILL) {
        // The group already ended.
        Ok(()) | Err(rustix::io::Errno::SRCH) => {}
        Err(error) => tracing::warn!(%error, "could not kill a process group"),
    }
}

#[cfg(not(unix))]
fn kill_group(group: Pid) {
    match group {}
}
