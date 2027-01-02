//! Lifecycle management for the sibling `bedrock-local-server` Dragonfly process.
//!
//! Hosts a persistent single-player Minecraft world over a private Unix domain socket (on Unix,
//! working even when `lo`/`127.0.0.1` is down on offline consoles) or loopback `127.0.0.1`
//! (on non-Unix hosts), with zero Wi-Fi or external server required.

use crate::memory;
use crate::session::out_of_memory::{self, Rank};
use crate::worlds::WorldEntry;
use anyhow::{Context, Result, bail, ensure};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
#[cfg(not(unix))]
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const START_TIMEOUT: Duration = Duration::from_secs(30);
/// Stopping writes the whole world, which a USB stick can take a while over.
const STOP_GRACE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
/// What the server's Go runtime is told where memory is scarce.
const LOW_MEMORY_SETTINGS: [(&str, &str); 3] = [
    ("GOMEMLIMIT", "48MiB"),
    // At rest, the server keeps 9 MiB less than with Go's own 100, and has no more to do.
    ("GOGC", "30"),
    ("GOMAXPROCS", "2"),
];
const AUTOSAVE_INTERVAL: &str = "2m";

/// A running local `bedrock-local-server` instance bound to a private local transport endpoint.
pub struct OwnedLocalServer {
    child: Child,
    address: String,
    // Dropped after `Drop::drop` stops `child` so the private `/tmp` socket directory cleans up last.
    #[cfg(unix)]
    _socket_dir: tempfile::TempDir,
}

