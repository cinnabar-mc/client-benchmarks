//! Runs the server and drives its console.
use crate::interrupt;
use anyhow::{Context, Result, bail, ensure};
use bench_scenes::{Area, Count, Pose, SEED, Step};
use bench_schema::SUITE;
use clap::Args;
use std::{
    collections::VecDeque,
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

/// The server binary and the game data that its terrain generator reads.
#[derive(Args, Clone, Debug)]
pub struct Runtime {
    /// The Unastar binary built from the suite's pinned revision. Defaults to UNASTAR_SERVER, then
    /// to PATH.
    #[arg(long, value_name = "PATH")]
    pub unastar: Option<PathBuf>,
    /// Dedicated server packs and definitions. Defaults to UNASTAR_BDS_DIR.
    #[arg(long, value_name = "DIR")]
    pub game_data: Option<PathBuf>,
    /// The Java Edition server JAR that the terrain generator reads. Defaults to
    /// UNASTAR_JAVA_SERVER_JAR.
    #[arg(long, value_name = "FILE")]
    pub java_jar: Option<PathBuf>,
}

/// Absolute paths, checked before anything starts.
pub struct Inputs {
    pub server: PathBuf,
    pub game_data: PathBuf,
    pub java_jar: PathBuf,
}

impl Runtime {
    pub fn resolve(&self) -> Result<Inputs> {
        let given = |path: &Option<PathBuf>, variable: &str| {
            let variable = || env::var_os(variable).map(PathBuf::from);
            path.clone().or_else(variable)
        };
        let input = |path: &Option<PathBuf>, variable: &str, flag: &str| {
            let path = given(path, variable)
                .with_context(|| format!("supply {flag} or set {variable}"))?;
            existing(&path).with_context(|| format!("{flag} does not exist"))
        };
        let on_path = || {
            let name = format!("unastar{}", env::consts::EXE_SUFFIX);
            let paths = env::var_os("PATH")?;
            env::split_paths(&paths)
                .map(|dir| dir.join(&name))
                .find(|file| file.is_file())
        };
        let server = given(&self.unastar, "UNASTAR_SERVER")
            .or_else(on_path)
            .context("supply --unastar or set UNASTAR_SERVER")?;
        Ok(Inputs {
            server: existing(&server).context("--unastar does not exist")?,
            game_data: input(&self.game_data, "UNASTAR_BDS_DIR", "--game-data")?,
            java_jar: input(&self.java_jar, "UNASTAR_JAVA_SERVER_JAR", "--java-jar")?,
        })
    }
}

/// The absolute form of a path that has to exist, without `..`, which Cinnabar refuses.
pub fn existing(path: &Path) -> Result<PathBuf> {
    ensure!(path.try_exists()?, "{} does not exist", path.display());
    // On Windows, `canonicalize` adds a `\\?\` prefix, and such a path accepts no forward slashes.
    // `absolute` already removes `..` there.
    let absolute = if cfg!(windows) {
        std::path::absolute(path)
    } else {
        path.canonicalize()
    };
    Ok(absolute?)
}

/// A save during a visit would disturb it, and every visit restores the world anyway.
pub const NO_AUTOSAVE: u16 = 0;

/// The complete server configuration. It is offline and takes players from this machine only.
pub fn config(
    radius: u16,
    autosave_seconds: u16,
    spawn: Option<(Pose, &str)>,
    needs_pack: bool,
) -> String {
    let mut text = format!(
        "[server]\ntransport = \"{}\"\nbind_address = \"{}\"\n\
         # Perlin moves to the IPv6 loopback address after joining, which this server ignores.\n\
         bind_address_v6 = \"\"\nmax_chunk_radius = {radius}\nlan_visibility = false\n\
         online_mode = false\nmax_players = 1\nallow_cheats = true\n\
         require_resource_packs = {needs_pack}\n",
        SUITE.transport, SUITE.endpoint
    );
    if let Some((_, gamemode)) = spawn {
        text += &format!("default_gamemode = \"{gamemode}\"\nforce_gamemode = true\n");
    }
    text += &format!("\n[autosave]\ninterval_seconds = {autosave_seconds}\n");
    text += &format!("\n[world.generator]\nkind = \"bedrock\"\nseed = {SEED}\n");
    if let Some((pose, _)) = spawn {
        let ([x, y, z], pitch, yaw) = (pose.at, pose.pitch, pose.yaw);
        text += &format!(
            "\n[[spawn_rules]]\nname = \"benchmark\"\nprevious_position = false\n\
             always_at_location = true\n\
             location = {{ x = {x:?}, y = {y:?}, z = {z:?}, yaw = {yaw}.0, pitch = {pitch}.0 }}\n"
        );
    }
    text
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub ok: bool,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Connected,
    Joined,
    Left,
    /// A connection ended. If its player had joined, `Left` follows.
    Dropped,
}

#[derive(Debug, PartialEq, Eq)]
enum Line {
    Ready,
    Answer(Answer),
    Event(Event),
    Failure(String),
}

/// Remove terminal colors.
fn plain(line: &str) -> String {
    let mut parts = line.split('\u{1b}');
    let mut text = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        text += part.split_once('m').map_or("", |(_, rest)| rest);
    }
    text
}

