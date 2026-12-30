use super::*;
use bench_schema::Client;

fn slot(number: u16) -> Slot {
    Slot {
        number,
        speed_bps: None,
        client: Client::Cinnabar,
        scene: Scene::Overdraw,
    }
}
/// The run of a scene that started a while ago.
#[cfg(unix)]
pub fn started(ms_ago: u64) -> StagedRun {
    StagedRun {
        attempt: 1,
        started_ms: now_ms() - ms_ago,
    }
}
/// Write the state of a server that stages the first visit, in place like the server does.
pub fn pretend(root: &Path, attempt: u64, phase: Phase, started: bool) {
    let mut file = File::options();
    file.create(true).truncate(false).write(true);
    let mut file = file.open(state_path(root)).unwrap();
    let state = State {
        attempt,
        visit: 1,
        phase,
        beat_ms: now_ms(),
        started_ms: started.then(now_ms),
    };
    write(&mut file, state).unwrap();
}
/// `capture` with a collector that is ready.
fn begin(root: &Path, slot: Slot) -> Result<Option<StagedRun>> {
    super::begin(root, slot, || Ok(true))
}
fn until(what: impl Fn() -> bool) {
    let start = Instant::now();
    while !what() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(POLL);
    }
}
fn phase(root: &Path) -> Option<Phase> {
    Some(read_json::<State>(&state_path(root)).ok()?.phase)
}
fn root() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("server")).unwrap();
    dir
}

