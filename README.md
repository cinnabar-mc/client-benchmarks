# Client Benchmarks

Founded by Cinnabar developers; open MIT/Apache-2.0 methodology & adapters — Perlin and community contributors invited to own their adapters.

The Cinnabar team also maintains [Unastar](https://github.com/cinnabar-mc/axolotl-stack). V1 pins [commit `5713269f69`](https://github.com/cinnabar-mc/axolotl-stack/commit/5713269f69409b988ee4284addf908ae8dc11448) from `feat/v70-protocol`. The full revision is in [suite.toml](suites/v1/suite.toml).

Compare shipping Cinnabar and Perlin clients, and optionally Retail Bedrock, on one machine against local Unastar 1.26.70 over NetherNet. External frame intervals decide the result. A Cinnabar performance report can explain a slow visit without contributing a single frame to its score.

**Local scaffold.** The CLI builds the scene worlds, plans visits, stages each scene on a local server, records a selected Windows or macOS process, imports external traces on three operating systems, checks evidence and writes offline reports. Operators supply clients, a pinned server, its game data and optical observations. Screenshot analysis and public verification are pending. No live result is claimed.

## Try it

Use Rust 1.88+ and the committed lockfile. Install on a suitable build host with `cargo install --locked --path crates/bench-cli`. The output is one binary named `client-benchmarks`.

```sh
client-benchmarks doctor
client-benchmarks demo --out demo.cbench.zip
client-benchmarks inspect demo.cbench.zip
client-benchmarks reduce demo.cbench.zip > metrics.json
client-benchmarks report demo.cbench.zip --out report.html
client-benchmarks server
client-benchmarks server examples/server-gen-101.synthetic.json
client-benchmarks server-run --case mobs --mobs 500 --ticks 60 --out mobs-500
```

See the [server runner](crates/bench-server/README.md) for Unastar and BDS prerequisites, parity samples and timing differences. Generation needs at least two command ticks per tile. At 20 TPS, the 101 square’s 121 tiles cap measured throughput at roughly 850 columns/s.

Open the [fictional Windows RX 570 report](examples/windows-rx570.synthetic.html). Its 36 visits cover full-detail wins, a tie, an LOD comparison and a flight ladder. Expand a Cinnabar visit for stage times. Output paths must be new.

## Scene worlds

`prepare` builds the worlds that scenes need from one seed and fixed commands. It saves each world, reopens a copy and checks the detail towers, sight lines and actor counts. It needs the pinned [Unastar](https://github.com/cinnabar-mc/axolotl-stack), the packs and definitions of the matching dedicated server, and the Java server JAR that the terrain generator reads. The repository contains none of them.

```sh
export UNASTAR_SERVER=/path/to/unastar UNASTAR_BDS_DIR=/path/to/dedicated-server
export UNASTAR_JAVA_SERVER_JAR=/path/to/server.jar
client-benchmarks prepare --worlds worlds
client-benchmarks plan --scenes mobs_500,tnt_1024 --out input
client-benchmarks serve input --visit 1 --worlds worlds
```

`serve` restores the world for one visit, waits for the client, sets the pose, warms up and then waits for `capture`, which starts the scene and the collector together. A capture fails if the two start more than half a second apart, or if the client fails to join or leaves before the window ends. Leave out `--scenes` to prepare the whole suite. Most worlds take seconds. The `fly_*` worlds store terrain for the fastest flight: `fly_96` has 227,929 columns, needs about 900 MB and took 25 minutes on a shared build host.

Two builds of a world hold the same blocks and actors, but their database files differ, and so does the hash that `prepare` prints. To use one world on several machines, copy its folder. `serve` warns if the server or its data differ from those that built the world.

Dropped items vanish after five minutes, so `serve` drops those of `items_1024` when the warmup starts. Capture that scene within 200 s of the prompt. After that, `serve` ends the visit.

| Scenes | Automated | Left to the operator |
| --- | --- | --- |
| `vista_*`, `overdraw`, `light_redstone`, `tnt_1024`, `mobs_500`, `items_1024`, `particles_*`, `block_entities`, `cave_surface`, `forest_water`, `dense_base` | World, pose, rail and scripts | Settings and optical census |
| `armor_200` | The same | The same. Cinnabar draws at most 128 name tags |
| `hud_ui` | World, sidebar, chat, boss bars and inventory contents | Toggling the inventory |
| `fly_*` | Stored terrain, camera and player anchor at each speed | Optical flight observation |
| `cold_join`, `warm_join` | World, spawn and capture start | Connecting, clearing caches and `join_ms` |

The [scene files](suites/v1/scenes) hold the confirmed `limits` of each client and the `operator` task. `plan` prints both.

## Showcase videos

`record` films each scene with Cinnabar for people who want to see what a benchmark shows. It never writes to a plan directory, and its videos are no measurements.

```sh
client-benchmarks record --worlds worlds --out videos --checkout /path/to/cinnabar
```

It needs `ffmpeg` on PATH and a Cinnabar checkout with built assets, `bedrock-core`, `cinnabar-mcp` and a client built with `--features developer-control`. The client runs in a hidden window with a temporary profile, so no account appears. `videos/showcase.json` lists the clips.

## First capture

Follow the [Windows and Mac mini runbook](SPIKE.md). Start with one static scene. For the entire catalog, run `client-benchmarks plan`. It compares Cinnabar and Perlin. Where Retail Bedrock is installed, include it with `--with-retail` or `--clients cinnabar,perlin,retail`. Select a subset with `--scenes vista_12,armor_200` and a profile with `--profile competitive-1440p-v1`. The default profile is `competitive-1080p-v1`.

- [Methodology](METHODOLOGY.md) defines visit order, scene tracks, statistics and server workloads.
- [Privacy](PRIVACY.md) lists fields retained in a bundle. [Threat model](THREAT-MODEL.md) explains what local checks establish.
- [Suite](suites/v1/suite.toml) pins the server and [scenes](suites/v1/scenes). Profiles live in [profiles](profiles).
- [bench-schema](crates/bench-schema/src/lib.rs) owns the contract, validators and pure reducer. [bench-scenes](crates/bench-scenes/src/lib.rs) turns scenes into server commands and original packs. [bench-cli](crates/bench-cli/src/main.rs) owns file access, processes, collectors, adapters and HTML.

The edition field reserves a separate future panel. V1 accepts only Bedrock. The methodology, code and original fixtures are available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
