//! External collectors end here. No client FPS value enters a frame trace.
use anyhow::{Context, Result, bail, ensure};
use bench_schema::{Collector, FlipMode, FrameIntervals, PresentMonMetadata};
use csv::{ReaderBuilder, StringRecord, Trim};
use std::io::{BufRead, BufReader, Read};

pub struct Capture {
    pub frames: FrameIntervals,
    pub presentmon: Option<PresentMonMetadata>,
}

pub fn parse(collector: Collector, source: impl Read) -> Result<Capture> {
    let (ms, presentmon) = match collector {
        Collector::Presentmon | Collector::Mangohud => csv_intervals(source, collector)?,
        Collector::MetalHud => (metal_intervals(BufReader::new(source))?, None),
    };
    Ok(Capture {
        frames: FrameIntervals::try_from(ms).map_err(anyhow::Error::msg)?,
        presentmon,
    })
}

/// Trim the BOM even when quoted or preceded by whitespace.
fn header(row: &StringRecord) -> StringRecord {
    row.iter()
        .map(|name| name.trim_start_matches('\u{feff}').trim())
        .collect()
}

fn column(header: &StringRecord, name: &str) -> Result<Option<usize>> {
    let mut matches = header
        .iter()
        .enumerate()
        .filter(|(_, s)| s.eq_ignore_ascii_case(name));
    let first = matches.next().map(|(i, _)| i);
    ensure!(matches.next().is_none(), "ambiguous {name} column");
    Ok(first)
}

fn csv_intervals(
    source: impl Read,
    collector: Collector,
) -> Result<(Vec<f64>, Option<PresentMonMetadata>)> {
    let mut csv = ReaderBuilder::new()
        .has_headers(false)
        .trim(Trim::All)
        .flexible(true)
        .from_reader(source);
    let mut rows = csv.records();
    let mut fields = header(&rows.next().context("missing CSV header")??);
    if collector == Collector::Mangohud {
        // MangoHud optionally prefixes its system and frame sections with version banners.
        if fields.get(0) == Some("v1") {
            rows.next().context("missing MangoHud version")??;
            rows.next().context("missing system info banner")??;
            fields = header(&rows.next().context("missing system info header")??);
        }
        ensure!(
            fields
                .iter()
                .take(3)
                .map(str::to_ascii_lowercase)
                .eq(["os", "cpu", "gpu"]),
            "expected MangoHud system metadata"
        );
        rows.next().context("missing MangoHud system info")??;
        fields = header(&rows.next().context("missing frame header")??);
        if fields.get(0).is_some_and(|s| s.contains("FRAME METRICS")) {
            fields = header(&rows.next().context("missing frame header")??);
        }
        ensure!(
            column(&fields, "fps")?.is_some(),
            "missing MangoHud fps column"
        );
        let index = column(&fields, "frametime")?.context("missing MangoHud frametime")?;
        let mut ms = vec![];
        for row in rows {
            let row = row?;
            ensure!(row.len() == fields.len(), "truncated MangoHud row");
            ms.push(row[index].parse::<f64>()?);
        }
        return Ok((ms, None));
    }

    let index =
        column(&fields, "MsBetweenPresents")?.context("expected PresentMon MsBetweenPresents")?;
    let frame_type = column(&fields, "FrameType")?;
    let identity = [
        column(&fields, "ProcessID")?,
        column(&fields, "SwapChainAddress")?,
    ];
    let mode = column(&fields, "PresentMode")?;
    let sync = column(&fields, "SyncInterval")?;
    let dropped = column(&fields, "Dropped")?;
    let displayed = column(&fields, "MsUntilDisplayed")?.or(column(&fields, "DisplayedTime")?);
    let mut metadata = PresentMonMetadata {
        frame_type_tracked: frame_type.is_some(),
        dropped: dropped.or(displayed).map(|_| 0),
        ..Default::default()
    };
    let mut stream = None;
    let mut ms = vec![];
    for (i, row) in rows.enumerate() {
        let row = row?;
        ensure!(row.len() == fields.len(), "truncated CSV row {}", i + 1);
        let id = identity.map(|pos| pos.map(|p| &row[p]));
        let first = stream.get_or_insert_with(|| id.map(|v| v.map(str::to_owned)));
        ensure!(
            first.each_ref().map(|v| v.as_deref()) == id,
            "mixed process or swap chain"
        );
        let cell = &row[index];
        if i == 0 && (cell == "NA" || cell.is_empty() || cell.parse::<f64>().ok() == Some(0.)) {
            continue;
        }
        if let Some(col) = frame_type {
            ensure!(
                matches!(
                    row[col].to_ascii_lowercase().as_str(),
                    "application" | "app" | "native"
                ),
                "generated or unverified PresentMon FrameType on row {}",
                i + 1
            );
        }
        if let Some(col) = mode {
            metadata.modes.insert(
                serde_json::from_value(serde_json::Value::String(row[col].to_owned()))
                    .unwrap_or(FlipMode::Other),
            );
        }
        if let Some(col) = sync
            && row.get(col) != Some("NA")
        {
            let n = row[col].parse::<i8>()?;
            ensure!((-1..=4).contains(&n), "invalid SyncInterval");
            metadata.sync_intervals.insert(n);
        }
        let was_dropped = if let Some(col) = dropped {
            match &row[col] {
                "1" => true,
                "0" => false,
                _ => bail!("invalid Dropped value"),
            }
        } else if let Some(col) = displayed {
            let time = &row[col];
            ensure!(
                time == "NA" || time.parse::<f64>().is_ok_and(|v| v.is_finite() && v >= 0.),
                "invalid display timing"
            );
            time == "NA"
        } else {
            false
        };
        if let Some(count) = &mut metadata.dropped {
            *count += u32::from(was_dropped);
        }
        ms.push(cell.parse::<f64>()?);
    }
    Ok((ms, Some(metadata)))
}