#[test]
fn a_capture_without_a_stage_starts_at_once() {
    let dir = root();
    assert_eq!(begin(dir.path(), slot(1)).unwrap(), None);
    // A stage that crashed leaves its file behind.
    let old = State {
        attempt: 1,
        visit: 1,
        phase: Phase::Ready,
        beat_ms: now_ms() - 60_000,
        started_ms: None,
    };
    fs::write(state_path(dir.path()), serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(begin(dir.path(), slot(1)).unwrap(), None);
    assert!(!request_path(dir.path()).exists());
    // One that ended well does so too.
    Stage::new(dir.path(), 1).unwrap().finish();
    assert_eq!(phase(dir.path()), Some(Phase::Finished));
    for next in [1, 2] {
        assert_eq!(begin(dir.path(), slot(next)).unwrap(), None);
    }
}

#[test]
fn a_capture_waits_for_the_warmup_and_starts_the_scene() {
    let dir = root();
    let stage = Stage::new(dir.path(), 3).unwrap();
    let run = std::thread::scope(|scope| {
        let capture = scope.spawn(|| begin(dir.path(), slot(3)));
        for early in [Phase::Joining, Phase::Warmup] {
            std::thread::sleep(POLL * 10);
            assert!(!capture.is_finished() && !stage.requested(), "{early:?}");
            stage.enter(early);
        }
        stage.enter(Phase::Ready);
        until(|| stage.requested());
        assert!(!capture.is_finished(), "the collector ran before the scene");
        stage.run(now_ms(), Phase::Running);
        capture.join().unwrap().unwrap().unwrap()
    });
    run.confirm(dir.path()).unwrap();
    stage.finish();
    run.confirm(dir.path()).unwrap();
    assert!(!request_path(dir.path()).exists());
}

#[test]
fn a_capture_waits_for_its_collector_before_it_starts_the_scene() {
    let dir = root();
    let stage = Stage::new(dir.path(), 3).unwrap();
    stage.enter(Phase::Ready);
    let ready = dir.path().join("ready");
    std::thread::scope(|scope| {
        let capture = scope.spawn(|| super::begin(dir.path(), slot(3), || Ok(ready.try_exists()?)));
        std::thread::sleep(POLL * 10);
        assert!(!stage.requested());
        fs::write(&ready, "").unwrap();
        until(|| stage.requested());
        stage.run(now_ms(), Phase::Running);
        assert!(capture.join().unwrap().unwrap().is_some());
    });
}

#[test]
fn a_waiting_capture_notices_another_run_of_the_server() {
    let dir = root();
    pretend(dir.path(), 1, Phase::Joining, false);
    std::thread::scope(|scope| {
        let capture = scope.spawn(|| begin(dir.path(), slot(1)));
        std::thread::sleep(POLL * 10);
        assert!(!capture.is_finished());
        pretend(dir.path(), 2, Phase::Ready, false);
        let error = capture.join().unwrap().unwrap_err().to_string();
        assert!(error.contains("started again"), "{error}");
        assert!(!request_path(dir.path()).exists());
    });
}

/// The first capture may still record while the operator tries again.
#[test]
fn a_later_run_of_the_server_never_confirms_an_earlier_capture() {
    let dir = root();
    let stage = Stage::new(dir.path(), 3).unwrap();
    stage.enter(Phase::Ready);
    let run = std::thread::scope(|scope| {
        let capture = scope.spawn(|| begin(dir.path(), slot(3)));
        until(|| stage.requested());
        stage.run(now_ms(), Phase::Running);
        capture.join().unwrap().unwrap().unwrap()
    });
    drop(stage);
    let refused = |expected: &str| {
        let error = run.confirm(dir.path()).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    };
    refused("left during the capture");
    let stage = Stage::new(dir.path(), 3).unwrap();
    refused("started again");
    stage.run(now_ms(), Phase::Running);
    until(|| phase(dir.path()) == Some(Phase::Running));
    refused("started again");
    stage.finish();
    refused("started again");
    // A new stage replaces the file, which is missing for a moment.
    fs::remove_file(state_path(dir.path())).unwrap();
    refused("started again");
}

#[test]
fn a_capture_refuses_another_visit_or_a_scene_that_already_ran() {
    let dir = root();
    let stage = Stage::new(dir.path(), 3).unwrap();
    let error = begin(dir.path(), slot(4)).unwrap_err().to_string();
    assert!(error.contains("staging visit 3"), "{error}");
    stage.run(now_ms(), Phase::Running);
    until(|| phase(dir.path()) == Some(Phase::Running));
    let error = begin(dir.path(), slot(3)).unwrap_err().to_string();
    assert!(error.contains("already ran"), "{error}");
}

/// Replacing a file can wait for the disk. The second state is shorter.
#[test]
fn a_state_overwrites_the_last_one() {
    let dir = root();
    let stage = Stage::new(dir.path(), 3).unwrap();
    let file = File::open(state_path(dir.path())).unwrap();
    for phase in [Phase::Connect, Phase::Ready] {
        stage.enter(phase);
        until(|| {
            (&file).rewind().unwrap();
            serde_json::from_reader::<_, State>(&file).is_ok_and(|state| state.phase == phase)
        });
    }
}

/// Fresh beats must not hide when the scene started.
#[test]
fn a_capture_that_hears_of_the_scene_too_late_fails() {
    let dir = root();
    let stage = Stage::new(dir.path(), 3).unwrap();
    stage.enter(Phase::Ready);
    std::thread::scope(|scope| {
        let capture = scope.spawn(|| begin(dir.path(), slot(3)));
        until(|| stage.requested());
        let started = now_ms() - 6_000;
        stage.run(started, Phase::Running);
        let error = capture.join().unwrap().unwrap_err().to_string();
        assert!(error.contains("ms apart"), "{error}");
        // The stage kept writing, but never another start time.
        std::thread::sleep(BEAT * 3);
        let state: State = read_json(&state_path(dir.path())).unwrap();
        assert_eq!(state.started_ms, Some(started));
        assert!(state.beat_ms > started + 7_000);
    });
}

#[test]
fn a_failed_stage_stops_a_waiting_capture() {
    let dir = root();
    let stage = Stage::new(dir.path(), 3).unwrap();
    std::thread::scope(|scope| {
        let capture = scope.spawn(|| begin(dir.path(), slot(3)));
        std::thread::sleep(POLL * 5);
        drop(stage);
        let error = capture.join().unwrap().unwrap_err().to_string();
        assert!(error.contains("`serve` failed"), "{error}");
    });
    // It says nothing about another visit, which may run without a stage.
    assert_eq!(begin(dir.path(), slot(4)).unwrap(), None);
    // The next attempt starts over.
    let stage = Stage::new(dir.path(), 3).unwrap();
    assert_eq!(phase(dir.path()), Some(Phase::Starting));
    stage.finish();
}

#[test]
fn a_new_stage_forgets_an_old_request() {
    let dir = root();
    fs::write(request_path(dir.path()), []).unwrap();
    assert!(!Stage::new(dir.path(), 1).unwrap().requested());
}

#[cfg(unix)]
mod visits {
    use super::*;
    use crate::unastar::tests::fake;

    fn quick() -> Timing {
        let ms = Duration::from_millis;
        Timing {
            settle: ms(60),
            pause: ms(20),
            warmup: ms(60),
            // A capture needs a moment to notice the start.
            window: ms(1_000),
            tail: ms(20),
            expiry: None,
        }
    }

    /// Play a visit on a fake server while `capture` runs beside it. Return the commands.
    fn play_with(
        scene: Scene,
        events: &[&str],
        capture: impl FnOnce(&Path) + Send,
    ) -> (Result<()>, Vec<String>) {
        let visit = Visit::of(scene, None, 60);
        play_visit(scene, &visit, &quick(), events, capture)
    }

    fn play_visit(
        scene: Scene,
        visit: &Visit,
        timing: &Timing,
        events: &[&str],
        capture: impl FnOnce(&Path) + Send,
    ) -> (Result<()>, Vec<String>) {
        let dir = root();
        let mut server = fake::start(dir.path(), 0);
        for event in events {
            fake::player(&mut server, event);
        }
        let slot = Slot { scene, ..slot(1) };
        let stage = Stage::new(dir.path(), 1).unwrap();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| capture(dir.path()));
            let result = play(&mut server, &stage, slot, visit, timing);
            if result.is_ok() {
                stage.finish();
            }
            result
        });
        // A scene without commands leaves no log.
        let commands = fs::read_to_string(dir.path().join("commands.txt")).unwrap_or_default();
        (result, commands.lines().map(str::to_owned).collect())
    }

    #[test]
    fn a_visit_poses_warms_up_and_moves_only_with_the_capture() {
        let (result, commands) = play_with(Scene::DenseBase, &["join"], |root| {
            assert!(begin(root, slot(1)).unwrap().is_some());
        });
        result.unwrap();
        let visit = Visit::of(Scene::DenseBase, None, 60);
        let place = |wanted: &String| commands.iter().position(|c| c == wanted).unwrap();
        let last = |wanted: &String| commands.iter().rposition(|c| c == wanted).unwrap();
        // The pose repeats while the client loads, then the chests appear, then the rail starts.
        assert!(place(&visit.pose[0]) < last(&visit.pose[0]));
        assert!(last(&visit.pose[0]) < place(&visit.warmup[0]));
        assert!(place(visit.warmup.last().unwrap()) < place(&visit.start[0]));
        assert_eq!(commands.last(), visit.start.last());
    }

    #[test]
    fn a_client_that_leaves_early_fails_the_visit() {
        let (result, commands) = play_with(Scene::DenseBase, &["join", "leave"], |_| ());
        let error = result.unwrap_err().to_string();
        assert!(error.contains("left the server"), "{error}");
        assert!(!commands.contains(&Visit::of(Scene::DenseBase, None, 60).start[0]));
    }

    #[test]
    fn a_join_starts_the_capture_before_the_client_connects() {
        for (scene, events) in [
            (Scene::ColdJoin, &[][..]),
            (Scene::WarmJoin, &["join", "leave"][..]),
        ] {
            let (result, commands) = play_with(scene, events, |root| {
                std::thread::scope(|scope| {
                    let capture = scope.spawn(|| begin(root, slot(1)));
                    while !request_path(root).exists() {
                        std::thread::sleep(POLL);
                    }
                    assert!(!capture.is_finished(), "nothing connected yet");
                    fs::write(root.join("connect"), "").unwrap();
                    let run = capture.join().unwrap().unwrap().unwrap();
                    until(|| phase(root) == Some(Phase::Finished));
                    run.confirm(root).unwrap();
                });
            });
            result.unwrap();
            assert_eq!(commands, events, "{} sends no camera", scene.name());
        }
    }

    /// The collector records the menu then, which must not count as a join.
    #[test]
    fn a_join_that_fails_or_never_ends_fails_the_visit_and_its_capture() {
        for (how, expected) in [("refused", "failed to join"), ("silent", "did not join")] {
            let timing = Timing {
                window: Duration::from_secs(2),
                ..quick()
            };
            let visit = Visit::of(Scene::ColdJoin, None, 60);
            let (result, _) = play_visit(Scene::ColdJoin, &visit, &timing, &[], |root| {
                std::thread::scope(|scope| {
                    let capture = scope.spawn(|| begin(root, slot(1)));
                    until(|| request_path(root).exists());
                    // Complete before the server sees it.
                    fs::write(root.join("arrival"), how).unwrap();
                    fs::rename(root.join("arrival"), root.join("connect")).unwrap();
                    // A refusal can be over before the capture learns of the start.
                    let outcome = capture.join().unwrap().and_then(|run| {
                        let run = run.unwrap();
                        assert!(run.confirm(root).is_err());
                        until(|| phase(root) == Some(Phase::Failed));
                        run.confirm(root)
                    });
                    assert!(outcome.is_err());
                });
            });
            let error = result.unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn a_client_that_connects_before_the_capture_fails_the_visit() {
        let (result, _) = play_with(Scene::ColdJoin, &[], |root| {
            fs::write(root.join("connect"), "").unwrap();
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("before `capture` started"), "{error}");
    }

    #[test]
    fn a_server_that_starts_the_scene_slowly_fails_the_capture() {
        let mut visit = Visit::of(Scene::DenseBase, None, 60);
        visit.start = vec!["slow start".into()];
        let timing = Timing {
            window: Duration::from_secs(8),
            ..quick()
        };
        let (_, commands) = play_visit(Scene::DenseBase, &visit, &timing, &["join"], |root| {
            let error = begin(root, slot(1)).unwrap_err().to_string();
            assert!(error.contains("ms apart"), "{error}");
        });
        assert_eq!(commands.last().unwrap(), "slow start");
    }

    #[test]
    fn a_client_that_leaves_during_the_window_fails_the_visit_and_its_capture() {
        let mut visit = Visit::of(Scene::DenseBase, None, 60);
        visit.start.push("leave after 2".into());
        let timing = Timing {
            window: Duration::from_secs(20),
            ..quick()
        };
        let (result, _) = play_visit(Scene::DenseBase, &visit, &timing, &["join"], |root| {
            let run = begin(root, slot(1)).unwrap().unwrap();
            until(|| phase(root) == Some(Phase::Failed));
            let error = run.confirm(root).unwrap_err().to_string();
            assert!(error.contains("left during the capture"), "{error}");
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("left during the window"), "{error}");
    }

    #[test]
    fn a_client_may_leave_after_the_window() {
        let mut visit = Visit::of(Scene::DenseBase, None, 60);
        visit.start.push("leave after 2".into());
        let timing = Timing {
            tail: Duration::from_secs(20),
            ..quick()
        };
        let start = Instant::now();
        let (result, _) = play_visit(Scene::DenseBase, &visit, &timing, &["join"], |root| {
            assert!(begin(root, slot(1)).unwrap().is_some());
        });
        result.unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_scene_that_would_decay_during_the_window_never_starts() {
        let visit = Visit::of(Scene::Items1024, None, 60);
        let real = Timing::of(Scene::Items1024, &visit);
        let waits = real.expiry.unwrap() - real.warmup - real.window - real.tail;
        assert_eq!(waits, Duration::from_secs(200));
        let timing = Timing {
            expiry: Some(Duration::from_millis(1_500)),
            ..quick()
        };
        let (result, commands) = play_visit(Scene::Items1024, &visit, &timing, &["join"], |root| {
            until(|| phase(root) == Some(Phase::Failed));
            assert!(begin(root, slot(1)).is_err());
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("would decay"), "{error}");
        // It dropped the items in the visit and counted them.
        assert!(commands.contains(&"function bench/items_0".to_owned()));
        assert!(commands.contains(&"scoreboard players test actors bench 1024 1024".to_owned()));
    }

    /// `capture` used to run without the server when it came first.
    #[test]
    fn a_capture_waits_while_the_server_still_starts() {
        let dir = tempfile::tempdir().unwrap();
        let mut inputs = fake::inputs(dir.path());
        let worlds = dir.path().join("worlds");
        crate::worlds::prepare(&[Scene::Overdraw], &worlds, &inputs).unwrap();
        // A server that takes a while and then fails.
        inputs.server = dir.path().join("slow");
        fake::script(&inputs.server, "#!/bin/sh\nsleep 1\nexit 1\n");
        let input = dir.path().join("input");
        let plan = bench_schema::Plan {
            suite: SUITE.clone(),
            profile: bench_schema::Profile::Competitive1080,
            collector: bench_schema::Collector::MetalHud,
            clients: vec![Client::Cinnabar, Client::Perlin],
            scenes: vec![Scene::Overdraw],
        };
        crate::adapters::plan(&plan, Some(&input)).unwrap();
        std::thread::scope(|scope| {
            let serve = scope.spawn(|| serve(&input, 1, &worlds, &inputs));
            until(|| input.join("server/server.log").exists());
            // An error, not a capture without a stage.
            assert!(begin(&input, slot(1)).is_err());
            assert!(serve.join().unwrap().is_err());
        });
    }
}
