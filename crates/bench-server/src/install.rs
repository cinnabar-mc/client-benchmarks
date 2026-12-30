use crate::{Options, server::Process};
use anyhow::{Context, Result, ensure};
use bench_schema::{SERVER_SUITE, SUITE, ServerImplementation};
use serde::Deserialize;
use std::{
    env, fs, io,
    net::{TcpListener, UdpSocket},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub struct Install {
    pub kind: ServerImplementation,
    pub binary: PathBuf,
    pub revision: Option<String>,
    data: Option<PathBuf>,
    jar: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Release {
    protocol: u32,
    tag: String,
    commit: String,
    game_version: String,
    targets: std::collections::HashMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    sha256: String,
}

const PROTOCOL: u32 = 2259;

fn target() -> String {
    let platform = match env::consts::OS {
        "macos" => "apple-darwin",
        "windows" => "pc-windows-msvc",
        _ => "unknown-linux-gnu",
    };
    format!("{}-{platform}", env::consts::ARCH)
}

fn check_capabilities(data: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Capabilities {
        game_version: String,
        protocol: u32,
    }
    let capabilities: Capabilities = serde_json::from_str(data)?;
    ensure!(
        capabilities.game_version == SUITE.bedrock_version && capabilities.protocol == PROTOCOL,
        "Unastar requires Bedrock {} protocol {PROTOCOL}",
        SUITE.bedrock_version
    );
    Ok(())
}

/// Match the executable's release directory to the installer manifest, never the suite pin.
fn releases(root: &Path) -> Result<Vec<(PathBuf, String)>> {
    let mut found = Vec::new();
    if root.is_dir() {
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let Ok(release) = serde_json::from_slice::<Release>(&fs::read(path)?) else {
                continue;
            };
            if release.game_version != SUITE.bedrock_version
                || !release.tag.starts_with("unastar-v")
                || release.tag.contains(['/', '\\'])
            {
                continue;
            }
            if release.protocol != PROTOCOL {
                continue;
            }
            let Some(version) = release.tag.strip_prefix("unastar-v").and_then(|v| {
                v.split('.')
                    .map(|n| n.parse::<u32>().ok())
                    .collect::<Option<Vec<_>>>()
            }) else {
                continue;
            };
            if let Some(asset) = release.targets.get(&target()) {
                if asset.sha256.len() != 64 || !asset.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    continue;
                }
                let path = root
                    .join(format!("{}-{}", release.tag, asset.sha256))
                    .join(executable("unastar"));
                if path.is_file() {
                    found.push((
                        std::cmp::Reverse(version),
                        path.canonicalize()?,
                        release.commit,
                    ));
                }
            }
        }
    }
    found.sort();
    Ok(found
        .into_iter()
        .map(|(_, path, sha)| (path, sha))
        .collect())
}

/// Include the platform suffix for lookup and the private BDS copy.
fn executable(name: &str) -> String {
    format!("{name}{}", env::consts::EXE_SUFFIX)
}

/// Use the first installed executable in PATH order.
fn on_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(executable(name)))
        .find(|file| file.is_file())
}

/// Cinnabar caches the server and its runtime inputs separately.
fn cache() -> Option<PathBuf> {
    let dir = match env::consts::OS {
        "macos" => PathBuf::from(env::var_os("HOME")?).join("Library/Application Support/Cinnabar"),
        "windows" => PathBuf::from(env::var_os("APPDATA")?).join("Cinnabar"),
        _ => env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/share")))?
            .join("cinnabar"),
    };
    Some(dir.join("unastar"))
}

/// Refuse to pick a random cached pack when more than one version is installed.
fn input(var: &str, dir: &Path, suffix: &str, prefix: &str) -> Result<Option<PathBuf>> {
    if let Some(path) = env::var_os(var) {
        return Ok(Some(
            fs::canonicalize(path).with_context(|| format!("invalid {var}"))?,
        ));
    }
    let mut found = vec![];
    if dir.is_dir() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path().join(suffix);
            if entry.file_name().to_string_lossy().starts_with(prefix) && path.exists() {
                found.push(path);
            }
        }
    }
    ensure!(found.len() <= 1, "multiple data sets available, set {var}");
    Ok(found.pop())
}

