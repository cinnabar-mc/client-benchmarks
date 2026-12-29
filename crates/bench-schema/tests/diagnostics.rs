use bench_schema::*;

const TEXT: &str = "Cinnabar performance report
[Build & OS]
Version: private | commit private
[Hardware]
CPU: username /Users/alice/chats
[Display]
Present mode: Immediate | frame latency 2 | VRR: off
[Last 60 seconds]
FPS: 999999 average | 1 1% low | 60 s measured
Main thread: 13.25 ms median | 25.50 ms p99
Render thread: 6.00 ms median | 8.00 ms p99
GPU: not measured
GPU passes (last timed frame, overlapping on Metal): gpu_terrain_solid 2.12 ms, private 0.25 ms
Slowest stages (mean per frame): world_stream 2.50 ms, actor_preparation 4.20 ms, alice 1.22 ms
Slow frames: 31 | hitches 7 | hard hitches 2
Slowest stages before main ended (mean per hard hitch): world_stream 9.25 ms
[Critical-path frame map]
- render_tail 1.23 ms
   - input_pacing_wait 0.42 ms
- unattributed 1.11 ms";

#[test]
fn native_report_redaction_is_a_projection() {
    let r = DiagnosticStageReport::redact(&TEXT.replace('\n', "\r\n")).unwrap();
    assert_eq!(r.main_thread.unwrap().median_ms, 13.25);
    assert_eq!(r.render_thread.unwrap().p99_ms, 8.);
    assert_eq!(r.gpu, None);
    assert_eq!(r.present_mode, Some(PresentMode::Immediate));
    assert_eq!((r.hitches, r.hard_hitches), (Some(7), Some(2)));
    assert_eq!(r.actor_preparation, Some(4.2));
    assert_eq!(r.render_tail, Some(1.23));
    assert_eq!(r.frame_map[&Stage::RenderTail], 1.23);
    assert_eq!(r.gpu_passes[&Stage::GpuTerrainSolid], 2.12);
    assert_eq!(r.input_pacing_wait, Some(0.42));
    assert_eq!(r.slowest_stages[&Stage::WorldStream], 2.50);
    assert_eq!(r.hard_hitch_stages[&Stage::WorldStream], 9.25);
    let s = serde_json::to_string(&r).unwrap();
    for token in ["alice", "private", "/Users", "999999", "FPS", "username"] {
        assert!(!s.contains(token));
    }
    assert_eq!(DiagnosticStageReport::redact(&s).unwrap(), r);
}

#[test]
fn summary_supports_additional_measured_counters() {
    let r = DiagnosticStageReport::redact(
        r#"{"chunks":432,"ui_draws":92,"gpu":{"median_ms":11,"p99_ms":22}}"#,
    )
    .unwrap();
    assert_eq!((r.chunks, r.ui_draws), (Some(432), Some(92)));
    assert_eq!(r.gpu.unwrap().p99_ms, 22.);
}
#[test]
fn invalid_reports_and_open_ended_labels_are_rejected() {
    for s in [
        "FPS: 123",
        "Cinnabar performance report\n[Last 60 seconds]\nNo focused frames measured yet",
        &TEXT.replace("13.25", "NaN"),
        &TEXT.replace("25.50", "3.00"),
        &TEXT.replace("2.50", "-1.5"),
        r#"{"slowest_stages":{"username":3.4}}"#,
        r#"{"actor_preparation":0.42,"path":"/Users/private"}"#,
        r#"{"actor_preparation":-2}"#,
        r#"{"render_tail":2,"present_mode":"alice"}"#,
    ] {
        assert!(DiagnosticStageReport::redact(s).is_err());
    }
}

#[test]
fn only_native_gpu_stage_names_are_retained() {
    let report=DiagnosticStageReport::redact(&format!("{TEXT}\n- opaque 4.00 ms\n- transparent 1.00 ms\n- gpu_opaque 2.12 ms\n- gpu_transparent 0.15 ms")).unwrap();
    let map = serde_json::to_value(report.frame_map).unwrap();
    assert!(map.get("opaque").is_none() && map.get("transparent").is_none());
    assert_eq!(map["gpu_opaque"], 2.12);
    assert_eq!(map["gpu_transparent"], 0.15);
}
