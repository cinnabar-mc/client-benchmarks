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
fn root() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("server")).unwrap();
    dir
}

#[test]
fn a_capture_without_a_stage_starts_at_once() {
    let dir = root();
    assert!(!begin(dir.path(), slot(1)).unwrap());
    // A stage that crashed leaves its file behind.
    let old = State {
        visit: 1,
        phase: Phase::Ready,
        beat_ms: now_ms() - 60_000,
    };
    fs::write(state_path(dir.path()), serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(!begin(dir.path(), slot(1)).unwrap());
    assert!(!request_path(dir.path()).exists());
}

#[test]
fn a_capture_waits_for_the_warmup_and_starts_the_scene() {
    let dir = root();
    let mut stage = Stage::new(dir.path(), 3).unwrap();
    stage.enter(Phase::Warmup).unwrap();
    std::thread::scope(|scope| {
        let capture = scope.spawn(|| begin(dir.path(), slot(3)));
        std::thread::sleep(POLL * 10);
        assert!(!stage.requested(), "the warmup was cut short");
        stage.enter(Phase::Ready).unwrap();
        let start = Instant::now();
        while !stage.requested() {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(POLL);
        }
        assert!(!capture.is_finished(), "the collector ran before the scene");
        stage.enter(Phase::Running).unwrap();
        assert!(capture.join().unwrap().unwrap());
    });
    drop(stage);
    assert_eq!(fs::read_dir(dir.path().join("server")).unwrap().count(), 0);
}

#[test]
fn a_capture_refuses_another_visit_or_a_scene_that_already_ran() {
    let dir = root();
    let mut stage = Stage::new(dir.path(), 3).unwrap();
    let error = begin(dir.path(), slot(4)).unwrap_err().to_string();
    assert!(error.contains("staging visit 3"), "{error}");
    stage.enter(Phase::Running).unwrap();
    let error = begin(dir.path(), slot(3)).unwrap_err().to_string();
    assert!(error.contains("already ran"), "{error}");
}

#[test]
fn a_state_overwrites_the_last_one_because_replacing_a_file_can_wait_for_the_disk() {
    let dir = root();
    let mut stage = Stage::new(dir.path(), 3).unwrap();
    let mut file = File::open(state_path(dir.path())).unwrap();
    // The second one is shorter.
    for phase in [Phase::Connect, Phase::Ready] {
        stage.enter(phase).unwrap();
        file.rewind().unwrap();
        let state: State = serde_json::from_reader(&file).unwrap();
        assert_eq!(state.phase, phase);
    }
}

#[test]
fn a_capture_that_hears_of_the_scene_too_late_fails() {
    let dir = root();
    let mut stage = Stage::new(dir.path(), 3).unwrap();
    stage.enter(Phase::Ready).unwrap();
    std::thread::scope(|scope| {
        let capture = scope.spawn(|| begin(dir.path(), slot(3)));
        let start = Instant::now();
        while !stage.requested() {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(POLL);
        }
        // As if the disk had held this back for two seconds.
        let late = State {
            visit: 3,
            phase: Phase::Running,
            beat_ms: now_ms() - 2_000,
        };
        fs::write(state_path(dir.path()), serde_json::to_vec(&late).unwrap()).unwrap();
        let error = capture.join().unwrap().unwrap_err().to_string();
        assert!(error.contains("before the collector"), "{error}");
    });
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
            window: ms(60),
        }
    }

    /// Play a visit on a fake server while `capture` runs beside it. Return the commands.
    fn play_with(
        scene: Scene,
        events: &[&str],
        capture: impl FnOnce(&Path) + Send,
    ) -> (Result<()>, Vec<String>) {
        let dir = root();
        let mut server = fake::start(dir.path(), 0);
        for event in events {
            fake::player(&mut server, event);
        }
        let visit = Visit::of(scene, None, 60);
        let slot = Slot { scene, ..slot(1) };
        let mut stage = Stage::new(dir.path(), 1).unwrap();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| capture(dir.path()));
            play(&mut server, &mut stage, slot, &visit, &quick())
        });
        // A scene without commands leaves no log.
        let commands = fs::read_to_string(dir.path().join("commands.txt")).unwrap_or_default();
        (result, commands.lines().map(str::to_owned).collect())
    }

    #[test]
    fn a_visit_poses_warms_up_and_moves_only_with_the_capture() {
        let (result, commands) = play_with(Scene::DenseBase, &["join"], |root| {
            assert!(begin(root, slot(1)).unwrap());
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
                    assert!(capture.join().unwrap().unwrap());
                });
            });
            result.unwrap();
            assert_eq!(commands, events, "{} sends no camera", scene.name());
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
}
