//! Command-line configuration for the THEA1200 GLES client.

use std::ffi::OsString;
use std::path::PathBuf;

/// Default render distance on 471 MiB / zero-swap hosts, matching the low-memory Linux floor.
pub const DEFAULT_RENDER_DISTANCE_CHUNKS: u8 = ui::MIN_RENDER_DISTANCE_CHUNKS;
/// Hard ceiling for the THEA1200 client so a typo cannot OOM a zero-swap 471 MiB console.
pub const MAX_THEA1200_RENDER_DISTANCE_CHUNKS: u8 = 12;

pub const HELP: &str = "\
Usage: cinnabar-thea1200 [OPTIONS]

Default mode opens the full-screen graphical Title Screen & World Picker (no Wi-Fi or terminal
flags required). Pass --direct, --world, --address, or --offline to skip the Title Screen.

Options:
  --direct                      Skip the Title Screen and launch ./worlds/default immediately
  --world <DIR>                 World save directory for local play (skips Title Screen)
  --game-mode <MODE>            Local world mode: creative (default) or survival
  --flat                        Use a flat generator instead of wooded hills for a new local world
  --server <PATH>               Path to bedrock-local-server executable (default: sibling binary)
  --address <HOST[:PORT]>       Connect to a Bedrock server via bedrock-core
  --socket-dir <DIR>            Connect to an already running bedrock-core socket directory
  --core <PATH>                 Path to the bedrock-core executable (default: sibling binary)
  --auth-cache <PATH>           Path to the Xbox/Microsoft auth cache file
  --assets <PATH>               Path to compiled world assets carrier (vanilla-v2259.mcbea)
  --name <NAME>                 Player display name for local/offline joins (default: Player)
  --render-distance <CHUNKS>    View radius in chunks (default: 5, range: 2..=12)
  --offline                     Run the offline meshed-terrain demo without a server
  --smoke                       Check two offline frames or the first live terrain draw and exit
  --benchmark                   Verify offline rendering and time a 150-frame camera sweep
  --width <PX>                  Requested window width (default: 1280)
  --height <PX>                 Requested window height (default: 720)
  -h, --help                    Show this help message
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalGameMode {
    Creative,
    Survival,
}

