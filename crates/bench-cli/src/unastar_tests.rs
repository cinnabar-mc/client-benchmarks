use super::*;
use bench_scenes::Visit;
use bench_schema::Scene;

#[test]
fn server_lines_become_answers_and_events() {
    // Copied from the pinned server's log.
    let read = |line: &str| read_line(line).unwrap();
    let answer = |ok, text: &str| {
        Line::Answer(Answer {
            ok,
            text: text.into(),
        })
    };
    assert_eq!(
        read("2026-12-29T11:06:41.013177Z  INFO console: commands.testforblock.success"),
        answer(true, "commands.testforblock.success")
    );
    assert_eq!(
        read(
            "\u{1b}[2m2026-12-29T11:07:10.014309Z\u{1b}[0m \u{1b}[31mERROR\u{1b}[0m \u{1b}[2mconsole\u{1b}[0m\u{1b}[2m:\u{1b}[0m commands.testforblock.outOfWorld"
        ),
        answer(false, "commands.testforblock.outOfWorld")
    );
    assert_eq!(
        read(
            "2026-12-29T11:03:08.269066Z  INFO unastar::server::runtime: Server ready, entering tick loop"
        ),
        Line::Ready
    );
    for (text, event) in [
        (
            "runtime: Connection accepted addr=127.0.0.1:5",
            Event::Connected,
        ),
        (
            "game: Player spawned as ECS entity session_id=1",
            Event::Joined,
        ),
        ("game: Player despawned session_id=1", Event::Left),
        (
            "runtime: Handshake failed: Timeout addr=127.0.0.1:5",
            Event::Dropped,
        ),
    ] {
        let level = if event == Event::Dropped {
            "ERROR"
        } else {
            " INFO"
        };
        let line = format!("2026-12-29T11:03:08.269066Z {level} unastar::server::{text}");
        assert_eq!(read(&line), Line::Event(event));
    }
    for (level, text) in [
        (
            "ERROR",
            "Connection failed: Protocol error: timed out during spawn session_id=1",
        ),
        (
            " INFO",
            "Client disconnected session_id=1 reason=Disconnected message=\"\"",
        ),
        (" INFO", "Client closed the connection session_id=1"),
    ] {
        let line = format!("2026-12-30T01:10:34.357833Z {level} unastar::network: {text}");
        assert_eq!(read(&line), Line::Event(Event::Dropped));
    }
    for ignored in [
        "",
        "commands.tickingarea.inuse",
        "warning: vanilla_1.26.70/entities:stray.json: skipping unregistered base component x",
        "2026-12-29T11:05:19.148524Z  WARN unastar::world::generator::runtime: No Overworld climate report supplied.",
        "2026-12-29T11:05:19.233823Z  INFO unastar::server::game: Registries loaded",
        "2026-12-29T11:05:19.233823Z  INFO unastar::server::runtime: Player joined addr=127.0.0.1:5 name=PRIVATE",
        "2026-12-30T01:10:34.357833Z ERROR unastar::network: Send failed (immediate): Closed session_id=1",
    ] {
        assert_eq!(read_line(ignored), None, "{ignored}");
    }
    for failure in [
        "2026-12-29T11:05:19.2Z ERROR unastar::storage: could not write a chunk",
        "2026-12-29T11:05:19.2Z ERROR unastar::server::runtime: A listener has shut down",
        "thread 'main' panicked at src/main.rs:1:1:",
    ] {
        assert!(matches!(read(failure), Line::Failure(_)), "{failure}");
    }
}

#[test]
fn only_fills_without_a_change_may_fail() {
    let failed = |text: &str| Answer {
        ok: false,
        text: text.into(),
    };
    assert!(harmless(&failed("commands.fill.success")));
    assert!(harmless(&failed("commands.setblock.noChange")));
    assert!(!harmless(&failed("commands.fill.outOfWorld")));
    assert!(!harmless(&failed("commands.compare.failed")));
}

