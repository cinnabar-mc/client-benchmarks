# Privacy

The CLI has no upload path. `doctor --probe` contacts the pinned loopback listener. `serve` and `record` run a server without sign-in, on loopback and for one player. `server-run` starts a local server and connects loopback clients for streaming. Building the probe may fetch pinned Go modules. Client and server processes manage their own connections.

Keep the plan directory private. Raw CSVs, logs, screenshots, clipboard reports, worlds and server files may contain identifying data. `server.log` contains player names. A prepared world and its `world.json` hold no names or paths. The bundle writer builds new entries from typed values. It never archives a directory or copies raw inputs.

| Retained | Excluded |
| --- | --- |
| OS, closed CPU/GPU model lists or `other`, RAM GiB, refresh Hz | Names, hostnames, hardware serials and free-form device strings |
| Fixed suite pin, profile, client labels, ordered visits, frame intervals, settings, optical counts, dropped counts, known present modes, frame type coverage and sync intervals | User paths, process IDs, application names, addresses supplied by users, screenshots, chats and account IDs |
| Optional recognized timing lanes, stages, present mode, hitches and numeric counters | Raw performance text, arbitrary stage names, client FPS and clipboard contents |

Cinnabar diagnostics are opt-in. Copy the existing report after the collector stops. Only `run --diagnostics` reads `performance.txt`. A successful import writes `diagnostics/<visit>/cinnabar_perf_report.json`. The parser drops unrecognized prose and rejects unknown structured fields. Chunks and UI draws remain absent unless a structured report supplies measured counts. The rolling client window can differ from the external window.

Review `inspect` before sharing. It shows the approved metadata and diagnostics and summarizes trace lengths. Bundles also contain the complete interval arrays. Rare hardware combinations and timing patterns can be identifying. Never treat arbitrary third-party archives as safe to redistribute. Delete private inputs and local outputs when no longer needed.
