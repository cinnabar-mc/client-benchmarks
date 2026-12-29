//! HTML interpolation is limited to numbers, fixed labels and validated enums.
use crate::bundle::Bundle;
use bench_schema::*;
use std::fmt::Write;

pub fn html(b: &Bundle) -> anyhow::Result<String> {
    let m = &b.manifest;
    let r = m.reduce().map_err(anyhow::Error::msg)?;
    let h = &m.hardware;
    let s = m.plan.profile.settings(m.plan.scenes[0]);
    let mut out = String::from(
        "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Client Benchmarks · Bedrock session</title><style>",
    );
    out.push_str(include_str!("report.css"));
    out.push_str("</style><main><header><strong>Client Benchmarks</strong> <span>BEDROCK / V1</span></header>");
    if m.synthetic {
        out.push_str(
            "<p class=warning>Synthetic example · All timings and observations are fictional.</p>",
        );
    }
    let cpu = match h.cpu {
        Cpu::Ryzen5_3600 => "Ryzen 5 3600".into(),
        cpu => format!("{cpu:?}").replace("Apple", "Apple "),
    };
    let gpu = match h.gpu {
        Gpu::RadeonRx570 => "Radeon RX 570".into(),
        gpu => format!("{gpu:?}").replace("Apple", "Apple "),
    };
    let os = match h.os {
        Platform::Windows => "Windows",
        Platform::Macos => "macOS",
        Platform::Linux => "Linux",
    };
    let order = if m.plan.clients.len() == 2 {
        "ABBA"
    } else {
        "Latin square"
    };
    write!(
        out,
        "<h1>{gpu} <span>· {os}</span></h1><p>{cpu} · {} GiB · {} Hz · {} × {} · {} · Custom (self-reported, not verified)</p>
        <p>{} visits · {order} · {} s per visit · Unastar {} · NetherNet</p>",
        h.ram_gib,
        h.refresh_hz,
        s.width,
        s.height,
        m.plan.collector.name(),
        m.visits.len(),
        SUITE.window_seconds,
        SUITE.bedrock_version
    )?;
    let withheld = r
        .visits
        .iter()
        .filter(|v| v.gate.outcome != RunOutcome::Valid)
        .count();
    if withheld != 0 {
        write!(
            out,
            "<p class=warning>{withheld} visits failed checks. Affected comparisons are excluded. See the visit log.</p>"
        )?;
    }
    out.push_str("<h2>Paired wins</h2><p>Median of visit averages in FPS. A win requires full separation and a lead of at least 3%.</p>");
    let scale = r
        .pairs
        .iter()
        .map(|pair| {
            pair.result
                .left_median_fps
                .max(pair.result.right_median_fps)
        })
        .fold(1., f64::max);
    if r.pairs.is_empty() {
        out.push_str("<p>No eligible pairs.</p>");
    }
    for p in &r.pairs {
        let c = p.result;
        let label = match c.verdict {
            Verdict::Win => p.left.name(),
            Verdict::Loss => p.right.name(),
            Verdict::Tie => "Tie",
        };
        let delta = if c.verdict == Verdict::Tie {
            String::new()
        } else {
            format!(" +{:.1}%", c.lead_percent)
        };
        write!(
            out,
            "<article><div class=row><b>{}</b><strong>{label}{delta}</strong></div>",
            p.scene.name().replace('_', " ")
        )?;
        for (client, fps) in [(p.left, c.left_median_fps), (p.right, c.right_median_fps)] {
            write!(
                out,
                "<div class=series>{}<div class=track><div class={client:?} style='width:{:.3}%'></div></div><b>{fps:.1}</b></div>",
                client.name(),
                100. * fps / scale
            )?;
        }
        out.push_str("</article>");
    }
    out.push_str("<h2>Where each client loses</h2><div class=scroll><table><thead><tr><th>Client<th>Scene<th>Winner<th>Winner lead</thead><tbody>");
    for &client in &m.plan.clients {
        let mut losses = 0;
        for p in &r.pairs {
            let winner = match p.result.verdict {
                Verdict::Win if p.right == client => p.left,
                Verdict::Loss if p.left == client => p.right,
                _ => continue,
            };
            losses += 1;
            write!(
                out,
                "<tr><td>{}<td>{}<td>{}<td>{:.1}%",
                client.name(),
                p.scene.name().replace('_', " "),
                winner.name(),
                p.result.lead_percent
            )?;
        }
        if losses == 0 {
            write!(
                out,
                "<tr><td>{}<td colspan=3>No recorded losses in eligible pairs",
                client.name()
            )?;
        }
    }
    out.push_str("</tbody></table></div>");
    specialty_tables(&mut out, &r)?;
    if !b.diagnostics.is_empty() {
        out.push_str("<h2>Cinnabar diagnostics</h2><p>Optional client observations. Lanes and stages may overlap. These values never affect the scores.</p>");
        for v in &m.visits {
            if let Some(d) = b.diagnostics.get(&v.slot.number) {
                diagnostic(&mut out, v.slot, d)?;
            }
        }
    }
    out.push_str("<h2>Pooled frame times</h2><p>Intervals in milliseconds. Lows in FPS. The 0.1% low needs 10,000 frames. A hitch exceeds both 33 ms and twice the median.</p>
        <div class=scroll><table class=numeric><thead><tr><th>Scene<th>Client<th>Frames<th>Avg FPS<th>Median<th>p95<th>p99<th>p99.9<th>Max<th>1%<th>0.1%<th>Hitches<th>/min</thead><tbody>");
    for row in &r.pooled {
        let a = row.metrics;
        write!(
            out,
            "<tr><td>{}<td>{}<td>{}<td>{:.1}<td>{:.2}<td>{:.2}<td>{:.2}<td>{:.2}<td>{:.2}<td>{:.1}<td>{}<td>{}<td>{:.1}",
            row.scene.name().replace('_', " "),
            row.client.name(),
            a.frames,
            a.avg_fps,
            a.median_ms,
            a.p95_ms,
            a.p99_ms,
            a.p999_ms,
            a.max_ms,
            a.low_1_fps,
            a.low_01_fps.map_or("—".into(), |v| format!("{v:.1}")),
            a.hitches,
            a.hitches_per_minute
        )?;
    }
    out.push_str("</tbody></table></div><h2>Visit log</h2><div class=scroll><table><thead><tr><th>Visit<th>Outcome<th>Checks<th>Avg FPS<th>Join ms<th>RD<th>Actors<th>Tags<th>Items<th>Particles<th>Dropped<th>PresentMode<th>SyncInterval<th>FrameType tracked</thead><tbody>");
    for (v, raw) in r.visits.iter().zip(&m.visits) {
        let issues = v
            .gate
            .issues
            .iter()
            .map(|issue| {
                if *issue == Issue::SyncInterval {
                    "Positive SyncInterval with VSync off (possible driver override)".into()
                } else {
                    format!("{issue:?}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        write!(
            out,
            "<tr><td>{}<td>{:?}<td>{issues}<td>{}<td>{}",
            if b.diagnostics.contains_key(&v.slot.number) {
                format!(
                    "<a href='#diagnostic-{}'>{}</a>",
                    v.slot.number,
                    v.slot.id()
                )
            } else {
                v.slot.id()
            },
            v.gate.outcome,
            v.metrics
                .map_or("—".into(), |a| format!("{:.1}", a.avg_fps)),
            display(raw.observation.join_ms)
        )?;
        write!(
            out,
            "<td>{}",
            raw.observation
                .settings
                .map_or("—".into(), |s| s.granted_chunks.to_string())
        )?;
        if let Some(c) = raw.observation.census {
            write!(
                out,
                "<td>{}<td>{}<td>{}<td>{}",
                c.visible_actors, c.visible_nametags, c.visible_items, c.visible_particles
            )?;
        } else {
            out.push_str("<td colspan=4>Missing census");
        }
        if let Some(pm) = &v.presentmon {
            let modes = pm
                .modes
                .iter()
                .map(|mode| {
                    serde_json::to_value(mode)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect::<Vec<_>>()
                .join(", ");
            let intervals = pm
                .sync_intervals
                .iter()
                .map(i8::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            write!(
                out,
                "<td>{}<td>{}<td>{}<td>{}",
                v.dropped_pct.map_or("—".into(), |p| format!("{p:.2}%")),
                if modes.is_empty() { "—" } else { &modes },
                if intervals.is_empty() {
                    "—"
                } else {
                    &intervals
                },
                if pm.frame_type_tracked { "Yes" } else { "No" }
            )?;
        } else {
            out.push_str("<td colspan=4>—");
        }
    }
    write!(
        out,
        "</tbody></table></div><footer>Target · {}° vertical · {}% render scale · {}× MSAA · VSync off<br>Unastar revision <code>{}</code><br>Founded by Cinnabar developers · MIT OR Apache-2.0</footer></main></html>",
        s.vertical_fov, s.render_scale_percent, s.msaa_samples, SUITE.server_revision
    )?;
    Ok(out)
}

fn display(n: Option<u32>) -> String {
    n.map_or("—".into(), |n| n.to_string())
}

fn diagnostic(out: &mut String, slot: Slot, d: &DiagnosticStageReport) -> std::fmt::Result {
    let lanes = [
        ("Main thread", d.main_thread),
        ("Render thread", d.render_thread),
        ("GPU", d.gpu),
    ];
    let longest = lanes
        .iter()
        .filter_map(|(name, t)| t.map(|t| (*name, t)))
        .max_by(|a, b| a.1.median_ms.total_cmp(&b.1.median_ms));
    write!(
        out,
        "<details id=diagnostic-{}><summary>Visit {:02} · {}",
        slot.number,
        slot.number,
        slot.scene.name().replace('_', " ")
    )?;
    if let Some((name, t)) = longest {
        write!(out, " · {name} {:.2} ms median", t.median_ms)?;
    }
    out.push_str("</summary><div class=scroll><table><thead><tr><th>Lane<th>Median ms<th>p99 ms</thead><tbody>");
    for (name, timing) in lanes {
        if let Some(t) = timing {
            write!(
                out,
                "<tr><td>{name}<td>{:.2}<td>{:.2}",
                t.median_ms, t.p99_ms
            )?;
        }
    }
    out.push_str("</tbody></table></div>");
    let mut stages = d.frame_map.clone();
    stages.extend(&d.slowest_stages);
    for (stage, time) in [
        (Stage::ActorPreparation, d.actor_preparation),
        (Stage::RenderTail, d.render_tail),
        (Stage::InputPacingWait, d.input_pacing_wait),
    ] {
        if let Some(t) = time {
            stages.insert(stage, t);
        }
    }
    for (title, group) in [
        ("Mean per frame", &stages),
        ("Mean per hard hitch", &d.hard_hitch_stages),
        ("GPU passes · last timed frame, may overlap", &d.gpu_passes),
    ] {
        if group.is_empty() {
            continue;
        }
        write!(out, "<h3>{title}</h3>")?;
        let mut sorted = group.iter().collect::<Vec<_>>();
        sorted.sort_by(|a, b| b.1.total_cmp(a.1));
        for (stage, ms) in sorted {
            write!(
                out,
                "<div class=row><code>{}</code><b>{ms:.2} ms</b></div>",
                stage.name()
            )?;
        }
    }
    write!(
        out,
        "<p>Present mode {} · Hitches {} · Hard hitches {} · Chunks {} · UI draws {}</p></details>",
        d.present_mode.map_or("—".into(), |p| format!("{p:?}")),
        display(d.hitches),
        display(d.hard_hitches),
        display(d.chunks),
        display(d.ui_draws)
    )
}

fn specialty_tables(out: &mut String, r: &Reduction) -> std::fmt::Result {
    if !r.lod.is_empty() {
        out.push_str("<h2>LOD track</h2><p>Separate from full detail. Lower image error is better.</p><div class=scroll><table><thead><tr><th>Scene<th>Client<th>Avg FPS<th>p99 ms<th>Worst image difference</thead><tbody>");
        for lod in &r.lod {
            let s = &lod.summary;
            write!(
                out,
                "<tr><td>{}<td>{}<td>{:.1}<td>{:.2}<td>{:.2}%",
                s.scene.name(),
                s.client.name(),
                s.metrics.avg_fps,
                s.metrics.p99_ms,
                f64::from(lod.worst_image_diff_bp) / 100.
            )?;
        }
        out.push_str("</tbody></table></div>");
    }
    if !r.flights.is_empty() {
        out.push_str("<h2>Chunk loading</h2><p>Highest consecutive speed sustaining at least 99% of the visible disc and p99 visibility within 1 s. Server capacity must reach twice the demand.</p>");
        for ladder in &r.flights {
            write!(
                out,
                "<details><summary>{} · RD {} · ",
                ladder.client.name(),
                ladder.scene.rail().render_distance
            )?;
            if let (Some(speed), Some(rate)) =
                (ladder.max_sustainable_bps, ladder.visible_columns_per_sec)
            {
                write!(out, "{speed} blocks/s · {rate:.1} visible columns/s")?;
            } else {
                out.push_str("No qualifying speed");
            }
            out.push_str("</summary><div class=scroll><table><thead><tr><th>Blocks/s<th>Demand/s<th>Visible/s<th>Complete<th>p99 visible ms<th>p99 frame ms<th>Hitches<th>Status</thead><tbody>");
            let mut blocked = None;
            for step in &ladder.steps {
                let status = if step.frames.is_none() {
                    "Withheld"
                } else if step.server_limited {
                    "Server limited"
                } else if let Some(reason) = blocked {
                    reason
                } else if step.sustainable {
                    "Sustained"
                } else {
                    "Below target"
                };
                if !step.sustainable && blocked.is_none() {
                    blocked = Some(if step.frames.is_none() {
                        "Lower speed withheld"
                    } else {
                        "Lower speed failed"
                    });
                }
                write!(
                    out,
                    "<tr><td>{}<td>{}<td>{}<td>{}<td>{}<td>{}<td>{}<td>{status}",
                    step.speed_bps,
                    step.demanded_columns_per_sec,
                    step.visible_columns_per_sec
                        .map_or("—".into(), |n| format!("{n:.1}")),
                    step.min_complete_bp
                        .map_or("—".into(), |n| format!("{:.2}%", f64::from(n) / 100.)),
                    display(step.p99_visible_ms),
                    step.frames
                        .map_or("—".into(), |m| format!("{:.2}", m.p99_ms)),
                    step.frames.map_or("—".into(), |m| m.hitches.to_string())
                )?;
            }
            out.push_str("</tbody></table></div></details>");
        }
    }
    Ok(())
}

#[test]
fn missing_flight_capture_displays_withheld() {
    let mut b = crate::demo::build().unwrap();
    let visit = b
        .manifest
        .visits
        .iter_mut()
        .find(|v| v.slot.speed_bps.is_some())
        .unwrap();
    visit.frames = None;
    visit.presentmon = None;
    visit.observation = Observation::default();
    let html = html(&b).unwrap();
    assert_eq!(html.matches("<td>Withheld").count(), 2);
    assert_eq!(html.matches("<td>Lower speed withheld").count(), 4);
    assert!(!html.contains("Lower speed failed"));
}

#[test]
fn lag_only_blocks_higher_speeds_for_the_affected_client() {
    let mut b = crate::demo::build().unwrap();
    let visit = b
        .manifest
        .visits
        .iter_mut()
        .find(|v| v.slot.speed_bps == Some(32))
        .unwrap();
    visit.observation.flight.as_mut().unwrap().p99_visible_ms = 2000;
    let html = html(&b).unwrap();
    assert_eq!(html.matches("<td>Lower speed failed").count(), 2);
    assert!(!html.contains("Lower speed withheld"));
}
