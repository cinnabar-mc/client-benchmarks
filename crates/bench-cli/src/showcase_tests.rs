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