impl Install {
    /// Explicit binaries take priority over caches and PATH.
    pub fn find(options: &Options, kind: ServerImplementation) -> Result<Self> {
        if kind == ServerImplementation::Bds {
            let path = options
                .bds
                .clone()
                .or_else(|| env::var_os("BDS_SERVER").map(PathBuf::from))
                .or_else(|| on_path("bedrock_server"))
                .context("set --bds to the installed bedrock_server executable")?;
            return Ok(Self {
                kind,
                binary: path.canonicalize()?,
                revision: None,
                data: None,
                jar: None,
            });
        }
        let root = cache().unwrap_or_default();
        let builds = releases(&root.join("releases"))?;
        let binary = options
            .unastar
            .clone()
            .or_else(|| env::var_os("UNASTAR_SERVER").map(PathBuf::from))
            .or_else(|| builds.first().map(|(path, _)| path.clone()))
            .or_else(|| on_path("unastar"))
            .context("install Unastar or set --unastar")?
            .canonicalize()?;
        let known = builds
            .into_iter()
            .find(|(path, _)| path == &binary)
            .map(|(_, sha)| sha);
        if let (Some(sha), Some(given)) = (&known, &options.revision) {
            ensure!(
                sha.eq_ignore_ascii_case(given),
                "--revision disagrees with the installed Unastar release"
            );
        }
        let revision = known
            .or_else(|| options.revision.clone())
            .context("supply the Unastar build's full Git commit with --revision")?;
        ensure!(
            revision.len() == 40 && revision.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid Unastar commit"
        );
        let caps = Process::output(
            Command::new(&binary).arg("--capabilities"),
            None,
            Instant::now() + Duration::from_secs(options.timeout.into()),
        )?;
        check_capabilities(&caps)?;
        let inputs = root.join("worldgen-data");
        let data = input(
            "UNASTAR_BDS_DIR",
            &inputs.join("bds"),
            "",
            &format!("{}.", SUITE.bedrock_version),
        )?
        .or_else(|| {
            options
                .bds
                .as_ref()?
                .canonicalize()
                .ok()?
                .parent()
                .map(Path::to_owned)
        });
        let jar = input(
            "UNASTAR_JAVA_SERVER_JAR",
            &inputs.join("java"),
            "server.jar",
            "",
        )?;
        Ok(Self {
            kind,
            binary,
            revision: Some(revision.to_ascii_lowercase()),
            data,
            jar,
        })
    }

    /// Only immutable distribution files belong in the disposable BDS installation.
    pub fn prepare(&self, dir: &Path, port: u16) -> Result<()> {
        if self.kind == ServerImplementation::Unastar {
            fs::write(dir.join("unastar.toml"), unastar_config(port))?;
        } else {
            let base = self.binary.parent().context("BDS installation missing")?;
            for name in [
                "behavior_packs",
                "resource_packs",
                "definitions",
                "data",
                "profanity_filter.wlist",
            ] {
                if base.join(name).exists() {
                    copy(&base.join(name), &dir.join(name))?;
                }
            }
            for file in fs::read_dir(base)? {
                let file = file?;
                let path = file.path();
                let name = file.file_name();
                let name = name.to_string_lossy();
                if path.is_file()
                    && (name.ends_with(".dll") || name.ends_with(".so") || name.contains(".so."))
                {
                    copy(&path, &dir.join(file.file_name()))?;
                }
            }
            fs::copy(&self.binary, dir.join(executable("bedrock_server")))?;
            fs::write(dir.join("allowlist.json"), "[]")?;
            fs::write(dir.join("permissions.json"), "[]")?;
            fs::write(dir.join("server.properties"), bds_config(port))?;
            tick_pack(dir)?;
        }
        Ok(())
    }

    /// Run in the scratch world, ignoring any user config override.
    pub fn command(&self, dir: &Path) -> Command {
        let mut cmd = if self.kind == ServerImplementation::Unastar {
            let mut cmd = Command::new(&self.binary);
            cmd.env_remove("UNASTAR_CONFIG")
                .env("RUST_LOG", "info")
                .args([
                    "--bench-out",
                    "ticks.jsonl",
                    "--bench-seed",
                    &SERVER_SUITE.seed.to_string(),
                ]);
            if let Some(path) = &self.data {
                cmd.env("UNASTAR_BDS_DIR", path);
                if path.is_dir() && env::var_os("UNASTAR_DATA_DIR").is_none() {
                    cmd.env("UNASTAR_DATA_DIR", path);
                }
            }
            if let Some(path) = &self.jar {
                cmd.env("UNASTAR_JAVA_SERVER_JAR", path);
            }
            cmd
        } else {
            let mut cmd = Command::new(dir.join(executable("bedrock_server")));
            cmd.env("LD_LIBRARY_PATH", dir);
            cmd
        };
        cmd.current_dir(dir);
        cmd
    }
}

