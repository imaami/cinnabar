//! Lifecycle management for the sibling `bedrock-core` Go process.

use crate::gles::total_memory_bytes;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const STOP_GRACE: Duration = Duration::from_secs(2);
const LOW_MEMORY_THRESHOLD_BYTES: u64 = 1_536 * 1024 * 1024;
const LOW_MEMORY_GO_MEMLIMIT: &str = "96MiB";

/// Either an owned `bedrock-core` child process or an external socket directory.
pub enum CoreConnection {
    Owned(OwnedCore),
    External(PathBuf),
}

impl CoreConnection {
    pub fn socket_dir(&self) -> &Path {
        match self {
            Self::Owned(core) => core.socket_dir(),
            Self::External(dir) => dir,
        }
    }

    pub fn pack_cache(&self) -> Option<&Path> {
        match self {
            Self::Owned(core) => Some(&core.pack_cache),
            Self::External(_) => None,
        }
    }
}

/// A `bedrock-core` child process bound to a private temporary socket directory.
pub struct OwnedCore {
    child: Child,
    // Dropped after `child` is stopped so the core releases its Unix socket cleanly.
    dir: tempfile::TempDir,
    pack_cache: PathBuf,
}

impl OwnedCore {
    /// Spawns `bedrock-core` for direct connection to `address` and waits for its bridge socket.
    pub fn spawn_for_address(
        core_override: Option<&Path>,
        address: &str,
        auth_cache: Option<&Path>,
    ) -> Result<Self> {
        let executable = resolve_core_executable(core_override)?;
        let dir = tempfile::Builder::new()
            .prefix("cinnabar-thea1200-")
            .tempdir()
            .context("create temporary socket directory for bedrock-core")?;
        let pack_cache = dir.path().join("pack-cache");
        std::fs::create_dir_all(&pack_cache)?;

        let normalized = normalize_address(address);
        let mut command = Command::new(&executable);
        command
            .arg("-address")
            .arg(&normalized)
            .arg("-socket-dir")
            .arg(dir.path())
            .arg("-resource-pack-cache-dir")
            .arg(&pack_cache)
            .stdin(Stdio::piped());
        if let Some(cache) = auth_cache {
            command.arg("-auth-cache").arg(cache);
        }
        // Keep the Go runtime GC well below the console's 471 MiB zero-swap RAM limit.
        if std::env::var_os("GOMEMLIMIT").is_none() {
            let mem = total_memory_bytes();
            if mem > 0 && mem < LOW_MEMORY_THRESHOLD_BYTES {
                command.env("GOMEMLIMIT", LOW_MEMORY_GO_MEMLIMIT);
            }
        }

        let child = command
            .spawn()
            .with_context(|| format!("start bedrock-core at {}", executable.display()))?;
        let mut owned = Self {
            child,
            dir,
            pack_cache,
        };
        let deadline = Instant::now() + bridge::CORE_START_TIMEOUT;
        while !bridge::bridge_endpoint_exists(owned.socket_dir()) {
            if let Some(status) = owned.child.try_wait()? {
                anyhow::bail!("bedrock-core exited during startup with {status}");
            }
            ensure!(
                Instant::now() < deadline,
                "timed out waiting for bedrock-core socket in {}",
                owned.socket_dir().display()
            );
            thread::sleep(POLL_INTERVAL);
        }
        Ok(owned)
    }

    pub fn socket_dir(&self) -> &Path {
        self.dir.path()
    }
}

impl Drop for OwnedCore {
    fn drop(&mut self) {
        // Closing stdin signals `bedrock-core` to disconnect cleanly before falling back to SIGKILL.
        drop(self.child.stdin.take());
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(POLL_INTERVAL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn resolve_core_executable(override_path: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = override_path {
        ensure!(
            path.is_file(),
            "bedrock-core executable not found at {}",
            path.display()
        );
        return Ok(path.to_path_buf());
    }
    let exe = std::env::current_exe().context("resolve current executable path")?;
    let sibling = exe.with_file_name(format!("bedrock-core{}", std::env::consts::EXE_SUFFIX));
    if sibling.is_file() {
        return Ok(sibling);
    }
    anyhow::bail!(
        "bedrock-core executable not found beside {} (pass --core <PATH>)",
        exe.display()
    )
}

/// Appends Bedrock's default port `19132` when no port is given.
pub fn normalize_address(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        if trimmed.contains("]:") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}:19132")
        }
    } else if trimmed.contains(':') {
        trimmed.to_owned()
    } else {
        format!("{trimmed}:19132")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_bedrock_default_port() {
        assert_eq!(normalize_address("127.0.0.1"), "127.0.0.1:19132");
        assert_eq!(normalize_address("127.0.0.1:19133"), "127.0.0.1:19133");
        assert_eq!(normalize_address("[::1]"), "[::1]:19132");
        assert_eq!(normalize_address("[::1]:19134"), "[::1]:19134");
    }
}