/// Read one line of the server log. Player names stay in the private log.
fn read_line(line: &str) -> Option<Line> {
    let line = plain(line);
    let mut words = line.split_ascii_whitespace();
    let (level, target) = (words.nth(1)?, words.next()?);
    let text = line.split_once(target)?.1.trim();
    match (level, target) {
        ("INFO" | "ERROR", "console:") => Some(Line::Answer(Answer {
            ok: level == "INFO",
            text: text.to_owned(),
        })),
        (_, "unastar::server::runtime:") if text.starts_with("Server ready") => Some(Line::Ready),
        (_, "unastar::server::runtime:") if text.starts_with("Connection accepted") => {
            Some(Line::Event(Event::Connected))
        }
        // The runtime logs "Player joined" earlier, when `@a` does not match the player yet.
        (_, "unastar::server::game:") if text.starts_with("Player spawned") => {
            Some(Line::Event(Event::Joined))
        }
        (_, "unastar::server::game:") if text.starts_with("Player despawned") => {
            Some(Line::Event(Event::Left))
        }
        ("ERROR", "unastar::server::runtime:") if text.starts_with("Handshake failed") => {
            Some(Line::Event(Event::Dropped))
        }
        (_, "unastar::network:")
            if [
                "Connection failed",
                "Client disconnected",
                "Client closed the connection",
            ]
            .iter()
            .any(|end| text.starts_with(end)) =>
        {
            Some(Line::Event(Event::Dropped))
        }
        // A connection that breaks concerns its client only.
        ("ERROR", target)
            if ["unastar::network", "jolyne", "tokio_nethernet"]
                .iter()
                .any(|module| target.starts_with(module)) =>
        {
            None
        }
        ("ERROR", "unastar::server::runtime:") if text.contains(" addr=") => None,
        ("ERROR", _) => Some(Line::Failure(line.clone())),
        _ if line.contains("panicked at") => Some(Line::Failure(line.clone())),
        _ => None,
    }
}

/// `/fill` and `/setblock` report an error when every block already matches.
fn harmless(answer: &Answer) -> bool {
    answer.ok || ["commands.fill.success", "commands.setblock.noChange"].contains(&&*answer.text)
}