#[test]
fn every_visit_gets_an_offline_loopback_config_with_its_own_spawn() {
    for &scene in Scene::ALL {
        let rail = scene.rail();
        let visit = Visit::of(scene, rail.flight.then_some(32), 60);
        let text = config(
            rail.render_distance,
            NO_AUTOSAVE,
            Some((visit.anchor, visit.gamemode)),
            visit.needs_pack,
        );
        let toml: toml::Table = text.parse().unwrap();
        let server = &toml["server"];
        assert_eq!(server["bind_address"].as_str(), Some("127.0.0.1:19132"));
        assert_eq!(server["bind_address_v6"].as_str(), Some(""));
        assert_eq!(server["lan_visibility"].as_bool(), Some(false));
        assert_eq!(
            server["max_chunk_radius"].as_integer(),
            Some(rail.render_distance.into())
        );
        assert_eq!(toml["autosave"]["interval_seconds"].as_integer(), Some(0));
        let rule = &toml["spawn_rules"][0];
        assert_eq!(rule["previous_position"].as_bool(), Some(false));
        let eye = rule["location"]["y"].as_float().unwrap();
        if rail.join {
            assert_eq!(eye, 73.);
        }
        assert!((eye - visit.anchor.at[1]).abs() < 1e-9);
        assert_eq!(toml["world"]["generator"]["seed"].as_integer(), Some(12345));
    }
}

#[cfg(unix)]
pub mod fake {
    use super::*;

    /// Answers every command. Tests can fail a few times first, as while chunks or actors load.
    pub const SERVER: &str = r#"#!/bin/sh
echo "t INFO unastar::server::runtime: Server ready, entering tick loop"
mkdir -p worlds/default/db
echo data > worlds/default/db/000001.ldb
echo log > worlds/default/db/LOG
trap 'kill $! 2>/dev/null' EXIT
tests=0
if [ -n "$FAKE_CONNECT" ]; then
  # A client that connects whenever this file appears. It says how the join goes, by default well.
  # A killed server runs no trap, so look for it.
  (while kill -0 $$ 2>/dev/null; do
     if [ -e "$FAKE_CONNECT" ]; then
       how=$(cat "$FAKE_CONNECT"); rm "$FAKE_CONNECT"
       echo "t INFO unastar::server::runtime: Connection accepted addr=x"
       case "$how" in
         refused) echo "t ERROR unastar::server::runtime: Handshake failed: Timeout addr=x";;
         silent) ;;
         *) echo "t INFO unastar::server::game: Player spawned as ECS entity";;
       esac
     fi
     if [ -e "$FAKE_CONNECT.leave" ]; then
       rm "$FAKE_CONNECT.leave"
       echo "t INFO unastar::server::game: Player despawned session_id=1"
     fi
     sleep 0.02
   done) &
fi
while read -r line; do
  [ -z "$FAKE_LOG" ] || echo "$line" >> "$FAKE_LOG"
  case "$line" in
    stop) exit 0;;
    execute*) ;;
    join) echo "t INFO unastar::server::game: Player spawned as ECS entity";;
    leave) echo "t INFO unastar::server::game: Player despawned session_id=1";;
    "leave after "*)
      echo "t INFO console: commands.ok"
      sleep "${line##* }"
      echo "t INFO unastar::server::game: Player despawned session_id=1";;
    slow*) sleep 6; echo "t INFO console: commands.ok";;
    testforblocks*)
      tests=$((tests + 1))
      if [ $tests -le "${FAKE_LOADING:-0}" ]; then echo "t ERROR console: commands.generic.outOfWorld"
      else echo "t INFO console: commands.compare.success"; fi;;
    # A released chunk leaves the memory at once.
    testforblock\ *\ 310\ *) echo "t ERROR console: commands.testforblock.outOfWorld";;
    "scoreboard players test"*)
      tests=$((tests + 1))
      if [ $tests -le "${FAKE_LOADING:-0}" ]; then
        echo "t ERROR console: commands.scoreboard.players.test.failed"
      else echo "t INFO console: commands.scoreboard.players.test.success"; fi;;
    bad*) echo "t ERROR console: commands.generic.unknown";;
    crash*) echo "t ERROR unastar::storage: disk full";;
    die*) exit 1;;
    *) echo "t INFO console: commands.ok";;
  esac
