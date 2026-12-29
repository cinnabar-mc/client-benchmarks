# Server measurements

Use an installed Unastar with tick logging or a clean extraction of Bedrock Dedicated Server (BDS) for the [suite version](../../suites/v1/suite.toml). Run both on the same idle machine for comparisons. The client pin does not identify an arbitrary local server build.

```sh
client-benchmarks server-run --case mobs --mobs 500 --ticks 60 --out quick
client-benchmarks server quick/result.json
client-benchmarks server-run --case tnt_10164 --out blast
client-benchmarks server-run --case stream_stored --implementation bds --bds /opt/bds/bedrock_server --out stored
client-benchmarks server-run --case gen_bds --reference-only --bds /opt/bds/bedrock_server --out baseline
client-benchmarks server-run --case gen_101 --reference baseline/reference.json --out candidate
```

- Select Unastar with `--unastar`, `UNASTAR_SERVER`, the Cinnabar release cache or PATH, in that order. Builds outside the cache require `--revision` with their full Git commit. Set `UNASTAR_BDS_DIR` and `UNASTAR_JAVA_SERVER_JAR` for builds needing world data outside the cache. Keep runtime packs identical between runs. Check the report for missing climate data or unbound terrain definitions.
- Select BDS with `--implementation bds` and supply `--bds`, `BDS_SERVER` or `bedrock_server` on PATH. Use loopback on a trusted host. Both servers run in offline mode with LAN discovery off.
- Except for mobs, install Go 1.26.1+ and allow the first build to fetch pinned modules. The embedded probe builds before startup. Keep the temporary directory on disk with room for the world. Each measurement gets a new directory, removed on exit.
- Choose a new output directory. Open `report.html` offline or read `report.json` for the raw result, reduced rates and tick details. `result.json` alone follows the [schema](../bench-schema/src/server.rs). A command failure, incomplete sample, lost client or elapsed `--timeout` fails the run. The deadline defaults to one hour per world.

## Finish lines

CPU is the change in cumulative process CPU across the wall window. RSS is the largest sample during that window, normally taken every 25–30 ms. Server startup, probe builds, shutdown and offline world inspection are excluded. Natural spawning and random block ticks are disabled. Unastar uses the suite seed for both terrain and tick randomness. BDS fixes terrain only. Asynchronous work and tick order can vary.

Unastar reports processing MSPT from `--bench-out`. BDS reports elapsed time between Script API ticks including idle time. Compare TPS or wall throughput across engines and compare tick costs only within one timing source. The schema rounds the worst tick up to whole milliseconds. The report retains fractional milliseconds and Unastar's slowest tick stages.

- **Generation** loads centered tiles of at most 100 chunks. Each tile must pass a full-width layer comparison in memory before release. Temporarily replacing and restoring the bedrock floor requests persistence. The disk check requires all sampled columns. Rates include console synchronization and generation of any extra terrain the server needs. `gen_bds` uses the 101 square. Without `--reference`, a separate BDS world supplies the baseline, including for BDS itself. Compare the first 7,500 columns in the centered 101 square, increasing Z then X within each row. SHA-256 covers length-prefixed LevelDB height/biome and subchunk records. Exact storage matches are stricter than equal visible terrain. BDS generation exports `reference.json`. Use `gen_bds --reference-only` for a single baseline pass without a score.
- **Streaming** teleports a spawned NetherNet client to a distant site. Count the inner 5×5 unique columns only once all requested subchunks arrive. Payload bytes exclude headers and transport overhead. `stream_stored` first generates and checks an 11×11 area on disk, then restarts. `stream_fresh` uses untouched terrain. `spread_100` joins one player every two seconds before timing, then sends all 100 to a 10×10 grid, 256 blocks apart. Each must receive its own 3×3 square.
- **Mobs** measures 200 ticks by default after summoning cows in a closed arena. Omit `--mobs` to run all three counts in separate worlds and output subdirectories.
- **TNT** ignites a 22×21×22 charge from above in a sealed chamber. Time from ignition request through confirmed absence of primed TNT. Count air and residual TNT in the charge and dirt lining after saving, excluding the trigger. Modified chunks contain at least one destroyed block. Leftovers produce an incomplete report and a failing exit status.
