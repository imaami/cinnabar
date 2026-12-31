//! Lifecycle management for the sibling `bedrock-local-server` Dragonfly process.
//!
//! Hosts a persistent single-player Minecraft world over a private Unix domain socket (on Unix,
//! working even when `lo`/`127.0.0.1` is down on offline consoles) or loopback `127.0.0.1`
//! (on non-Unix hosts), with zero Wi-Fi or external server required.

use crate::cli::{LocalGameMode, LocalWorldOptions};
use crate::gles::total_memory_bytes;
use anyhow::{Context, Result, bail, ensure};
use std::io::{BufRead, BufReader, Write};
#[cfg(not(unix))]
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const LOW_MEMORY_THRESHOLD_BYTES: u64 = 1_536 * 1024 * 1024;
const LOW_MEMORY_SERVER_MEMLIMIT: &str = "48MiB";

/// A running local `bedrock-local-server` instance bound to a private local transport endpoint.
pub struct OwnedLocalServer {
    child: Child,
    address: String,
    world_dir: PathBuf,
    // Dropped after `Drop::drop` stops `child` so the private `/tmp` socket directory cleans up last.
    #[cfg(unix)]
    _socket_dir: tempfile::TempDir,
}

impl OwnedLocalServer {
    /// Launches `bedrock-local-server` for `options` and waits until it prints `"ready"`.
    pub fn spawn(options: &LocalWorldOptions, max_chunk_radius: u8) -> Result<Self> {
        let executable = resolve_server_executable(options.server.as_deref())?;
        let world_dir = resolve_world_dir(options.world_dir.as_deref())?;
        std::fs::create_dir_all(&world_dir)
            .with_context(|| format!("create world directory {}", world_dir.display()))?;

        #[cfg(unix)]
        let (address, socket_dir) = {
            let dir = tempfile::Builder::new()
                .prefix("cinnabar-local-")
                .tempdir()
                .context("create temporary socket directory for local server")?;
            let addr = format!("unix:{}", dir.path().join("server.sock").display());
            (addr, dir)
        };
        #[cfg(not(unix))]
        let address = {
            let port = pick_loopback_port()?;
            format!("127.0.0.1:{port}")
        };
        let low_mem = {
            let mem = total_memory_bytes();
            mem > 0 && mem < LOW_MEMORY_THRESHOLD_BYTES
        };
        let mut command = Command::new(&executable);
        command
            .args(["-addr", &address])
            .arg("-dir")
            .arg(&world_dir)
            .args(["-name", "THEA1200 World"])
            .args(["-game-mode", options.game_mode.as_flag()])
            .args([
                "-difficulty",
                match options.game_mode {
                    LocalGameMode::Creative => "peaceful",
                    LocalGameMode::Survival => "normal",
                },
            ])
            .args(["-generator", if options.flat { "flat" } else { "hills" }])
            .arg("-starter-kit")
            .args(["-max-chunk-radius", &max_chunk_radius.max(2).to_string()])
            .args(["-chunk-workers", if low_mem { "1" } else { "2" }])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if low_mem {
            if std::env::var_os("GOMEMLIMIT").is_none() {
                command.env("GOMEMLIMIT", LOW_MEMORY_SERVER_MEMLIMIT);
            }
            if std::env::var_os("GOMAXPROCS").is_none() {
                command.env("GOMAXPROCS", "2");
            }
        }

        let mut child = command
            .spawn()
            .with_context(|| format!("start bedrock-local-server at {}", executable.display()))?;
        let stdout = child
            .stdout
            .take()
            .context("capture bedrock-local-server stdout")?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let res = reader.read_line(&mut line).map(|_| line);
            let _ = tx.send(res);
        });

        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            match rx.recv_timeout(POLL_INTERVAL) {
                Ok(Ok(line)) if line.trim() == "ready" => break,
                Ok(Ok(line)) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("unexpected bedrock-local-server output: {:?}", line.trim());
                }
                Ok(Err(error)) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error).context("read bedrock-local-server readiness");
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let status = child.wait()?;
                    bail!("bedrock-local-server exited during startup with {status}");
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(status) = child.try_wait()? {
                        bail!("bedrock-local-server exited during startup with {status}");
                    }
                    ensure!(
                        Instant::now() < deadline,
                        "timed out waiting for bedrock-local-server to start"
                    );
                }
            }
        }

        Ok(Self {
            child,
            address,
            world_dir,
            #[cfg(unix)]
            _socket_dir: socket_dir,
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn world_dir(&self) -> &Path {
        &self.world_dir
    }

    /// Sends `"pause"` or `"resume"` to the local server's stdin control protocol.
    pub fn set_paused(&mut self, paused: bool) {
        if let Some(stdin) = self.child.stdin.as_mut() {
            let _ = writeln!(stdin, "{}", if paused { "pause" } else { "resume" });
            let _ = stdin.flush();
        }
    }

    fn stop(&mut self) {
        if let Some(mut stdin) = self.child.stdin.take() {
            let _ = writeln!(stdin, "stop");
            let _ = stdin.flush();
        }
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

impl Drop for OwnedLocalServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(unix))]
fn pick_loopback_port() -> Result<u16> {
    let listener =
        TcpListener::bind("127.0.0.1:0").context("reserve loopback port for local server")?;
    Ok(listener.local_addr()?.port())
}

fn resolve_server_executable(override_path: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = override_path {
        ensure!(
            path.is_file(),
            "bedrock-local-server executable not found at {}",
            path.display()
        );
        return Ok(path.to_path_buf());
    }
    let exe = std::env::current_exe().context("resolve current executable path")?;
    let sibling = exe.with_file_name(format!(
        "bedrock-local-server{}",
        std::env::consts::EXE_SUFFIX
    ));
    if sibling.is_file() {
        return Ok(sibling);
    }
    anyhow::bail!(
        "bedrock-local-server not found beside {} (pass --server <PATH>, --address <HOST>, or --offline)",
        exe.display()
    )
}

fn resolve_world_dir(override_path: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = override_path {
        return Ok(path.to_path_buf());
    }
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    Ok(base.join("worlds").join("default"))
}
