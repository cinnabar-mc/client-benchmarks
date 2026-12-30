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
        // On or off, never automatic.
        let far = if scene == Scene::Vista96Lod { 1 } else { 2 };
        assert_eq!(values["far_terrain_mode"], far, "{}", scene.name());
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

#[test]
fn simplified_terrain_is_refused_in_a_full_detail_video() {
    let capture = |horizon| json!({"render_distance": 96, "frames": 1, "complete": true, "horizon_lod_chunks": horizon});
    let error = check(&capture(json!(128)), Scene::Vista96Full, 1)
        .unwrap_err()
        .to_string();
    assert!(error.contains("full-detail"), "{error}");
    check(&capture(Value::Null), Scene::Vista96Full, 1).unwrap();
    // It reports only what lies beyond the loaded chunks, so both are possible here.
    for horizon in [json!(128), Value::Null] {
        check(&capture(horizon), Scene::Vista96Lod, 1).unwrap();
    }
}

#[cfg(unix)]
mod films {
    use super::*;
    use crate::unastar::tests::fake;

    /// Connects by creating a file for the fake server, and "films" at once. Logs every request.
    const MCP: &str = r#"#!/bin/sh
while read -r line; do
  printf '%s\n' "$line" >> DIR/requests.txt
  id=${line#*'"id":'}; id=${id%%,*}
  text=done
  case "$line" in
    *'"name":"connect"'*) : > DIR/connect;;
    *'"name":"record_start"'*)
      path=${line#*'"path":"'}; path=${path%%'"'*};;
    *'"screen"'*) LEAVE;;
    *'"name":"state"'*) text='{\"recording\":{\"frames\":9999}}';;
    *'"name":"record_stop"'*)
      : > "$path"
      echo '{"render_distance":12,"frames":9999,"complete":true}' > "${path%.mp4}.capture.json";;
  esac
  printf '%s\n' '{"id":'"$id"',"result":{"content":[{"type":"text","text":"'"$text"'"}]}}'
done
"#;

    /// Film with fake tools into `videos`. The shell runs `leave` once the client has loaded.
    /// Return the requests to the MCP server.
    fn film(scenes: &[Scene], videos: &str, leave: &str) -> (Result<()>, Vec<Value>) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let inputs = fake::inputs(dir.path());
        // The environment belongs to all tests, so put the path into the script.
        let connect = format!("#!/bin/sh\nFAKE_CONNECT={root}/connect\n");
        let server = fake::SERVER.replacen("#!/bin/sh\n", &connect, 1);
        fake::script(&inputs.server, &server);
        let mcp = dir.path().join("mcp");
        fake::script(&mcp, &MCP.replace("LEAVE", leave).replace("DIR", root));
        let worlds = dir.path().join("worlds");
        crate::worlds::prepare(scenes, &worlds, &inputs).unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        let options = Options {
            checkout: dir.path().into(),
            cinnabar: Some(inputs.server.clone()),
            cinnabar_mcp: Some(mcp),
            seconds: 1,
            speed: 64,
            size: [640, 360],
            fps: 20,
        };
        let out = dir.path().join(videos);
        let result = record(scenes, &worlds, &out, &inputs, &options);
        let requests = fs::read_to_string(dir.path().join("requests.txt")).unwrap();
        let requests = requests.lines().map(|l| serde_json::from_str(l).unwrap());
        (result, requests.collect())
    }

    fn arguments<'a>(requests: &'a [Value], tool: &str) -> Vec<&'a Value> {
        let calls = requests.iter().map(|request| &request["params"]);
        calls
            .filter(|call| call["name"] == tool)
            .map(|call| &call["arguments"])
            .collect()
    }

    #[test]
    fn a_cold_join_gets_a_profile_without_caches() {
        let scenes = [Scene::WarmJoin, Scene::ColdJoin, Scene::WarmJoin];
        let (result, requests) = film(&scenes, "videos", ":");
        result.unwrap();
        let launches = arguments(&requests, "launch_client");
        let homes: Vec<_> = launches
            .iter()
            .map(|launch| launch["env"]["CINNABAR_USER_ROOT"].as_str().unwrap())
            .collect();
        assert_eq!(homes[0], homes[2]);
        assert_ne!(homes[0], homes[1]);
    }

    #[test]
    fn a_client_that_leaves_fails_its_video() {
        let (result, _) = film(&[Scene::ColdJoin], "videos", ": > DIR/connect.leave");
        let error = result.unwrap_err().to_string();
        assert!(error.contains("not recorded: cold_join"), "{error}");
    }

    /// Cinnabar refuses a video path with `..`.
    #[test]
    fn a_relative_output_folder_reaches_the_client_without_parent_components() {
        let (result, requests) = film(&[Scene::ColdJoin], "sub/../videos", ":");
        result.unwrap();
        let start = arguments(&requests, "record_start")[0];
        let path = start["path"].as_str().unwrap();
        assert!(path.ends_with("videos/cold_join.mp4"), "{path}");
        assert!(!path.contains(".."), "{path}");
    }
}