/// Copy distribution data so writes cannot reach the installation.
fn copy(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        fs::create_dir(to)?;
        for file in fs::read_dir(from)? {
            let file = file?;
            copy(&file.path(), &to.join(file.file_name()))?;
        }
    } else {
        fs::copy(from, to)?;
    }
    Ok(())
}

/// Use a port free for both signaling and the UDP transport.
pub fn port() -> io::Result<u16> {
    loop {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        match UdpSocket::bind(("127.0.0.1", port)) {
            Ok(_) => return Ok(port),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(e),
        }
    }
}

/// The terrain seed is independent of the benchmark random seed.
fn unastar_config(port: u16) -> String {
    format!(
        r#"[server]
transport = "nethernet"
bind_address = "127.0.0.1:{port}"
bind_address_v6 = ""
online_mode = false
lan_visibility = false
level_name = "benchmark"
default_gamemode = "creative"
max_players = 100
max_chunk_radius = 5
tick_distance = 4
allow_cheats = true
compression_algorithm = "zlib"

[world.generator]
kind = "bedrock"
seed = {}
"#,
        SERVER_SUITE.seed
    )
}

/// Disable client generation so terrain receipts reflect server work.
fn bds_config(port: u16) -> String {
    format!(
        "server-ip=127.0.0.1
server-port={port}
server-portv6={port}
max-threads=0
enable-lan-visibility=false
online-mode=false
allow-list=false
level-name=benchmark
level-seed={}
gamemode=creative
allow-cheats=true
max-players=100
view-distance=5
tick-distance=4
client-side-chunk-generation-enabled=false
content-log-console-output-enabled=true
content-log-level=info
",
        SERVER_SUITE.seed
    )
}

