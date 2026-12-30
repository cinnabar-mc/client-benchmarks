# First local spike

Use a trusted release of each client and the same local snapshot for every visit. Keep the raw directory private. Run the commands from a fresh directory with the CLI and Unastar on PATH.

## Prepare one host

1. Check `unastar --capabilities` for 1.26.70 and NetherNet. Independently check the Unastar build against the revision printed by `client-benchmarks doctor`. The capability line cannot establish a commit.
2. Generate the plan below. It compares Cinnabar and Perlin by default. It creates a loopback server configuration under `input/server`, private recording folders, a settings target and the census specification. Build its world with `client-benchmarks prepare --worlds worlds --scenes vista_12` as described in the [README](README.md#scene-worlds).
3. In a second terminal, run `client-benchmarks serve input --visit 1 --worlds worlds` and connect to `127.0.0.1:19132` when it asks. It restores the world, sets the pose and warms up for 30 s. Confirm that each client follows the pose. To run a `vista_*` visit by hand instead, copy its world to `input/server/worlds/default`, start `unastar` in `input/server`, enter the printed commands in its console with `@a` in place of `@s` and time the warmup yourself. Other scenes need the scripts that `serve` adds.
4. Record Cinnabar, Perlin, Perlin, Cinnabar in that order. Serve each visit anew and reset caches consistently. Verify the actual profile and take the untimed census while the scene waits. Start with the static `vista_12` overlook. Hide the HUD for the calibration image.
5. Follow the plan’s timed HUD setting. Show the in-game HUD for `hud_ui` and `armor_200` and hide it for all other scenes. Start `capture` at any time after `serve`. It waits for the warmup and starts the scene. Without `serve`, start it after the 30 s warmup. Keep the client focused for the entire 60 s capture. Use a second terminal over SSH, a delayed command or a second operator. For a delayed command, refocus before the warmup begins.

## Windows RX 570

Put the [PresentMon console application](https://github.com/GameTechDev/PresentMon/blob/main/README-ConsoleApplication.md) version 2.3 or newer on PATH as `PresentMon.exe`. Use PowerShell with permission to collect ETW events.

```powershell
client-benchmarks plan --collector presentmon --scenes vista_12 --out input
Get-Process | Where-Object MainWindowTitle | Select-Object Id, ProcessName
$visit = 1
$clientPid = [int](Read-Host 'Game process ID')
Start-Sleep -Seconds 35
client-benchmarks capture input --visit $visit --pid $clientPid
```

Repeat the capture block with visit 2, 3 and 4 and the current game PID. Use the default metrics with `--track_frame_type --process_id PID --timed 60 --terminate_after_timed`, as the wrapper does. Leave both metrics compatibility switches off. Check that the CSV includes `FrameType` and `MsBetweenPresents`. Release builds can label uninstrumented presents `Application`, so verify frame generation separately. For an existing capture place the single-swap-chain CSV in that visit's `presentmon.csv` and record the independently measured `wall_ms`.

## Mac mini

Use a native Metal build for each measured client. Confirm each build is available first. A single available client can exercise capture and inspection with the other slots missing. It cannot yield a paired result.

```sh
client-benchmarks plan --collector metal_hud --scenes vista_12 --out input
printf 'Path to game executable inside the app bundle: '
read -r game
MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1 CINNABAR_ASYNC_PRESENT=0 "$game" > input/game.log 2>&1 &
game_pid=$!
```

`CINNABAR_ASYNC_PRESENT=0` affects Cinnabar only. By default Cinnabar renders into an async mailbox and blits to the drawable at the display refresh rate. Metal HUD counts `presentDrawable:` calls, so it would report the refresh rate instead of the render rate. This is not the shipping default, so state it with any result.

After setup, start the delay and refocus the game. Repeat with the correct visit number and the PID of the actual rendering process. Check Activity Monitor if the launcher forks.

```sh
visit=1
sleep 35
client-benchmarks capture input --visit "$visit" --pid "$game_pid" --metal-log input/game.log
```

`--metal-log` reads the [Metal HUD](https://developer.apple.com/documentation/xcode/monitoring-your-metal-apps-graphics-performance) lines appended to that file during the 60 s window. It keeps only lines whose `process[pid:thread]` prefix matches `--pid`. Redirect both streams because the HUD writes to stderr in Cinnabar and stdout in Perlin. Without `--metal-log`, the wrapper uses `/usr/bin/log stream` filtered by PID and HUD prefix. macOS 27 replaces the intervals there with `<private>`, which fails capture, so use `--metal-log` on macOS 27 and newer. Leave the file alone during a capture, apart from the game appending to it. When the window ends, the wrapper compares every byte it has read, from the start of the file, with the file on disk. If those bytes were modified or truncated, or the file was replaced, the visit fails. Output written after the window ends is not read.

Metal writes a batch about once per second at 60 FPS. At high frame rates it writes one about every 100 frames, so several per second. Hold the static pose for a full batch before capture and through the last batch. For moving rails, synchronize the start and stop to batch boundaries on every client. The wrapper cannot align animation or trim partial windows. Import checks that each frame index step matches the batch size within two frames, and within about 1% over the trace. Larger gaps and repeated or backward batches fail. The one exception is the pair of adjacent lines that `log stream` writes for each batch on macOS 27, labelled `(libMTLHud.dylib)` and `[com.apple.metal.hud:Logging]`. A pair counts once if its date, process, thread and values are the same and its times are at most 1 ms apart. Import never fills in missing frames. Check elapsed coverage. The HUD prints two decimals, so an interval shown as `0.00` counts as 0.005 ms, its upper bound. A trace with more than 5% of these fails. Retry incomplete or misaligned visits using a fresh plan. An empty stream or preamble alone fails capture and leaves the slot free for retry. The HUD itself may change performance. Compare within this collector only.

## Linux

Use [MangoHud](https://github.com/flightlessmango/MangoHud) on Wayland with `MANGOHUD_CONFIG=log_interval=0,log_duration=60,output_folder=/path/to/private/logs`. Generate the same plan with `--collector mangohud`. MangoHud records by itself, so `capture` only starts the scene that `serve` runs:

```sh
client-benchmarks capture input --visit 1 --mangohud-logs /path/to/private/logs
```

It waits for the warmup and asks for the logging key, by default Shift_L+F2. The scene starts as soon as MangoHud creates its log, which it does with the first frame. It refuses a log that began earlier: stop that log, then capture again. `cold_join` and `warm_join` have no capture on Linux yet, because nobody can start the log exactly when the client connects. Put that per-frame CSV in the visit's `mangohud.csv` and supply measured `wall_ms`. Discard it if `serve` fails. Preserve the original `os,cpu,gpu,…` header, system information row and frame header. Aggregate logs are unsuitable.

## Complete the observations

Set real `ram_gib` and `refresh_hz` in `input/hardware.json`. CPU and GPU accept `other`, `apple_m1` through `apple_m4`, or respectively `ryzen5_3600` and `radeon_rx570`. Leave unlisted models as `other`. Keep the planned OS.

For each recorded visit, edit its `observation.json`. Keep the measured wall time written by `capture`, including tool start and stop overhead. Replace `settings` with the actual values using the shape of `target-vista_12.json`. Fill `generated_frames` and `unfocused_frames` with measured counts. Leave unknown observations null. Use this shape for `census` with actual readings. The following numbers are illustrative.

```json
{
  "vertical_fov": 70, "render_scale_percent": 100, "msaa_samples": 1,
  "visible_actors": 0, "visible_nametags": 0, "visible_items": 0, "visible_particles": 0,
  "distance_probes": [true, false, false, false],
  "detail_probes": [true, false, false, false],
  "image_diff_bp": null
}
```

Immediately after a Cinnabar capture ends, optionally press **F3 + P** and save the copied text as UTF-8 `performance.txt` in its visit folder. The same input accepts a typed diagnostic JSON summary. Never paste clipboard data until you confirm the copy succeeded. Leave out `--diagnostics` to skip reading any report.

```sh
client-benchmarks run input --diagnostics --out session.cbench.zip
client-benchmarks inspect session.cbench.zip
client-benchmarks reduce session.cbench.zip > session.json
client-benchmarks report session.cbench.zip --out session.html
```

After the static spike, use a fresh `armor_200` plan to exercise the tag limit. Calibrate with the HUD hidden, then show it for the nametag census and keep it visible during capture. Keep all 200 armored actors swinging within 48 blocks. Record actual visible counts. A client showing 128 of 200 tags is `Unmatched`.

Where Retail Bedrock is installed, repeat with a fresh plan and `--with-retail` (or `--clients cinnabar,perlin,retail`) for the Windows three-client check. Follow the printed visit order. Validate that deliberately changing FOV, render scale or required actor counts on a copy withholds that scene. Keep the original recordings intact.