const START: Duration = Duration::from_secs(120);
/// Stopping saves every chunk that is still in memory.
const STOP: Duration = Duration::from_secs(600);
const REPLY: Duration = Duration::from_secs(60);
const LOAD: Duration = Duration::from_secs(120);
/// Commands sent before reading their answers.
const BATCH: usize = 256;
/// The server keeps ten ticking areas of at most 100 chunks.
const AREAS: usize = 10;
const AREA_SIDE: usize = 10;
/// Areas that may be in memory at once. The server keeps each for five seconds after its release.
const UNSAVED: usize = 80;
const SAVE_POLL: Duration = Duration::from_millis(500);
/// Between two checks while nothing else happens.
const IDLE: Duration = Duration::from_millis(50);
/// Between two looks for an interruption.
const ALERT: Duration = Duration::from_millis(100);

pub struct Server {
    child: Child,
    console: ChildStdin,
    lines: Receiver<Line>,
    events: VecDeque<Event>,
}

impl Server {
    /// Start in `dir`, which holds `unastar.toml` and `worlds`. Wait until it takes players.
    /// Append to `log`, which can contain player names.
    pub fn start(inputs: &Inputs, dir: &Path, log: &Path) -> Result<Self> {
        let dir = existing(dir)?;
        let mut command = Command::new(&inputs.server);
        command
            .current_dir(&dir)
            .env("UNASTAR_CONFIG", dir.join("unastar.toml"))
            .env("UNASTAR_CACHE_DIR", dir.join("cache"))
            .env("UNASTAR_DATA_DIR", &inputs.game_data)
            .env("UNASTAR_BDS_DIR", &inputs.game_data)
            .env("UNASTAR_JAVA_SERVER_JAR", &inputs.java_jar)
            .env("RUST_LOG", "info")
            .env_remove("UNASTAR_JAVA_DATA_DIR");
        Self::spawn(command, log)
    }

