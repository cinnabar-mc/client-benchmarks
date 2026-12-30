use super::*;

fn queued_server() -> Server {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    for tick in 1..=3 {
        writeln!(file, r#"{{"tick":{tick},"mspt_ms":6,"stages_ms":{{}},"players_online":1,"entities_total":0,"wire_bytes_out":32,"chunks_sent":2,"packets_dropped":0,"skipped_ticks":0}}"#).unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut process = Process::start(&mut Command::new("cat"), deadline).unwrap();
    // A disconnected channel makes any wait for a fresh tick fail immediately.
    process.lines = mpsc::channel().1;
    let mut server = Server::new(process, String::new(), true);
    server.log = Some(Log {
        input: BufReader::new(file.reopen().unwrap()),
        partial: vec![],
    });
    server
}

#[test]
fn prequeued_ticks_cannot_supply_warmup_or_the_measured_tick() {
    let mut server = queued_server();
    let err = server.begin().err().expect("accepted stale warmup");
    assert!(err.to_string().contains("server output closed"));
    assert_eq!(server.previous, Some(3));
}

#[test]
fn tick_observed_after_delivery_is_outside_the_window() {
    let mut server = queued_server();
    server.advance(1).unwrap();
    let start = Start {
        time: Instant::now() - Duration::from_millis(50),
        cpu: 0,
        index: 1,
    };
    server.advance(1).unwrap();
    let arrival = server.last_tick.unwrap();
    server.advance(1).unwrap();
    let window = server.finish(start, 1, None, arrival).unwrap();
    assert_eq!(window.ticks, 1);
    assert_eq!(window.wire_bytes_out, Some(32));
    assert_eq!(window.chunks_sent, Some(2));
    assert!((window.tps * window.tick_span_ms - 1000.).abs() < 1e-6);
}

#[test]
fn delivery_before_first_tick_records_only_the_trailing_interval() {
    let mut server = queued_server();
    let arrival = Instant::now();
    let start = Start {
        time: arrival - Duration::from_millis(5),
        cpu: 0,
        index: 0,
    };
    server.advance(1).unwrap();
    let window = server.finish(start, 1, None, arrival).unwrap();
    assert_eq!(window.ticks, 0);
    assert_eq!(window.tps, 0.);
    assert_eq!(window.wire_bytes_out, Some(0));
    assert_eq!(window.trailing_tick_ms, Some(6.));
}

#[test]
fn delayed_native_telemetry_cannot_extend_a_short_mob_run() {
    let mut server = queued_server();
    server.advance(1).unwrap();
    let end = server.last_tick.unwrap();
    let start = Start {
        time: end - Duration::from_millis(1),
        cpu: 0,
        index: 0,
    };
    let err = server.finish(start, 1, Some(0), end).err().unwrap();
    assert!(err.to_string().contains("delayed tick telemetry"));
}