/// Stock BDS exposes elapsed tick intervals via Script API, including pacing.
fn tick_pack(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir.join("config/default"))?;
    fs::write(
        dir.join("config/default/permissions.json"),
        r#"{"allowed_modules":["@minecraft/server","@minecraft/common"]}"#,
    )?;
    let world = dir.join("worlds/benchmark");
    let pack = world.join("behavior_packs/cbench");
    let functions = pack.join("functions/cbench");
    fs::create_dir_all(&functions)?;
    for count in SERVER_SUITE.mob_counts {
        fs::write(
            functions.join(format!("mobs_{count}.mcfunction")),
            crate::workload::mob_commands(count),
        )?;
    }
    fs::write(
        functions.join("spread.mcfunction"),
        crate::workload::teleports(true),
    )?;
    fs::create_dir_all(pack.join("scripts"))?;

    let uuid = "a7bf1524-44ac-4f8b-adbf-596cb67b4344";
    let manifest = serde_json::json!({
        "format_version":2,
        "header":{"name":"Tick observer","description":"Benchmark timing","uuid":uuid,"version":[1,0,0],"min_engine_version":[1,21,100]},
        "modules":[{"type":"script","language":"javascript","uuid":"a7bf1524-44ac-4f8b-adbf-596cb67b4345","version":[1,0,0],"entry":"scripts/main.js"}],
        "dependencies":[{"module_name":"@minecraft/server","version":"2.0.0"}]
    });
    fs::write(pack.join("manifest.json"), manifest.to_string())?;
    fs::write(
        world.join("world_behavior_packs.json"),
        serde_json::json!([{"pack_id":uuid,"version":[1,0,0]}]).to_string(),
    )?;
    fs::write(
        pack.join("scripts/main.js"),
        r#"import {system,world} from "@minecraft/server";

system.runInterval(() => {
    console.warn("CB_TICK " + JSON.stringify([system.currentTick, world.getAllPlayers().length]));
}, 1);
system.afterEvents.scriptEventReceive.subscribe(e => {
    if (e.id === "cbench:store") {
        const dim = world.getDimension("overworld");
        const [x0,z0,x1,z1] = e.message.split(" ").map(Number);
        for (let x = x0; x <= x1; x++) for (let z = z0; z <= z1; z++) {
            const block = dim.getBlock({x:x*16, y:319, z:z*16});
            if (!block.isAir) throw new Error("expected empty column top");
            block.setType("minecraft:glass");
            block.setType("minecraft:air");
        }
        console.warn("CB_STORED");
    }
    if (e.id === "cbench:census") console.warn("CB_ENTITIES " + world.getDimension("overworld").getEntities({ excludeTypes: ["minecraft:player"] }).length);
});
"#,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_world_configs_keep_the_full_seed_and_loopback_port() {
        let config: toml::Value = toml::from_str(&unastar_config(20244)).unwrap();
        assert_eq!(
            config["world"]["generator"]["seed"].as_integer(),
            Some(SERVER_SUITE.seed as i64)
        );
        assert_eq!(
            config["server"]["bind_address"].as_str(),
            Some("127.0.0.1:20244")
        );
        let bds = bds_config(20244);
        let settings: std::collections::HashMap<_, _> = bds
            .lines()
            .map(|line| line.split_once('=').unwrap())
            .collect();
        assert_eq!(settings["server-ip"], "127.0.0.1");
        assert_eq!(settings["server-port"], "20244");
        assert_eq!(settings["server-portv6"], "20244");
        assert_eq!(settings["max-threads"], "0");
        assert_eq!(
            settings["level-seed"].parse::<u64>().unwrap(),
            SERVER_SUITE.seed
        );
    }

    #[test]
    fn bds_staging_excludes_existing_worlds_and_user_config() {
        let base = tempfile::tempdir().unwrap();
        let exe = base.path().join(executable("bedrock_server"));
        fs::write(&exe, []).unwrap();
        fs::create_dir(base.path().join("worlds")).unwrap();
        fs::write(base.path().join("worlds/stale"), []).unwrap();
        fs::write(base.path().join("allowlist.json"), "old").unwrap();
        fs::write(base.path().join("libexample.so.1.2"), "library").unwrap();
        let dest = tempfile::tempdir().unwrap();
        let install = Install {
            kind: ServerImplementation::Bds,
            binary: exe,
            revision: None,
            data: None,
            jar: None,
        };
        install.prepare(dest.path(), 20244).unwrap();
        assert!(!dest.path().join("worlds/stale").exists());
        assert_eq!(
            fs::read_to_string(dest.path().join("libexample.so.1.2")).unwrap(),
            "library"
        );
        assert_eq!(
            fs::read_to_string(dest.path().join("allowlist.json")).unwrap(),
            "[]"
        );
        let packs: serde_json::Value = serde_json::from_slice(
            &fs::read(
                dest.path()
                    .join("worlds/benchmark/world_behavior_packs.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(
                dest.path()
                    .join("worlds/benchmark/behavior_packs/cbench/manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(packs[0]["pack_id"], manifest["header"]["uuid"]);
    }

    #[test]
    fn discover_only_installed_release_targets() {
        let root = tempfile::tempdir().unwrap();
        let hash = "7".repeat(64);
        let tag = "unastar-v1.26.70.4";
        let manifest = serde_json::json!({"game_version":SUITE.bedrock_version,"tag":tag,
           "commit":"b".repeat(40),"protocol": PROTOCOL, "targets":{(target()):{"sha256":hash}}});
        fs::write(root.path().join("release.json"), manifest.to_string()).unwrap();
        assert!(releases(root.path()).unwrap().is_empty());
        let file = root
            .path()
            .join(format!("{tag}-{hash}"))
            .join(executable("unastar"));
        fs::create_dir(file.parent().unwrap()).unwrap();
        fs::write(&file, []).unwrap();
        assert_eq!(
            releases(root.path()).unwrap(),
            vec![(file.canonicalize().unwrap(), "b".repeat(40))]
        );
    }

    #[test]
    fn prefer_latest_numeric_version_on_the_current_target() {
        let root = tempfile::tempdir().unwrap();
        for (version, host) in [(9, target()), (10, target()), (11, "other-host".into())] {
            let tag = format!("unastar-v{}.{version}", SUITE.bedrock_version);
            let hash = "b".repeat(64);
            let revision = format!("{version:040x}");
            let manifest = serde_json::json!({"protocol":PROTOCOL,"game_version":SUITE.bedrock_version,
                "tag":tag,"commit":revision,"targets":{(host):{"sha256":hash}}});
            fs::write(
                root.path().join(format!("{tag}.json")),
                manifest.to_string(),
            )
            .unwrap();
            let dir = root.path().join(format!("{tag}-{hash}"));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join(executable("unastar")), []).unwrap();
        }
        let versions = releases(root.path()).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].1, format!("{:040x}", 10));
    }

    #[test]
    fn verify_both_protocol_and_bedrock_release() {
        for (version, protocol, ok) in [
            (SUITE.bedrock_version.as_str(), PROTOCOL, true),
            ("0.0.0", PROTOCOL, false),
            (&SUITE.bedrock_version, 0, false),
        ] {
            let data = serde_json::json!({"game_version":version,"protocol":protocol});
            assert_eq!(check_capabilities(&data.to_string()).is_ok(), ok);
        }
    }
}