    fn spawn(mut command: Command, log: &Path) -> Result<Self> {
        let mut log = File::options().create(true).append(true).open(log)?;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log.try_clone()?)
            .spawn()
            .context("Unastar could not start")?;
        let console = child.stdin.take().context("no console")?;
        let output = child.stdout.take().context("no server output")?;
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                let _ = writeln!(log, "{}", plain(&line));
                if let Some(line) = read_line(&line)
                    && sender.send(line).is_err()
                {
                    break;
                }
            }
        });
        let mut server = Self {
            child,
            console,
            lines,
            events: VecDeque::new(),
        };
        server
            .until(START, |line| matches!(line, Line::Ready).then_some(()))
            .context("Unastar did not start")?;
        Ok(server)
    }

    /// Read lines until one fits. Keep player events for later and stop at a server failure.
    fn until<T>(&mut self, wait: Duration, mut fits: impl FnMut(&Line) -> Option<T>) -> Result<T> {
        let deadline = Instant::now() + wait;
        loop {
            interrupt::check()?;
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left.min(ALERT)) {
                Ok(line) => {
                    if let Some(found) = fits(&line) {
                        return Ok(found);
                    }
                    match line {
                        Line::Event(event) => self.events.push_back(event),
                        Line::Failure(text) => bail!("Unastar failed: {text}"),
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
                Err(RecvTimeoutError::Timeout) => bail!("Unastar did not answer in time"),
                Err(RecvTimeoutError::Disconnected) => bail!("Unastar stopped"),
            }
        }
    }

    fn send(&mut self, lines: &[impl AsRef<str>]) -> Result<()> {
        let mut text = String::new();
        for line in lines {
            text += line.as_ref();
            text.push('\n');
        }
        self.console.write_all(text.as_bytes())?;
        Ok(self.console.flush()?)
    }

    fn answer(&mut self) -> Result<Answer> {
        self.until(REPLY, |line| match line {
            Line::Answer(answer) => Some(answer.clone()),
            _ => None,
        })
    }

    /// Send commands that each print one answer. Return the answers in order.
    pub fn ask(&mut self, commands: &[impl AsRef<str>]) -> Result<Vec<Answer>> {
        let mut answers = vec![];
        for batch in commands.chunks(BATCH) {
            self.send(batch)?;
            for command in batch {
                let answer = self.answer().with_context(|| command.as_ref().to_owned())?;
                answers.push(answer);
            }
        }
        Ok(answers)
    }

    /// Send commands and fail at the first one that does.
    pub fn run(&mut self, commands: &[impl AsRef<str>]) -> Result<()> {
        for (command, answer) in commands.iter().zip(self.ask(commands)?) {
            ensure!(
                harmless(&answer),
                "`{}` failed: {}",
                command.as_ref(),
                answer.text
            );
        }
        Ok(())
    }

    /// Add ticking areas for `tiles` and return them with their names.
    fn hold(&mut self, tiles: &[(usize, Area)]) -> Result<()> {
        let add = |(slot, tile): &(usize, Area)| {
            let [x, z] = tile.min.map(|v| v * 16);
            let [x1, z1] = tile.max.map(|v| v * 16 + 15);
            format!("tickingarea add {x} 0 {z} {x1} 0 {z1} bench_{slot}")
        };
        self.run(&tiles.iter().map(add).collect::<Vec<_>>())
    }

    fn release(&mut self, slots: impl Iterator<Item = usize>) -> Result<()> {
        let remove = |slot| format!("tickingarea remove bench_{slot}");
        self.run(&slots.map(remove).collect::<Vec<_>>())
    }

    /// Which areas have every chunk loaded.
    fn loaded(&mut self, tiles: &[(usize, Area)]) -> Result<Vec<bool>> {
        // Both boxes are above all terrain, so they differ only while chunks are missing.
        let test = |(_, tile): &(usize, Area)| {
            let [x, z] = tile.min.map(|v| v * 16);
            let [x1, z1] = tile.max.map(|v| v * 16 + 15);
            format!("testforblocks {x} 310 {z} {x1} 310 {z1} {x} 311 {z} all")
        };
        let answers = self.ask(&tiles.iter().map(test).collect::<Vec<_>>())?;
        Ok(answers.into_iter().map(|answer| answer.ok).collect())
    }

    /// Generate and save every chunk of an area of any size. `progress` gets the number of
    /// finished chunks.
    pub fn generate(&mut self, area: Area, mut progress: impl FnMut(u32)) -> Result<()> {
        let mut waiting = area.tiles(AREA_SIDE).into_iter();
        let mut free: Vec<_> = (0..AREAS).collect();
        let (mut active, mut saving) = (vec![], vec![]);
        let mut done = 0;
        let (mut last, mut asked) = (Instant::now(), Instant::now());
        loop {
            // The server generates faster than it saves and keeps the rest in memory.
            let room = UNSAVED.saturating_sub(active.len() + saving.len());
            let added: Vec<_> = std::iter::from_fn(|| {
                let tile = (!free.is_empty()).then(|| waiting.next())??;
                Some((free.pop()?, tile))
            })
            .take(room)
            .collect();
            self.hold(&added)?;
            active.extend(added);
            if active.is_empty() && saving.is_empty() {
                return Ok(());
            }
            let mut loaded = self.loaded(&active)?.into_iter();
            let (ready, rest): (Vec<_>, _) = active
                .into_iter()
                .partition(|_| loaded.next() == Some(true));
            active = rest;
            self.release(ready.iter().map(|(slot, _)| *slot))?;
            free.extend(ready.iter().map(|(slot, _)| *slot));
            let before = saving.len();
            // Saving takes seconds, so asking every tick would only slow the server down.
            if asked.elapsed() >= SAVE_POLL {
                asked = Instant::now();
                let mut kept = self.in_memory(&saving)?.into_iter();
                saving.retain(|tile: &Area| {
                    let keep = kept.next() == Some(true);
                    done += if keep { 0 } else { tile.chunks() };
                    keep
                });
            }
            if saving.len() < before {
                progress(done);
            }
            if saving.len() < before || !ready.is_empty() {
                last = Instant::now();
            }
            if active.is_empty() {
                std::thread::sleep(IDLE);
            }
            saving.extend(ready.into_iter().map(|(_, tile)| tile));
            ensure!(last.elapsed() < LOAD, "chunks did not load or save");
        }
    }

    /// Which areas still have chunks in memory. A chunk leaves it on its way to storage. Five of
    /// them stand for the area, because stopping the server saves any others.
    fn in_memory(&mut self, tiles: &[Area]) -> Result<Vec<bool>> {
        const SAMPLES: usize = 5;
        let test = |tile: &Area| {
            let ([x, z], [x1, z1]) = (tile.min, tile.max);
            let middle = [(x + x1).div_euclid(2), (z + z1).div_euclid(2)];
            [[x, z], [x1, z], middle, [x, z1], [x1, z1]]
                .map(|[x, z]| format!("testforblock {} 310 {} air", x * 16 + 8, z * 16 + 8))
        };
        let answers = self.ask(&tiles.iter().flat_map(test).collect::<Vec<_>>())?;
        let any = |samples: &[Answer]| samples.iter().any(|answer| answer.ok);
        Ok(answers.chunks(SAMPLES).map(any).collect())
    }

    /// Keep an area loaded while `work` runs.
    fn within(&mut self, area: Area, work: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let tiles: Vec<_> = area.tiles(AREA_SIDE).into_iter().enumerate().collect();
        ensure!(tiles.len() <= AREAS, "a build step is too large");
        self.hold(&tiles)?;
        let start = Instant::now();
        while self.loaded(&tiles)?.contains(&false) {
            ensure!(start.elapsed() < LOAD, "chunks did not load");
        }
        work(self)?;
        self.release(tiles.into_iter().map(|(slot, _)| slot))
    }

    pub fn step(&mut self, step: &Step) -> Result<()> {
        self.within(step.area, |server| server.run(&step.commands))
    }

    pub fn count(&mut self, count: &Count) -> Result<()> {
        self.within(count.area, |server| {
            server.tally(count.selector, count.expected)
        })
    }

    /// Require an exact number of loaded actors. They load after their chunks, so allow some time.
    pub fn tally(&mut self, selector: &str, expected: u16) -> Result<()> {
        const WAIT: Duration = Duration::from_secs(20);
        let start = Instant::now();
        loop {
            self.ask(&["scoreboard players set actors bench 0"])?;
            // `/execute` prints nothing unless it fails, so look for the second answer.
            let test = "commands.scoreboard.players.test";
            self.send(&[
                format!("execute as {selector} run scoreboard players add actors bench 1"),
                format!("scoreboard players test actors bench {expected} {expected}"),
            ])?;
            let answer = loop {
                let answer = self.answer()?;
                if answer.text.starts_with(test) {
                    break answer;
                }
            };
            if answer.ok {
                return Ok(());
            }
            ensure!(
                start.elapsed() < WAIT,
                "expected exactly {expected} of {selector}"
            );
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Return the next player event, or `None` after `wait`.
    pub fn event(&mut self, wait: Duration) -> Result<Option<Event>> {
        interrupt::check()?;
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(event));
        }
        match self.lines.recv_timeout(wait) {
            Ok(Line::Event(event)) => Ok(Some(event)),
            Ok(Line::Failure(text)) => bail!("Unastar failed: {text}"),
            Ok(_) | Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!("Unastar stopped"),
        }
    }

    /// Save the world and wait for a clean exit.
    pub fn stop(mut self) -> Result<()> {
        self.send(&["stop"])?;
        let deadline = Instant::now() + STOP;
        while Instant::now() < deadline {
            interrupt::check()?;
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "Unastar did not exit cleanly");
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        bail!("Unastar did not stop")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Write files below a world folder.
pub fn write_files(world: &Path, files: &[(String, Vec<u8>)]) -> Result<()> {
    for (path, contents) in files {
        let path = world.join(path);
        fs::create_dir_all(path.parent().context("no parent folder")?)?;
        fs::write(path, contents)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "unastar_tests.rs"]
pub mod tests;
