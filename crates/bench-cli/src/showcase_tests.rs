use super::*;

#[test]
fn sizes_are_even_pairs() {
    assert_eq!(size("1920x1080"), Ok([1920, 1080]));
    for bad in [
        "",
        "1920",
        "1920x",
        "1921x1080",
        "0x0",
        "1920x1080x60",
        "99999x1080",
        "-2x4",
    ] {
        assert!(size(bad).is_err(), "{bad}");
    }
}

#[test]
fn the_client_films_each_scene_at_its_own_distance_and_hud() {
    for &scene in Scene::ALL {
        let values = &settings(scene)["values"];
        assert_eq!(values["render_distance"], scene.rail().render_distance);
        let shown = [Scene::HudUi, Scene::Armor200].contains(&scene);
        assert_eq!(values["hide_hud"], u8::from(!shown), "{}", scene.name());
    }
}

#[cfg(unix)]
fn mcp(script: &str) -> Result<Mcp> {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    Mcp::start(command)
}

#[cfg(unix)]
#[test]
fn tool_errors_and_a_lost_server_fail_the_recording() {
    // Reply to `initialize`, skip a notification, then answer three calls.
    let mut mcp = mcp(r#"
read -r line; echo '{"jsonrpc":"2.0","id":1,"result":{}}'
read -r line; echo '{"jsonrpc":"2.0","method":"note"}'
echo '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"done"}],"isError":false}}'
read -r line; echo '{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"no encoder"}],"isError":true}}'
read -r line; echo '{"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"unknown method"}}'
read -r line
"#)
    .unwrap();
    assert_eq!(mcp.call("state", json!({})).unwrap(), "done");
    for expected in [
        "record_start: no encoder",
        "unknown method",
        "cinnabar-mcp stopped",
    ] {
        let error = mcp.call("record_start", json!({})).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[cfg(unix)]
#[test]
fn a_failed_recording_lets_the_mcp_server_close_its_game() {
    let dir = tempfile::tempdir().unwrap();
    let closed = dir.path().join("closed");
    let script = format!(
        r#"read -r line; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'; cat > /dev/null; : > '{}'"#,
        closed.display()
    );
    drop(mcp(&script).unwrap());
    assert!(closed.exists());
}

#[cfg(unix)]
#[test]
fn a_stalled_client_finishes_its_clip_before_the_stop() {
    let fill = |recordings: &[Value], patience| {
        let reply = |(i, recording): (usize, &Value)| {
            let text = json!({"recording": recording}).to_string();
            json!({"id": i + 2, "result": {"content": [{"type": "text", "text": text}]}})
                .to_string()
        };
        let mut command = Command::new("sh");
        command
            .args(["-c", r#"printf '%s\n' "$@"; cat > /dev/null"#, "sh"])
            .arg(r#"{"id":1,"result":{}}"#)
            .args(recordings.iter().enumerate().map(reply));
        fill(&mut Mcp::start(command).unwrap(), 160, patience).map_err(|e| e.to_string())
    };
    let [short, whole] = [17, 163].map(|frames| json!({ "frames": frames }));
    let patient = Duration::from_secs(60);
    assert_eq!(
        fill(&[short.clone(), short.clone(), whole], patient),
        Ok(())
    );
    let error = fill(&[short], Duration::ZERO).unwrap_err();
    assert!(error.contains("17 of 160 frames"), "{error}");
    let error = fill(&[Value::Null], patient).unwrap_err();
    assert!(error.contains("stopped recording"), "{error}");
}

#[test]
fn a_video_at_another_distance_or_cut_short_is_refused() {
    fn capture(distance: u16, frames: u16, complete: bool) -> Value {
        json!({"render_distance": distance, "frames": frames, "complete": complete})
    }
    let check = |capture| check(&capture, Scene::Mobs500, 160).map_err(|e| e.to_string());
    assert_eq!(check(capture(12, 160, true)), Ok(()));
    let error = check(capture(10, 160, true)).unwrap_err();
    assert!(error.contains("10 chunks instead of 12"), "{error}");
    for bad in [
        capture(12, 17, true),
        capture(12, 160, false),
        json!({"render_distance": 12, "complete": true}),
        json!({}),
    ] {
        assert!(check(bad.clone()).is_err(), "{bad}");
    }
}