impl OwnedLocalServer {
    /// Launches `bedrock-local-server` over `world` and waits until it prints `"ready"`.
    pub fn spawn(
        executable: Option<&Path>,
        world: &WorldEntry,
        max_chunk_radius: u8,
    ) -> Result<Self> {
        let executable = resolve_server_executable(executable)?;
        std::fs::create_dir_all(&world.dir)
            .with_context(|| format!("create world directory {}", world.dir.display()))?;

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
        let low_mem = memory::is_scarce();
        let mut command = Command::new(&executable);
        command
            .args(server_args(world, &address, max_chunk_radius, low_mem))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        command.envs(settings(low_mem, |name| std::env::var_os(name).is_some()));

        let mut child = command
            .spawn()
            .with_context(|| format!("start bedrock-local-server at {}", executable.display()))?;
        out_of_memory::rank(&child, Rank::Last);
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
            #[cfg(unix)]
            _socket_dir: socket_dir,
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Sends `"pause"` or `"resume"` to the local server's stdin control protocol.
    pub fn set_paused(&mut self, paused: bool) {
        if let Some(stdin) = self.child.stdin.as_mut() {
            let _ = writeln!(stdin, "{}", if paused { "pause" } else { "resume" });
            let _ = stdin.flush();
        }
    }

    /// Whether the system ended the server, which has not saved the world then.
    pub fn was_killed(&mut self) -> bool {
        out_of_memory::took(&mut self.child)
    }

    /// Has the server save the world and end. Returns whether it did, also when it has ended.
    pub fn close(&mut self) -> bool {
        if let Some(mut stdin) = self.child.stdin.take() {
            let _ = writeln!(stdin, "stop");
            let _ = stdin.flush();
        }
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.child.try_wait() {
                return status.success();
            }
            thread::sleep(POLL_INTERVAL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        false
    }
}

impl Drop for OwnedLocalServer {
    fn drop(&mut self) {
        self.close();
    }
}

/// The [`LOW_MEMORY_SETTINGS`] to start a server with, except for those that the player `has_set`.
fn settings(
    low_mem: bool,
    has_set: impl Fn(&str) -> bool,
) -> impl Iterator<Item = (&'static str, &'static str)> {
    LOW_MEMORY_SETTINGS
        .into_iter()
        .filter(move |(name, _)| low_mem && !has_set(name))
}

/// The arguments that serve `world` at `address`.
fn server_args(
    world: &WorldEntry,
    address: &str,
    max_chunk_radius: u8,
    low_mem: bool,
) -> Vec<OsString> {
    let radius = max_chunk_radius.max(2).to_string();
    let mut args: Vec<OsString> = vec!["-dir".into(), world.dir.clone().into()];
    args.extend(
        [
            "-addr",
            address,
            "-name",
            &world.name,
            "-game-mode",
            world.mode.as_flag(),
            "-difficulty",
            "normal",
            "-time",
            if world.always_day { "noon" } else { "cycle" },
            "-weather",
            if world.weather { "cycle" } else { "clear" },
            "-autosave",
            AUTOSAVE_INTERVAL,
            "-generator",
            if world.flat { "flat" } else { "hills" },
            "-starter-kit",
            "-max-chunk-radius",
            &radius,
            "-chunk-workers",
            if low_mem { "1" } else { "2" },
        ]
        .map(OsString::from),
    );
    if low_mem {
        args.push("-low-memory".into());
    }
    args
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

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::cli::LocalGameMode;

    fn world(mode: LocalGameMode) -> WorldEntry {
        WorldEntry {
            dir: PathBuf::from("worlds/test"),
            name: "Test".into(),
            mode,
            flat: false,
            always_day: false,
            weather: true,
            last_played: 0,
        }
    }

    /// A server that does what a shell `script` says once it is ready, and the folder of both.
    #[cfg(unix)]
    pub fn stand_in(script: &str) -> (tempfile::TempDir, OwnedLocalServer) {
        use std::os::unix::fs::OpenOptionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("server");
        let mut options = std::fs::OpenOptions::new();
        let mut file = options
            .write(true)
            .create(true)
            .mode(0o755)
            .open(&program)
            .unwrap();
        write!(file, "#!/bin/sh\necho ready\n{script}\n").unwrap();
        drop(file);
        let mut world = world(LocalGameMode::Creative);
        world.dir = dir.path().join("world");
        let mut server = None;
        // While another test starts a program, that holds the script open for a moment.
        test_time::eventually("the script to start", || {
            server = OwnedLocalServer::spawn(Some(&program), &world, 5).ok();
            server.is_some()
        });
        (dir, server.unwrap())
    }

    #[cfg(unix)]
    #[test]
    fn closing_a_server_tells_whether_it_saved_the_world() {
        for (script, saved) in [
            ("read line; [ \"$line\" = stop ]", true),
            ("read line; exit 1", false),
        ] {
            let (_dir, mut server) = stand_in(script);
            assert_eq!([server.close(), server.close()], [saved; 2], "{script}");
            assert!(!server.was_killed());
        }
    }

    fn value(world: &WorldEntry, flag: &str) -> Option<String> {
        let args = server_args(world, "unix:/tmp/s", 5, true);
        let at = args.iter().position(|arg| arg == flag)?;
        Some(args.get(at + 1)?.to_string_lossy().into_owned())
    }

    /// The player can switch a creative world to Survival, where a peaceful server never lets
    /// anyone go hungry.
    #[test]
    fn worlds_of_either_mode_have_hunger_for_survival() {
        for mode in [LocalGameMode::Creative, LocalGameMode::Survival] {
            assert_eq!(
                value(&world(mode), "-difficulty").as_deref(),
                Some("normal")
            );
        }
    }

    #[test]
    fn always_day_holds_the_sun_and_turning_it_off_frees_it() {
        let mut world = world(LocalGameMode::Survival);
        assert_eq!(value(&world, "-time").as_deref(), Some("cycle"));
        world.always_day = true;
        assert_eq!(value(&world, "-time").as_deref(), Some("noon"));
    }

    #[test]
    fn turning_rain_and_storms_off_holds_the_sky_clear() {
        let mut world = world(LocalGameMode::Survival);
        assert_eq!(value(&world, "-weather").as_deref(), Some("cycle"));
        world.weather = false;
        assert_eq!(value(&world, "-weather").as_deref(), Some("clear"));
    }

    #[test]
    fn servers_keep_less_in_memory_where_it_is_scarce() {
        let world = world(LocalGameMode::Survival);
        let told = |low_mem| {
            let args = server_args(&world, "unix:/tmp/s", 5, low_mem);
            args.iter().any(|arg| arg == "-low-memory")
        };
        assert!(told(true) && !told(false));
        let names = |low_mem| {
            let settings = settings(low_mem, |name| name == "GOMAXPROCS");
            settings.map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(names(true), ["GOMEMLIMIT", "GOGC"]);
        assert!(names(false).is_empty());
    }

    /// Consoles are switched off at the wall, so leaving the world cannot be the only save.
    #[test]
    fn worlds_are_saved_while_they_are_played() {
        let interval = value(&world(LocalGameMode::Survival), "-autosave");
        assert!(interval.is_some_and(|interval| interval != "0"));
    }
}
