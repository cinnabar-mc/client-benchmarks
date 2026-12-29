//! HTML interpolation is limited to numbers, fixed labels and validated enums.
use crate::bundle::Bundle;
use bench_schema::*;
use std::fmt::Write;

pub fn html(b: &Bundle) -> anyhow::Result<String> {
    let m = &b.manifest;
    let r = m.reduce().map_err(anyhow::Error::msg)?;
    let h = &m.hardware;
    let s = m.plan.profile.settings();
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
        "<h1>{gpu} <span>· {os}</span></h1><p>{cpu} · {} GiB · {} Hz · {} × {} · {} · Custom</p>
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
            "<p class=warning>{withheld} visits failed checks. Affected scenes are excluded. See the visit log.</p>"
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
    out.push_str("</tbody></table></div><h2>Visit log</h2><div class=scroll><table><thead><tr><th>Visit<th>Outcome<th>Checks<th>Avg FPS<th>Join ms</thead><tbody>");
    for (v, raw) in r.visits.iter().zip(&m.visits) {
        let issues = v
            .gate
            .issues
            .iter()
            .map(|issue| format!("{issue:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        write!(
            out,
            "<tr><td>{}<td>{:?}<td>{issues}<td>{}<td>{}",
            v.slot.id(),
            v.gate.outcome,
            v.metrics
                .map_or("—".into(), |a| format!("{:.1}", a.avg_fps)),
            display(raw.observation.join_ms)
        )?;
    }
    write!(
        out,
        "</tbody></table></div><footer>Target · {}° vertical · {}% render scale · {} chunks · {} actors · {}× MSAA · VSync off<br>Unastar revision <code>{}</code><br>Founded by Cinnabar developers · MIT OR Apache-2.0</footer></main></html>",
        s.vertical_fov,
        s.render_scale_percent,
        s.granted_chunks,
        s.entity_cap,
        s.msaa_samples,
        SUITE.server_revision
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
        "<details><summary>Visit {:02} · {}",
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
    let mut stages = d.slowest_stages.clone();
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