done
"#;

    /// Write an executable script from another process. While this one holds it open, a test that
    /// starts a process at the same moment would keep it busy.
    pub fn script(path: &Path, text: &str) {
        let mut writer = Command::new("sh")
            .args(["-c", "cat > \"$0\" && chmod +x \"$0\""])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = writer.stdin.take().unwrap();
        input.write_all(text.as_bytes()).unwrap();
        drop(input);
        assert!(writer.wait().unwrap().success());
    }

    pub fn inputs(dir: &Path) -> Inputs {
        let server = dir.join("unastar");
        script(&server, SERVER);
        fs::create_dir(dir.join("data")).unwrap();
        fs::write(dir.join("data/pack.json"), "{}").unwrap();
        fs::write(dir.join("server.jar"), "jar").unwrap();
        Inputs {
            server,
            game_data: dir.join("data"),
            java_jar: dir.join("server.jar"),
        }
    }

    pub fn start(dir: &Path, loading: u32) -> Server {
        let mut command = Command::new(inputs(dir).server);
        let folder = dir.join("run");
        fs::create_dir(&folder).unwrap();
        command
            .current_dir(folder)
            .env("FAKE_LOG", dir.join("commands.txt"))
            .env("FAKE_CONNECT", dir.join("connect"))
            .env("FAKE_LOADING", loading.to_string());
        Server::spawn(command, &dir.join("server.log")).unwrap()
    }

    /// Make a player join or leave. The server prints no answer.
    pub fn player(server: &mut Server, event: &str) {
        server.send(&[event]).unwrap();
    }
}

#[test]
fn an_existing_path_loses_its_parent_components() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a", "b"] {
        fs::create_dir(dir.path().join(name)).unwrap();
    }
    let path = existing(&dir.path().join("a").join("..").join("b")).unwrap();
    assert!(path.is_absolute() && path.ends_with("b"));
    assert!(!path.components().any(|part| part.as_os_str() == ".."));
    assert!(existing(&dir.path().join("a/../c")).is_err());
}

#[cfg(unix)]
#[test]
fn a_killed_fake_server_leaves_no_process_behind() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = fake::start(dir.path(), 0);
    // After an answer, everything it starts is running.
    server.run(&["good"]).unwrap();
    drop(server);
    let folder = dir.path().to_string_lossy().into_owned();
    let start = Instant::now();
    loop {
        let list = Command::new("ps").args(["-axo", "args"]).output().unwrap();
        if !String::from_utf8_lossy(&list.stdout).contains(&folder) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "still running");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
#[test]
fn a_tally_waits_until_the_actors_are_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = fake::start(dir.path(), 3);
    server.tally("@e[tag=settled]", 5).unwrap();
    server.stop().unwrap();
    let commands = fs::read_to_string(dir.path().join("commands.txt")).unwrap();
    let test = "scoreboard players test actors bench 5 5";
    assert_eq!(commands.lines().filter(|line| *line == test).count(), 4);
}

#[cfg(unix)]
#[test]
fn a_failed_command_stops_the_build_and_names_itself() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = fake::start(dir.path(), 0);
    server.run(&["good 1", "good 2"]).unwrap();
    let error = server.run(&["good 3", "bad 4", "good 5"]).unwrap_err();
    assert!(error.to_string().contains("`bad 4` failed"), "{error}");
    // The answers still line up afterwards.
    server.run(&["good 6"]).unwrap();
    server.stop().unwrap();
}

#[cfg(unix)]
#[test]
fn a_server_failure_or_exit_is_never_mistaken_for_an_answer() {
    for (command, message) in [("crash now", "disk full"), ("die now", "Unastar stopped")] {
        let dir = tempfile::tempdir().unwrap();
        let mut server = fake::start(dir.path(), 0);
        let error = format!("{:#}", server.run(&[command]).unwrap_err());
        assert!(error.contains(message), "{error}");
    }
}

#[cfg(unix)]
#[test]
fn generation_covers_each_chunk_once_within_the_area_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = fake::start(dir.path(), 25);
    let area = Area {
        min: [-17, -3],
        max: [40, 27],
    };
    let mut seen = vec![];
    server.generate(area, |done| seen.push(done)).unwrap();
    server.stop().unwrap();
    assert_eq!(seen.last(), Some(&area.chunks()));
    assert!(seen.windows(2).all(|w| w[0] < w[1]));
    let commands = fs::read_to_string(dir.path().join("commands.txt")).unwrap();
    let (mut held, mut most, mut added) = (0, 0, 0);
    for line in commands.lines() {
        if line.starts_with("tickingarea add") {
            (held, added) = (held + 1, added + 1);
        } else if line.starts_with("tickingarea remove") {
            held -= 1;
        }
        most = most.max(held);
    }
    assert_eq!((held, added), (0, 6 * 4));
    assert!(most <= 10, "{most}");
}
