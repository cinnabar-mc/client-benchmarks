# Methodology v1

Founded by Cinnabar developers; open MIT/Apache-2.0 methodology & adapters — Perlin and community contributors invited to own their adapters.

The Cinnabar team also maintains [Unastar](https://github.com/cinnabar-mc/axolotl-stack). V1 pins [commit `5713269f69`](https://github.com/cinnabar-mc/axolotl-stack/commit/5713269f69409b988ee4284addf908ae8dc11448) from `feat/v70-protocol`. The full revision is in [suite.toml](suites/v1/suite.toml).

## Sessions

Run shipping builds on the same host, OS, driver, display, collector, power policy and local server. Record build identifiers privately. The [suite](suites/v1/suite.toml) pins the Unastar revision, Bedrock version, loopback endpoint and transport. Restore an identical prepared world and fixed weather, time, player anchor and camera state before each visit. A seed alone cannot reproduce built scenery.

`prepare` builds every world from seed 12345 and the commands in [bench-scenes](crates/bench-scenes/src/lib.rs). `vista_12` uses the terrain and towers of its first published run. Scenes with their own stage cut it out of that terrain, because hills cover most of the specified cameras. `serve` compares every restored file with the prepared world and refuses a world from another recipe. LevelDB files differ between builds. To compare two rigs, copy one set of worlds and check that `serve` prints the same digest on both.

Choose scenes and clients before measuring. The default compares Cinnabar and Perlin. Where Retail Bedrock is installed, include it with `--with-retail` or `--clients cinnabar,perlin,retail`. Two clients use ABBA. Three use the cyclic Latin square ABC, BCA, CAB. Each scene and each flight speed gets the whole sequence. Keep failed visits in place. Warm up 30 s, then measure 60 s with the specified camera rail. Joins instead start on connect, record `join_ms` to the first playable, visible frame and retain the full first minute. Cold joins restart with empty session caches. Warm joins reconnect. Neither determines FPS wins.

[Scene files](suites/v1/scenes) specify the workload and render distance. [Profiles](profiles) lock output size, vertical FOV, sampling, render scale, VSync, frame cap, shaders, dynamic resolution and frame generation. The declared entity cap is the larger of the profile floor and required actor or item count. Confirm the granted distance separately. Full detail requires Far Terrain and Perlin's `streamingMemoryGuard` off.

## Optical parity

Use the [fiducials](suites/v1/optical-census.toml) outside the timed window. Keep images private. Calibrate FOV, scale and MSAA with HUD hidden. Record minimum visible actor, item and particle counts across fixed poses. Show the in-game HUD for the separate nametag census. During timed capture, show it for `hud_ui` (sidebar, chat and boss bars) and `armor_200` (nametags). Hide it for all other scenes. Every stage has the 8-chunk tower on its view axis with a clear line to the camera. Take the census at the start pose, or at the end of the rail in `cave_surface`. The `armor_200` target remains 200 tags even when a client caps them at 128. Such a visit is `Unmatched`. Keep armored humanoids swinging continuously with all actors within 48 blocks. They are one custom entity with 200 original skins from the world's resource pack, because the pinned server has no artificial players. Clients have to accept that pack. The same applies to the particles and boss bars. Chests, signs and banners are placed when the warmup starts, because the pinned server saves no data for blocks from `/setblock` and clients cannot draw them after loading the chunk. For TNT count before detonation. All 1,024 blocks explode in one server tick, which takes the pinned server a few seconds. Record distance and detail booleans in the suite's probe order (8, 32, 64, 95 chunks). Every in-range silhouette must appear. Full detail additionally requires the overhang, gap and stairs at each in-range probe. Scale each feature to 1, 2, 4 and 6 blocks respectively to retain at least two projected pixels at 1080p and 70° vertical FOV.

At RD 96, `vista_96_full` and `vista_96_lod` are separate. Only the LOD table allows reduced detail. Record `image_diff_bp` as 10,000 × mean absolute RGB channel error / 255 against the matched full-detail reference at the same pose, rounded to the nearest integer. Use the worst visit. The reference and image measurement are operator-supplied.

- **Valid** means the submitted evidence passes the local gates.
- **Unmatched** includes missing parity evidence, wrong settings, missing probes, lost focus or a draw shortfall strictly greater than 1%. The visit log retains measured counts.
- **Invalid** includes missing traces, generated frames, suspect timing, replays and malformed workload evidence. Malformed files fail import. A non-native PresentMon FrameType fails import even when declared counters say zero.

Withhold an entire affected scene or flight speed from comparison. Server qualification, provenance and optical parity are independent.

## External measurement

Use [PresentMon](https://github.com/GameTechDev/PresentMon/blob/main/README-ConsoleApplication.md) `MsBetweenPresents` on Windows, [MangoHud](https://github.com/flightlessmango/MangoHud/blob/master/src/logging.cpp) `frametime` at zero log interval on Linux or consecutive [Metal HUD](https://developer.apple.com/documentation/xcode/monitoring-your-metal-apps-graphics-performance) present intervals on macOS. Count every present interval including dropped presents. PresentMon 2.3+ uses default metrics and `--track_frame_type`. A missing or zero first interval is a baseline excluded before checking frame type. Release builds label uninstrumented frames `Application`, which cannot prove frame generation was disabled. The visit log reports the set of present modes and sync intervals, and the share of measured presents dropped. Use the explicit `Dropped` flag where available, otherwise `NA` in `MsUntilDisplayed` or `DisplayedTime`. A positive `SyncInterval` with VSync declared off is an unmatched discrepancy and may indicate a driver override. Align Metal measurement windows to whole HUD batches. Metal HUD rounds intervals to 0.01 ms. Count a printed `0.00` as 0.005 ms, its upper bound, and reject traces with more than 5% of them. Preserve the MangoHud system metadata preamble. Never substitute reported FPS, GPU cost, display refresh or packet arrival. Keep collectors and operating systems separate.

For N intervals in milliseconds, average FPS is N divided by the summed seconds. Sort intervals. Median averages the two central observations for even N. p95, p99 and p99.9 use nearest rank, the ceiling of N times the quantile. Report maximum. A low is 1,000 divided by the mean of the slowest fraction, rounding the number of frames up. Report 1% always and 0.1% only from 10,000 frames. A hitch exceeds **both** twice the median and 33 ms. Report count and rate per measured minute.

Pool intervals within a client and scene for descriptive statistics. To declare a win, every visit-average FPS of one client must exceed every visit-average FPS of the other, and its median must be at least 1.03 times the other's. Otherwise call a tie. Compare every pair, list all losses, and never collapse results into one overall score.

## Flights

Each `fly_32`, `fly_64` and `fly_96` sequence uses 32, 64, 128 and 256 blocks/s. Move the hidden player with the camera. `serve` stores the whole strip beforehand and cuts a canyon where mountains cross the rail. It moves the player whenever the camera enters another chunk, because each teleport also sends a chat message. Reset client caches before each run and use equivalent fresh strips. Demand in new columns/s is `(2 × RD + 1) × speed / 16`. RD 96 demands 1,544 at 128 blocks/s and 3,088 at 256.

Prequalify the server separately against the same workload. Measure visibility optically via location-coded column markers and synchronized demand timestamps. Packet receipt is insufficient. For each visit supply the following `flight` object using real readings.

```json
{"server_columns_per_s": 4000, "visible_columns": 92000, "min_complete_bp": 9930, "p99_visible_ms": 880}
```

Count each newly demanded column once when it first becomes visible. Exclude the initial disc. Use the minimum visible fraction across sampled discs in basis points and nearest-rank p99 demand-to-visible latency. Include overdue columns as misses.

Completeness measures the whole visible disc, including columns present at the start. For elapsed demand `N`, disc area `D = (2 × RD + 1)²` and minimum complete fraction `c`, allow up to `floor(ceil(N / D) × D × (1 − c))` missed columns. Require a positive count between `floor(N) − misses` and `ceil(N)`, allowing one leading strip of `2 × RD + 1` columns on either side for discrete chunk boundaries.

Missing evidence withholds the step. Only an observed server rate below twice the demand establishes `server_limited`. Otherwise require every visit of that client to sustain at least 99% completeness and p99 at most 1,000 ms. Stop qualification at the first failed or withheld speed for each client. Report the last consecutive passing speed and its lowest measured visible columns/s, plus frame p99 and hitches per step. Flight results never decide FPS wins.

## Server workloads

The generation seed `8500081009970950196` and centered 101 × 101 fresh-region method come from [SteelMC’s benchmark](https://steelmc.dev/reference/benchmarks/). The server workloads here are separate from client rankings.

`client-benchmarks server` prints [server.toml](suites/v1/server.toml). Pass one result JSON to validate and reduce independent measurements. Supply `implementation` (`unastar` or `bds`), `revision` (a full Unastar Git commit or a version-matched BDS release), and `hardware` (OS, CPU, logical CPUs and RAM GiB). Keep the 64-bit seed exact. Retain peak RSS in bytes, wall and summed worker CPU milliseconds, lighting, save-to-tmpfs and entity-spawning flags. Compare only identical finish lines.

New `result.json` records identify the `tick_source` (`unastar_processing_mspt` or `bds_paced_interval`) and the effective `generator_mode`. BDS intervals include idle time. A false `comparable` flags degraded generator inputs or incomplete detonation. When `cpu_below_resolution` is true, the CPU counter did not advance and CPU rates are withheld. Older records may omit these fields.

- `gen_101` and `gen_301` end after 10,201 and 90,601 chunks respectively. `gen_bds` is the reference generation case. Supply 7,500 parity comparisons and the number of exact matches. Report 100 × matches / 7,500, chunks per wall second and chunks per CPU second. See the [synthetic record](examples/server-gen-101.synthetic.json).
- `stream_stored` and `stream_fresh` count streamed chunks separately. `spread_100` requires 100 players. `mobs` uses 500, 1,000 or 2,000 mobs. Both `spread_100` and `mobs` require a positive `worst_tick_ms` within the wall window.
- `tnt_10164` measures a 22 × 21 × 22 cube. Include `worst_tick_ms` and the `tnt` object's `dimensions`, `blocks_destroyed`, `leftover_tnt` and `total_clear_ms`. Never treat leftovers as successful clearance.
