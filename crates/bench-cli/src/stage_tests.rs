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
fn a_new_stage_forgets_an_old_request() {
    let dir = root();
    fs::write(request_path(dir.path()), []).unwrap();
    assert!(!Stage::new(dir.path(), 1).unwrap().requested());
}
