//! Lifecycle management for the sibling `bedrock-core` Go process.

use crate::memory;
use crate::session::out_of_memory::{self, Rank};
use crate::worlds::write_durably;
use anyhow::{Context, Result, ensure};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const STOP_GRACE: Duration = Duration::from_secs(2);
const LOW_MEMORY_GO_MEMLIMIT: &str = "32MiB";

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

    /// Whether the system ended the core.
    pub fn was_killed(&mut self) -> bool {
        match self {
            Self::Owned(core) => out_of_memory::took(&mut core.child),
            Self::External(_) => false,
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
    /// `device_profile` is where this install keeps the login device of its offline players.
    pub fn spawn_for_address(
        core_override: Option<&Path>,
        address: &str,
        auth_cache: Option<&Path>,
        device_profile: &Path,
    ) -> Result<Self> {
        let executable = resolve_core_executable(core_override)?;
        let dir = tempfile::Builder::new()
            .prefix("cinnabar-thea1200-")
            .tempdir()
            .context("create temporary socket directory for bedrock-core")?;
        let pack_cache = dir.path().join("pack-cache");
        std::fs::create_dir_all(&pack_cache)?;

        let mut command = core_command(&executable, address, dir.path(), &pack_cache, auth_cache);
        let lent_profile = dir.path().join("device.json");
        if auth_cache.is_none() {
            lend_device_profile(device_profile, &lent_profile)?;
            command.arg("-device-file").arg(&lent_profile);
        }
        // Keep the Go runtime GC well below the console's 471 MiB zero-swap RAM limit.
        if std::env::var_os("GOMEMLIMIT").is_none() && memory::is_scarce() {
            command.env("GOMEMLIMIT", LOW_MEMORY_GO_MEMLIMIT);
        }

        let child = command
            .spawn()
            .with_context(|| format!("start bedrock-core at {}", executable.display()))?;
        out_of_memory::rank(&child, Rank::First);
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
        if auth_cache.is_none()
            && let Err(error) = keep_device_profile(&lent_profile, device_profile)
        {
            eprintln!("the next start will not know this player: {error:#}");
        }
        Ok(owned)
    }

    pub fn socket_dir(&self) -> &Path {
        self.dir.path()
    }

    /// Signal EOF on the parent lifeline and give the core time to release its socket.
    fn stop(&mut self) -> Result<()> {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "bedrock-core exited with {status}");
                return Ok(());
            }
            thread::sleep(POLL_INTERVAL);
        }
        anyhow::bail!("bedrock-core ignored EOF")
    }
}

impl Drop for OwnedCore {
    fn drop(&mut self) {
        if self.child.stdin.is_some() {
            let _ = self.stop();
        }
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Copies the `saved` device profile to `lent`, private to this user.
///
/// The core turns down a profile that others can read, which every file on a FAT-formatted USB
/// stick is, and would log in as a new player.
fn lend_device_profile(saved: &Path, lent: &Path) -> Result<()> {
    let Ok(profile) = std::fs::read(saved) else {
        return Ok(());
    };
    let dir = lent
        .parent()
        .context("device profile without a directory")?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&profile)?;
    file.persist(lent).context("lend the device profile")?;
    Ok(())
}

/// Saves the profile the core logs in with, if it is not the `saved` one.
fn keep_device_profile(lent: &Path, saved: &Path) -> Result<()> {
    let profile = std::fs::read_to_string(lent).context("read the core's device profile")?;
    if std::fs::read_to_string(saved).is_ok_and(|kept| kept == profile) {
        return Ok(());
    }
    if let Some(dir) = saved.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_durably(saved, &profile)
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

fn core_command(
    executable: &Path,
    address: &str,
    socket_dir: &Path,
    pack_cache: &Path,
    auth_cache: Option<&Path>,
) -> Command {
    let mut command = Command::new(executable);
    command
        .arg("-upstream")
        .arg(normalize_address(address))
        .arg("-socket-dir")
        .arg(socket_dir)
        .arg("-resource-pack-cache-dir")
        .arg(pack_cache)
        .stdin(Stdio::piped());
    if let Some(cache) = auth_cache {
        command.arg("-auth-cache").arg(cache);
    }
    command
}

/// The Go dialer expects a host and a port (including brackets around IPv6 hosts), or a `unix:`
/// local socket target preserved verbatim.
fn normalize_address(raw: &str) -> String {
    let address = raw.trim();
    if address.starts_with("unix:") {
        return address.to_owned();
    }
    let port = bridge::contract::DEFAULT_BEDROCK_PORT;
    if address.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{address}]:{port}")
    } else if address.ends_with(']') || !address.contains(':') {
        format!("{address}:{port}")
    } else {
        address.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_core_starts_and_stops() -> Result<()> {
        let Some(exe) = std::env::var_os("THEA1200_TEST_CORE") else {
            eprintln!("Skipping core startup test, missing THEA1200_TEST_CORE");
            return Ok(());
        };
        // The core waits for the IPC handshake before dialing an upstream.
        let install = tempfile::tempdir()?;
        let device = install.path().join("worlds/device.json");
        let start =
            || OwnedCore::spawn_for_address(Some(Path::new(&exe)), "127.0.0.1", None, &device);
        let mut core = start()?;
        assert!(bridge::bridge_endpoint_exists(core.socket_dir()));
        core.stop()?;

        // The next start must find the same offline player, also on a stick without permissions.
        let player = std::fs::read_to_string(&device)?;
        open_to_everyone(&device)?;
        start()?.stop()?;
        assert_eq!(std::fs::read_to_string(&device)?, player);
        Ok(())
    }

    /// Gives `path` the mode that files on a FAT-formatted USB stick have.
    fn open_to_everyone(path: &Path) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o777))?;
        }
        let _ = path;
        Ok(())
    }

    #[test]
    fn forwards_server_and_paths_using_the_go_cores_flags() {
        let command = core_command(
            Path::new("core"),
            " host ",
            Path::new("a b"),
            Path::new("packs"),
            Some(Path::new("auth")),
        );
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "-upstream",
                "host:19132",
                "-socket-dir",
                "a b",
                "-resource-pack-cache-dir",
                "packs",
                "-auth-cache",
                "auth",
            ]
        );
    }

    #[test]
    fn normalizes_bedrock_default_port() {
        assert_eq!(normalize_address("127.0.0.1"), "127.0.0.1:19132");
        assert_eq!(normalize_address("127.0.0.1:19133"), "127.0.0.1:19133");
        assert_eq!(normalize_address(" ::1 "), "[::1]:19132");
        assert_eq!(normalize_address("[::1]"), "[::1]:19132");
        assert_eq!(normalize_address("[::1]:19134"), "[::1]:19134");
        assert_eq!(
            normalize_address(" unix:/tmp/cinnabar-local/server.sock "),
            "unix:/tmp/cinnabar-local/server.sock"
        );
    }
}