/// Apple emits one line per batch with a frame index, two memory values, then interval/GPU pairs.
fn metal_intervals(source: impl BufRead) -> Result<Vec<f64>> {
    let mut ms = vec![];
    let mut next = None;
    for line in source.lines() {
        let line = line?;
        if line
            .trim_start()
            .starts_with("Filtering the log data using ")
        {
            continue;
        }
        let Some((_, values)) = line.split_once("metal-HUD:") else {
            continue;
        };
        let fields: Vec<_> = values.split(',').map(str::trim).collect();
        ensure!(
            fields.len() >= 5 && fields.len() % 2 == 1,
            "incomplete Metal HUD batch"
        );
        let start = fields[0].parse::<u64>()?;
        ensure!(
            next.is_none_or(|n| n == start),
            "missing or repeated Metal HUD batch"
        );
        let (pairs, _) = fields[3..].as_chunks::<2>();
        next = Some(
            start
                .checked_add(pairs.len() as u64)
                .ok_or_else(|| anyhow::anyhow!("frame index overflow"))?,
        );
        for pair in pairs {
            ms.push(pair[0].parse::<f64>()?);
        }
    }
    Ok(ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Collector::*;

    #[test]
    fn presentmon_preserves_dropped_presents_and_discards_private_fields() {
        let data = "\u{feff}Application,ProcessID,SwapChainAddress,Dropped,MsBetweenPresents,FPS\r\n\"private,exe\",13,0x1,0,0,111\r\nx,13,0x1,1,12.5,888\r\ny,13,0x1,0,10.5,999\r\n";
        let capture = parse(Presentmon, data.as_bytes()).unwrap();
        assert_eq!(capture.frames.as_ms(), [12.5, 10.5]);
        assert_eq!(capture.presentmon.unwrap().dropped, Some(1));
    }
    #[test]
    fn ambiguous_csv_or_bad_intervals_fail_closed() {
        for data in [
            "FPS\n100\n",
            "FrameType,MsBetweenPresents\nApplication,10\nIntel XeSS-FG,7",
            "MsBetweenPresents\n0\n",
            "MsBetweenPresents\n1\n0",
            "MsBetweenPresents\nNaN",
            "MsBetweenPresents\n-1",
            "MsBetweenPresents,msbetweenpresents\n1,2",
            "ProcessID,MsBetweenPresents\n1,2\n2,3",
            "SwapChainAddress,MsBetweenPresents\n1,2\n2,3",
            "x,MsBetweenPresents\n1,2\n3",
        ] {
            assert!(parse(Presentmon, data.as_bytes()).is_err(), "{data}");
        }
    }
    #[test]
    fn mangohud_ignores_preamble_and_fps() {
        let csv =
            "os,cpu,gpu\nlinux,private,private\nfps,frametime,elapsed\n500,12.25,200\n700,9.75,400";
        assert_eq!(
            parse(Mangohud, csv.as_bytes()).unwrap().frames.as_ms(),
            [12.25, 9.75]
        );
        assert!(parse(Mangohud, b"fps,elapsed\n60,1".as_slice()).is_err());
    }
    #[test]
    fn metal_discards_memory_and_gpu_fields_and_requires_contiguous_batches() {
        let data =
            "private log\nprocess: metal-HUD: 12,1,2,16.2,2.2,15.8,2.4\nmetal-HUD: 14,1,2,17.1,5";
        assert_eq!(
            parse(MetalHud, data.as_bytes()).unwrap().frames.as_ms(),
            [16.2, 15.8, 17.1]
        );
        for malformed in [
            data.replace("14,", "13,"),
            data.replace("14,", "15,"),
            data.replace(",17.1,5", ",17.1"),
        ] {
            assert!(parse(MetalHud, malformed.as_bytes()).is_err());
        }
    }
    #[test]
    fn metal_skips_the_compact_log_stream_predicate_and_heading() {
        let preamble = r#"Filtering the log data using "processIdentifier == 43520 AND composedMessage CONTAINS "metal-HUD:""
Timestamp               Ty Process[PID:TID]
"#;
        let data = format!(
            "{preamble}2026-12-28 10:00:00.000 Df Game[43520:34] metal-HUD: 92,4,5,15.25,9,16.50,8\n"
        );
        assert_eq!(
            parse(MetalHud, data.as_bytes()).unwrap().frames.as_ms(),
            [15.25, 16.5]
        );
        assert!(parse(MetalHud, preamble.as_bytes()).is_err());
    }
    #[test]
    fn presentmon_baseline_has_no_frame_type() {
        for baseline in ["0", "NA", ""] {
            let data = format!("FrameType,MsBetweenPresents\nNA,{baseline}\nApplication,8.5");
            assert_eq!(
                parse(Presentmon, data.as_bytes()).unwrap().frames.as_ms(),
                [8.5]
            );
        }
    }
    #[test]
    fn presentmon_frame_time_is_not_a_mangohud_trace() {
        for data in [
            "Application,FrameTime,FrameType\nx,15,Application",
            "fps,frametime\n99,11",
            "private\nfps,frametime\n99,11",
        ] {
            assert!(parse(Mangohud, data.as_bytes()).is_err());
        }
    }
    #[test]
    fn bom_does_not_hide_security_columns() {
        for (column, a, b) in [
            ("FrameType", "Application", "AMD AFMF"),
            ("ProcessID", "42", "43"),
            ("SwapChainAddress", "12", "22"),
        ] {
            let data = format!(" \u{feff}{column},MsBetweenPresents\n{a},8\n{b},7");
            assert!(parse(Presentmon, data.as_bytes()).is_err(), "{column}");
        }
    }
    #[test]
    fn duplicate_evidence_headers_cannot_shadow_each_other() {
        for (col, value) in [
            ("FrameType", "Application"),
            ("ProcessID", "123"),
            ("SwapChainAddress", "1"),
            ("PresentMode", "Other"),
            ("SyncInterval", "0"),
            ("Dropped", "0"),
            ("MsUntilDisplayed", "1"),
            ("DisplayedTime", "2"),
        ] {
            let data = format!(
                "\u{feff}{col},MsBetweenPresents,{}\n{value},7,{value}",
                col.to_ascii_lowercase()
            );
            assert!(parse(Presentmon, data.as_bytes()).is_err(), "{col}");
        }
    }
}