impl LocalGameMode {
    pub const fn as_flag(self) -> &'static str {
        match self {
            Self::Creative => "creative",
            Self::Survival => "survival",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalWorldOptions {
    pub world_dir: Option<PathBuf>,
    pub server: Option<PathBuf>,
    pub game_mode: LocalGameMode,
    pub flat: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunTarget {
    Launcher { server: Option<PathBuf> },
    LocalWorld(LocalWorldOptions),
    Address(String),
    SocketDir(PathBuf),
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunMode {
    Interactive,
    Smoke,
    Benchmark,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientArgs {
    pub target: RunTarget,
    pub core: Option<PathBuf>,
    pub auth_cache: Option<PathBuf>,
    pub assets: Option<PathBuf>,
    pub display_name: String,
    pub render_distance: u8,
    pub mode: RunMode,
    pub size: [i32; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseOutcome {
    Help,
    Run(ClientArgs),
}

impl ClientArgs {
    pub fn parse_env() -> Result<ParseOutcome, String> {
        Self::parse(std::env::args_os().skip(1))
    }

    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<ParseOutcome, String> {
        let mut iter = args.into_iter();
        let mut address: Option<String> = None;
        let mut socket_dir: Option<PathBuf> = None;
        let mut offline = false;
        let mut world_dir: Option<PathBuf> = None;
        let mut server: Option<PathBuf> = None;
        let mut game_mode = LocalGameMode::Creative;
        let mut flat = false;
        let mut direct = false;
        let mut local_flag_set = false;
        let mut core: Option<PathBuf> = None;
        let mut auth_cache: Option<PathBuf> = None;
        let mut assets: Option<PathBuf> = None;
        let mut display_name = String::from("Player");
        let mut render_distance = DEFAULT_RENDER_DISTANCE_CHUNKS;
        let mut smoke = false;
        let mut benchmark = false;
        let mut size = [1280, 720];

        let next_value =
            |flag: &str, iter: &mut std::vec::IntoIter<OsString>| -> Result<OsString, String> {
                iter.next()
                    .ok_or_else(|| format!("{flag} requires a value"))
            };
        let collected: Vec<OsString> = iter.by_ref().collect();
        let mut iter = collected.into_iter();

        while let Some(arg) = iter.next() {
            let Some(flag) = arg.to_str() else {
                return Err(format!("invalid UTF-8 argument: {arg:?}"));
            };
            match flag {
                "-h" | "--help" => return Ok(ParseOutcome::Help),
                "--direct" => {
                    direct = true;
                    local_flag_set = true;
                }
                "--world" => {
                    world_dir = Some(PathBuf::from(next_value(flag, &mut iter)?));
                    local_flag_set = true;
                }
                "--server" => {
                    server = Some(PathBuf::from(next_value(flag, &mut iter)?));
                    local_flag_set = true;
                }
                "--game-mode" => {
                    let value = next_value(flag, &mut iter)?
                        .into_string()
                        .map_err(|_| "--game-mode must be valid UTF-8".to_owned())?;
                    game_mode = match value.to_ascii_lowercase().as_str() {
                        "creative" => LocalGameMode::Creative,
                        "survival" => LocalGameMode::Survival,
                        other => {
                            return Err(format!(
                                "invalid --game-mode: {other} (expected creative or survival)"
                            ));
                        }
                    };
                    local_flag_set = true;
                }
                "--flat" => {
                    flat = true;
                    local_flag_set = true;
                }
                "--address" => {
                    let value = next_value(flag, &mut iter)?
                        .into_string()
                        .map_err(|_| "--address must be valid UTF-8".to_owned())?;
                    if value.trim().is_empty() {
                        return Err("--address must not be empty".to_owned());
                    }
                    address = Some(value);
                }
                "--socket-dir" => {
                    socket_dir = Some(PathBuf::from(next_value(flag, &mut iter)?));
                }
                "--core" => {
                    core = Some(PathBuf::from(next_value(flag, &mut iter)?));
                }
                "--auth-cache" => {
                    auth_cache = Some(PathBuf::from(next_value(flag, &mut iter)?));
                }
                "--assets" => {
                    assets = Some(PathBuf::from(next_value(flag, &mut iter)?));
                }
                "--name" => {
                    let value = next_value(flag, &mut iter)?
                        .into_string()
                        .map_err(|_| "--name must be valid UTF-8".to_owned())?;
                    if value.trim().is_empty() {
                        return Err("--name must not be empty".to_owned());
                    }
                    display_name = value;
                }
                "--render-distance" => {
                    let value = next_value(flag, &mut iter)?
                        .into_string()
                        .map_err(|_| "--render-distance must be an integer".to_owned())?;
                    let parsed: u8 = value
                        .parse()
                        .map_err(|_| format!("invalid --render-distance: {value}"))?;
                    if !(2..=MAX_THEA1200_RENDER_DISTANCE_CHUNKS).contains(&parsed) {
                        return Err(format!(
                            "--render-distance must be between 2 and {MAX_THEA1200_RENDER_DISTANCE_CHUNKS}"
                        ));
                    }
                    render_distance = parsed;
                }
                "--width" => {
                    let value = next_value(flag, &mut iter)?
                        .into_string()
                        .map_err(|_| "--width must be an integer".to_owned())?;
                    let parsed: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid --width: {value}"))?;
                    if !(320..=3840).contains(&parsed) {
                        return Err("--width must be between 320 and 3840".to_owned());
                    }
                    size[0] = parsed;
                }
                "--height" => {
                    let value = next_value(flag, &mut iter)?
                        .into_string()
                        .map_err(|_| "--height must be an integer".to_owned())?;
                    let parsed: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid --height: {value}"))?;
                    if !(240..=2160).contains(&parsed) {
                        return Err("--height must be between 240 and 2160".to_owned());
                    }
                    size[1] = parsed;
                }
                "--offline" => offline = true,
                "--smoke" => smoke = true,
                "--benchmark" => benchmark = true,
                other => return Err(format!("unknown argument: {other}")),
            }
        }

        let selected = usize::from(address.is_some())
            + usize::from(socket_dir.is_some())
            + usize::from(offline)
            + usize::from(local_flag_set);
        if selected > 1 {
            return Err(
                "specify at most one of local world options, --address, --socket-dir or --offline"
                    .to_owned(),
            );
        }
        let target = if let Some(address) = address {
            RunTarget::Address(address)
        } else if let Some(dir) = socket_dir {
            RunTarget::SocketDir(dir)
        } else if offline || benchmark {
            RunTarget::Offline
        } else if direct
            || smoke
            || world_dir.is_some()
            || flat
            || game_mode != LocalGameMode::Creative
        {
            RunTarget::LocalWorld(LocalWorldOptions {
                world_dir,
                server,
                game_mode,
                flat,
            })
        } else {
            RunTarget::Launcher { server }
        };
        let mode = if benchmark {
            if target != RunTarget::Offline || smoke {
                return Err("--benchmark runs offline and includes its own smoke check".into());
            }
            RunMode::Benchmark
        } else if smoke {
            RunMode::Smoke
        } else {
            RunMode::Interactive
        };
        Ok(ParseOutcome::Run(ClientArgs {
            target,
            core,
            auth_cache,
            assets,
            display_name,
            render_distance,
            mode,
            size,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<ParseOutcome, String> {
        ClientArgs::parse(line.split_whitespace().map(OsString::from))
    }

    #[test]
    fn defaults_to_graphical_launcher_at_low_memory_render_distance() {
        let ParseOutcome::Run(args) = parse("").expect("empty args") else {
            panic!("expected run");
        };
        assert_eq!(args.target, RunTarget::Launcher { server: None });
        assert_eq!(args.render_distance, DEFAULT_RENDER_DISTANCE_CHUNKS);
        assert_eq!(args.size, [1280, 720]);
        assert_eq!(args.mode, RunMode::Interactive);

        let ParseOutcome::Run(direct_args) = parse("--direct").expect("direct args") else {
            panic!("expected run");
        };
        assert_eq!(
            direct_args.target,
            RunTarget::LocalWorld(LocalWorldOptions {
                world_dir: None,
                server: None,
                game_mode: LocalGameMode::Creative,
                flat: false,
            })
        );
    }

    #[test]
    fn benchmark_is_offline_only() {
        let ParseOutcome::Run(args) = parse("--offline --benchmark").unwrap() else {
            panic!("expected run")
        };
        assert_eq!(args.mode, RunMode::Benchmark);
        assert!(parse("--smoke --benchmark").is_err());
        assert!(parse("--address 127.0.0.1 --benchmark").is_err());
        assert!(parse("--socket-dir /tmp/foo --benchmark").is_err());
    }

    #[test]
    fn parses_live_address_and_rejects_conflicting_modes() {
        let ParseOutcome::Run(args) =
            parse("--address 127.0.0.1:19132 --render-distance 6 --name Alex").unwrap()
        else {
            panic!("expected run");
        };
        assert_eq!(args.target, RunTarget::Address("127.0.0.1:19132".into()));
        assert_eq!(args.render_distance, 6);
        assert_eq!(args.display_name, "Alex");

        assert!(parse("--address 127.0.0.1 --offline").is_err());
        assert!(parse("--socket-dir /tmp/sock --offline").is_err());
        assert!(parse("--game-mode survival --address 127.0.0.1").is_err());
        assert!(parse("--render-distance 1").is_err());
        assert!(parse("--render-distance 32").is_err());
        assert_eq!(parse("--help"), Ok(ParseOutcome::Help));
    }
}
