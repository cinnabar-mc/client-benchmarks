# Client Benchmarks

Founded by Cinnabar developers; open MIT/Apache-2.0 methodology & adapters — Perlin and community contributors invited to own their adapters.

The Cinnabar team also maintains [Unastar](https://github.com/cinnabar-mc/axolotl-stack). V1 pins [commit `5713269f69`](https://github.com/cinnabar-mc/axolotl-stack/commit/5713269f69409b988ee4284addf908ae8dc11448) from `feat/v70-protocol`. The full revision is in [suite.toml](suites/v1/suite.toml).

Compare shipping Cinnabar and Perlin clients, and optionally Retail Bedrock, on one machine against local Unastar 1.26.70 over NetherNet. External frame intervals decide the result. A Cinnabar performance report can explain a slow visit without contributing a single frame to its score.

**Local scaffold.** The CLI plans visits, records a selected Windows or macOS process, imports external traces on three operating systems, checks evidence and writes offline reports. Operators supply clients, a pinned server, world snapshots and optical observations. Automatic world construction, rail execution, screenshot analysis and public verification are pending. No live result is claimed.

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

## First capture

Follow the [Windows and Mac mini runbook](SPIKE.md). Start with one static scene. For the entire catalog, run `client-benchmarks plan`. It compares Cinnabar and Perlin. Where Retail Bedrock is installed, include it with `--with-retail` or `--clients cinnabar,perlin,retail`. Select a subset with `--scenes vista_12,armor_200` and a profile with `--profile competitive-1440p-v1`. The default profile is `competitive-1080p-v1`.

- [Methodology](METHODOLOGY.md) defines visit order, scene tracks, statistics and server workloads.
- [Privacy](PRIVACY.md) lists fields retained in a bundle. [Threat model](THREAT-MODEL.md) explains what local checks establish.
- [Suite](suites/v1/suite.toml) pins the server and [scenes](suites/v1/scenes). Profiles live in [profiles](profiles).
- [bench-schema](crates/bench-schema/src/lib.rs) owns the contract, validators and pure reducer. [bench-cli](crates/bench-cli/src/main.rs) owns file access, collectors, adapters and HTML.

The edition field reserves a separate future panel. V1 accepts only Bedrock. The methodology, code and original fixtures are available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
