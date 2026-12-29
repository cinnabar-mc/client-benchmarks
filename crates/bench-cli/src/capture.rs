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

const METAL_MARKER: &str = "metal-HUD:";

/// `log stream` adds one of these after the process on macOS 27, or both in this order.
const METAL_LIBRARY: &str = "(libMTLHud.dylib)";
const METAL_SUBSYSTEM: &str = "[com.apple.metal.hud:Logging]";

/// Split the text before the marker into the part ending in `process[pid:thread]` and its labels.
fn metal_origin(prefix: &str) -> (&str, &str) {
    let prefix = prefix.trim_end();
    let mut origin = prefix;
    for label in [METAL_SUBSYSTEM, METAL_LIBRARY] {
        origin = origin.strip_suffix(label).unwrap_or(origin).trim_end();
    }
    (origin, prefix[origin.len()..].trim_start())
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Read the process ID from an origin that ends in `process[pid:thread]`.
fn metal_pid(origin: &str) -> Option<u32> {
    let (process, ids) = origin.strip_suffix(']')?.rsplit_once('[')?;
    let (pid, thread) = ids.split_once(':')?;
    let named = process.ends_with(|c: char| !c.is_whitespace());
    let hex = !thread.is_empty() && thread.bytes().all(|b| b.is_ascii_hexdigit());
    (named && hex && all_digits(pid)).then(|| pid.parse().ok())?
}

/// Read the owner of a HUD line from the `process[pid:thread]` right before the marker, as NSLog and
/// `log stream` write it. The outer `None` means the line has no HUD data.
pub fn metal_line_pid(line: &str) -> Option<Option<u32>> {
    let (prefix, _) = line.split_once(METAL_MARKER)?;
    Some(metal_pid(metal_origin(prefix).0))
}

/// Read `hh:mm:ss.fraction` with one to nine fraction digits as nanoseconds into the day.
fn metal_time(time: &str) -> Option<u64> {
    let (clock, fraction) = time.split_once('.')?;
    let mut parts = clock.split(':');
    let mut seconds = 0;
    for limit in [24, 60, 60] {
        let part = parts.next().filter(|s| s.len() == 2 && all_digits(s))?;
        let value = part.parse::<u64>().ok().filter(|&v| v < limit)?;
        seconds = seconds * 60 + value;
    }
    if parts.next().is_some() || !all_digits(fraction) || fraction.len() > 9 {
        return None;
    }
    let nanos = format!("{fraction:0<9}").parse::<u64>().ok()?;
    Some(seconds * 1_000_000_000 + nanos)
}

/// macOS 27 `log stream` writes each batch twice in a row, once per label. Match only that pair.
fn is_metal_pair(first: &str, second: &str) -> bool {
    // Split into the time, the label and everything that both lines share.
    let split = |line| {
        let (prefix, values) = str::split_once(line, METAL_MARKER)?;
        let (origin, label) = metal_origin(prefix);
        metal_pid(origin)?;
        let (date, rest) = origin.split_once(' ')?;
        let (time, process) = rest.split_once(' ')?;
        Some((metal_time(time)?, label, (date, process, values.trim())))
    };
    let (Some(first), Some(second)) = (split(first), split(second)) else {
        return false;
    };
    let labels = [first.1, second.1];
    labels.contains(&METAL_LIBRARY)
        && labels.contains(&METAL_SUBSYSTEM)
        && first.2 == second.2
        // The two entries can fall on either side of a millisecond.
        && first.0.abs_diff(second.0) <= 1_000_000
}

/// Apple emits one line per batch with a frame index, two memory values, then interval/GPU pairs.
fn metal_intervals(source: impl BufRead) -> Result<Vec<f64>> {
    let mut ms = vec![];
    let mut batches = vec![];
    // The line right before this one, if it was a batch that still lacks its duplicate.
    let mut unpaired: Option<String> = None;
    let mut zeros = 0;
    for line in source.lines() {
        let line = line?;
        let previous = unpaired.take();
        if line
            .trim_start()
            .starts_with("Filtering the log data using ")
        {
            continue;
        }
        let Some((_, values)) = line.split_once(METAL_MARKER) else {
            continue;
        };
        ensure!(
            !values.contains("<private>"),
            "macOS redacted the Metal HUD intervals as <private> in /usr/bin/log stream. Redirect the game's stdout and stderr to a file and capture with --metal-log <path>"
        );
        if previous.is_some_and(|previous| is_metal_pair(&previous, &line)) {
            continue;
        }
        let fields: Vec<_> = values.split(',').map(str::trim).collect();
        ensure!(
            fields.len() >= 5 && fields.len() % 2 == 1,
            "incomplete Metal HUD batch"
        );
        let (pairs, _) = fields[3..].as_chunks::<2>();
        batches.push((fields[0].parse::<u64>()?, pairs.len() as u64));
        for pair in pairs {
            let interval = pair[0].parse::<f64>()?;
            // The HUD prints %.2f, so 0.00 means less than 0.005 ms. Use that upper bound, which
            // can only lower the reported FPS. A printed -0.00 is still a negative interval.
            ms.push(if interval == 0. && interval.is_sign_positive() {
                zeros += 1;
                0.005
            } else {
                interval
            });
        }
        unpaired = Some(line);
    }
    check_metal_batches(&batches)?;
    ensure!(
        zeros * 20 <= ms.len(),
        "{zeros} of {} Metal HUD intervals are zero",
        ms.len()
    );
    Ok(ms)
}

/// Compare frame index steps with batch sizes, given as `(index, pairs)`. Never fill a gap.
fn check_metal_batches(batches: &[(u64, u64)]) -> Result<()> {
    // At high FPS a step can differ from the batch size by up to two frames.
    const EDGE: u64 = 2;
    ensure!(
        batches.windows(2).all(|w| w[0].0 < w[1].0),
        "repeated or backward Metal HUD batch"
    );
    let contiguous = |sizes: &[(u64, u64)]| {
        let steps = batches.windows(2).map(|w| w[1].0 - w[0].0);
        let (mut stepped, mut measured) = (0, 0);
        for (step, &(_, pairs)) in steps.zip(sizes) {
            if step.abs_diff(pairs) > EDGE {
                return false;
            }
            stepped += step;
            measured += pairs;
        }
        // Edge differences cancel out over a trace. A steady loss above 1% does not.
        stepped.abs_diff(measured) <= EDGE + measured / 100
    };
    // Apple documents the index as the batch's first frame, but macOS 27.3 writes its last.
    // Hold the whole trace to one meaning.
    ensure!(
        contiguous(batches.get(1..).unwrap_or_default()) || contiguous(batches),
        "missing Metal HUD frames between batches"
    );
    Ok(())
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
            data.replace("14,", "12,"),
            data.replace("14,", "17,"),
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
    /// Frame indices, batch sizes and memory values come from macOS 27.3 logs on an Apple M6.
    /// The excerpts keep only the first pair of each batch, so repeat it to the logged size.
    fn hud(index: u64, pairs: usize, pair: &str) -> String {
        format!(
            "2026-12-29 10:12:06.188 cinnabar[48887:44498973] metal-HUD: {index},461.62,1425.11{}\n",
            format!(",{pair}").repeat(pairs)
        )
    }
    fn perlin(indices: &[u64]) -> String {
        indices.iter().map(|&i| hud(i, 98, "1.40,1.20")).collect()
    }
    fn metal(data: &str) -> Result<Vec<f64>> {
        parse(MetalHud, data.as_bytes()).map(|c| c.frames.as_ms().to_vec())
    }
    const CINNABAR: [(u64, usize, &str); 4] = [
        (423, 60, "16.69,16.54"),
        (483, 60, "16.53,16.60"),
        (543, 60, "16.70,16.50"),
        (604, 61, "16.66,16.53"),
    ];

    #[test]
    fn metal_accepts_an_index_that_ends_each_batch() {
        let data: String = CINNABAR.iter().map(|&(i, n, p)| hud(i, n, p)).collect();
        let ms = metal(&data).unwrap();
        assert_eq!(ms.len(), 241);
        assert_eq!(
            [ms[0], ms[60], ms[120], ms[240]],
            [16.69, 16.53, 16.7, 16.66]
        );
        // Batch sizes that vary with frame rate still have to match their own index.
        let uneven = [(100, 60), (140, 40), (195, 55)].map(|(i, n)| hud(i, n, "9,8"));
        assert_eq!(metal(&uneven.concat()).unwrap().len(), 155);
    }
    #[test]
    fn metal_accepts_the_documented_first_frame_index_without_mixing_conventions() {
        let first = [(100, 60), (160, 40), (200, 55)].map(|(i, n)| hud(i, n, "9,8"));
        assert_eq!(metal(&first.concat()).unwrap().len(), 155);
        // The first step fits only a first-frame index and the second only a last-frame index.
        let mixed = [(100, 60), (160, 40), (215, 55)].map(|(i, n)| hud(i, n, "9,8"));
        assert!(metal(&mixed.concat()).is_err());
    }
    #[test]
    fn metal_allows_batch_edge_jitter_at_high_fps() {
        for indices in [&[5939, 6037, 6134, 6233][..], &[7115, 7215]] {
            let ms = metal(&perlin(indices)).unwrap();
            assert_eq!(ms, vec![1.4; 98 * indices.len()]);
        }
        let minute: Vec<_> = (1..=440).map(|i| i * 98 + i % 2).collect();
        assert_eq!(metal(&perlin(&minute)).unwrap().len(), 440 * 98);
    }
    #[test]
    fn metal_rejects_missing_repeated_and_drifting_batches() {
        for indices in [
            &[6134, 6233, 7115, 7215][..],
            &[5939, 6037, 6233],
            &[5939, 6040],
            &[5939, 6034],
            &[6037, 5939],
            &[5939, 6037, 5939],
        ] {
            assert!(metal(&perlin(indices)).is_err(), "{indices:?}");
        }
        // Different measurements under one index are not a duplicate log line.
        let clash = hud(483, 60, "16.53,16.60") + &hud(483, 60, "16.54,16.60");
        assert!(metal(&clash).is_err());
        // Each step is within the edge allowance, but together they lose 2% of the frames.
        let drifting: Vec<_> = (1..=440).map(|i| i * 100).collect();
        assert!(metal(&perlin(&drifting)).is_err());
    }
    #[test]
    fn metal_counts_a_line_logged_by_two_subsystems_once() {
        let twice: String = CINNABAR
            .iter()
            .flat_map(|&(i, n, p)| {
                let line = hud(i, n, p);
                [
                    line.replace("] metal", "] (libMTLHud.dylib) metal"),
                    line.replace("] metal", "] [com.apple.metal.hud:Logging] metal"),
                ]
            })
            .collect();
        let once: String = CINNABAR.iter().map(|&(i, n, p)| hud(i, n, p)).collect();
        assert_eq!(metal(&twice).unwrap(), metal(&once).unwrap());
        assert!(metal(&once.repeat(2)).is_err());
    }
    #[test]
    fn metal_collapses_only_the_known_log_stream_pair() {
        let line = |time: &str, label: &str, index: u64| {
            hud(index, 60, "16.53,16.60")
                .replace("10:12:06.188", time)
                .replace("] metal", &format!("] {label}metal"))
        };
        let (library, subsystem) = ("(libMTLHud.dylib) ", "[com.apple.metal.hud:Logging] ");
        let a = line("10:12:07.188", library, 483);
        let b = line("10:12:07.188", subsystem, 483);
        for pair in [
            a.clone() + &b,
            b.clone() + &a,
            // The two entries can fall on either side of a millisecond.
            a.clone() + &line("10:12:07.189", subsystem, 483),
            line("10:12:07.999", library, 483) + &line("10:12:08.000", subsystem, 483),
        ] {
            assert_eq!(metal(&pair).unwrap().len(), 60, "{pair}");
        }
        let plain = line("10:12:07.188", "", 483);
        for repeated in [
            a.clone() + &b + &a,
            a.clone() + &b + &b,
            a.clone() + &b + &a + &b,
            a.repeat(2),
            b.repeat(2),
            b.clone() + &plain,
            a.clone() + &b.replace("16.53", "16.54"),
            plain.repeat(2),
            plain.repeat(3),
            a.clone() + &plain,
            a.clone() + "unrelated\n" + &b,
            a.clone() + &line("10:12:08.188", subsystem, 483),
            a.clone() + &b.replace("2026-12-29", "2026-12-30"),
            a.clone() + &b.replace("48887", "48888"),
            a.clone() + &b.replace("44498973", "44498974"),
            plain.clone() + &line("10:12:08.188", "", 483),
        ] {
            assert!(metal(&repeated).is_err(), "{repeated}");
        }
        // Different batches are never a pair, whatever their labels.
        let next = line("10:12:07.188", subsystem, 543);
        assert_eq!(metal(&(a + &next)).unwrap().len(), 120);
    }
    #[test]
    fn metal_pairs_need_a_process_origin() {
        let pair = |origin: &str| {
            let values = format!("metal-HUD: 483,1,2{}\n", ",16.53,16.60".repeat(60));
            format!(
                "{origin}(libMTLHud.dylib) {values}{origin}[com.apple.metal.hud:Logging] {values}"
            )
        };
        let time = "2026-12-29 10:12:07.188";
        assert!(metal(&pair(&format!("{time} Df cinnabar[48887:2a6fe20] "))).is_ok());
        for origin in [
            "",
            "2026-12-29 10:12:07.188 ",
            "2026-12-29 10:12:07.188 Df ",
            "2026-12-29 10:12:07.188 Df cinnabar ",
            "2026-12-29 10:12:07.188 Df cinnabar[48887] ",
            "2026-12-29 10:12:07.188 Df [48887:2a6fe20] ",
            "2026-12-29 10:12:07.188 Df cinnabar[48887:2a6fe20] said ",
            "cinnabar[48887:2a6fe20] ",
        ] {
            assert!(metal(&pair(origin)).is_err(), "{origin}");
        }
    }
    #[test]
    fn metal_pairs_compare_fractional_seconds_exactly() {
        let pair = |a: &str, b: &str| {
            let line = |time: &str, label: &str| {
                hud(483, 60, "16.53,16.60")
                    .replace("10:12:06.188", time)
                    .replace("] metal", &format!("] {label} metal"))
            };
            metal(&(line(a, METAL_LIBRARY) + &line(b, METAL_SUBSYSTEM)))
        };
        for (a, b) in [
            ("00:00:01.001000", "00:00:02.000000"),
            ("00:00:01.001000", "00:00:01.999000"),
            ("00:00:01.001000", "00:00:01.002001"),
            ("00:00:01.5", "00:00:01.005"),
            // Not a time in the format that macOS writes.
            ("00:00:01.0000000000", "00:00:01.0000000000"),
            ("00:00:01.", "00:00:01."),
            ("00:00:01.+18", "00:00:01.+18"),
            ("00:00:01", "00:00:01"),
            ("00:00:60.188", "00:00:60.188"),
            ("24:00:00.188", "24:00:00.188"),
            ("0:00:01.188", "0:00:01.188"),
            ("00:01.188", "00:01.188"),
            ("00:00:00:01.188", "00:00:00:01.188"),
        ] {
            assert!(pair(a, b).is_err(), "{a} {b}");
        }
        for (a, b) in [
            ("00:00:01.001000", "00:00:01.001999"),
            ("00:00:01.001", "00:00:01.002000"),
            ("00:00:01.5", "00:00:01.500000001"),
            ("00:00:01.999999999", "00:00:02.000000000"),
        ] {
            assert_eq!(pair(a, b).unwrap().len(), 60, "{a} {b}");
        }
    }
    #[test]
    fn metal_rejects_empty_payloads_anywhere() {
        let good = hud(483, 60, "16.53,16.60");
        for empty in ["metal-HUD:\n", "cinnabar[48887:1] metal-HUD:   \n"] {
            for data in [
                empty.to_owned() + &good,
                good.clone() + empty,
                empty.repeat(2) + &good,
            ] {
                assert!(metal(&data).is_err(), "{data}");
            }
        }
    }
    #[test]
    fn metal_line_owner_is_the_process_right_before_the_marker() {
        let nslog = "2026-12-29 10:12:06.188 cinnabar[48887:44498973] metal-HUD: 423,461.62";
        let library = "2026-12-29 10:12:07.188 Df cinnabar[48887:2a6fe20] (libMTLHud.dylib) metal-HUD: 483,461.62";
        let subsystem = "2026-12-29 10:12:07.188 Df cinnabar[48887:2a6fe20] [com.apple.metal.hud:Logging] metal-HUD: 483,461.62";
        let both = "2026-12-29 10:12:07.188 Df My Game[48887:2a6fe20] (libMTLHud.dylib) [com.apple.metal.hud:Logging] metal-HUD: 483";
        for line in [nslog, library, subsystem, both] {
            assert_eq!(metal_line_pid(line), Some(Some(48887)), "{line}");
            let prefixed = format!("[123:45] other[124:46] {line}");
            assert_eq!(metal_line_pid(&prefixed), Some(Some(48887)), "{prefixed}");
        }
        assert_eq!(
            metal_line_pid("[123:45] x cinnabar[1234:42] metal-HUD: 1"),
            Some(Some(1234))
        );
        assert_eq!(
            metal_line_pid("cinnabar[1234:42] x other[123:45] metal-HUD: 1"),
            Some(Some(123))
        );
        for unowned in [
            "metal-HUD: 1,2,3,4,5 cinnabar[1234:42]",
            "[1234:42] metal-HUD: 1",
            "cinnabar[1234:42] [123:45] metal-HUD: 1",
            "cinnabar[1234:42] said metal-HUD: 1",
            "cinnabar[1234:] metal-HUD: 1",
            "cinnabar[1234] metal-HUD: 1",
            "cinnabar[+1234:42] metal-HUD: 1",
            "cinnabar[1234:thread] metal-HUD: 1",
            "cinnabar[1234:42 metal-HUD: 1",
        ] {
            assert_eq!(metal_line_pid(unowned), Some(None), "{unowned}");
        }
        assert_eq!(metal_line_pid("cinnabar[1234:42] hello"), None);
    }
    #[test]
    fn metal_explains_redacted_log_stream_payloads() {
        let data = "2026-12-29 10:12:07.188 Df cinnabar[48887:2a6fe20] (libMTLHud.dylib) metal-HUD: 483,461.62,1425.11<private>\n2026-12-29 10:12:07.188 Df cinnabar[48887:2a6fe20] [com.apple.metal.hud:Logging] metal-HUD: 483,461.62,1425.11<private>\n";
        let error = metal(data).unwrap_err().to_string();
        assert!(
            error.contains("redacted") && error.contains("--metal-log"),
            "{error}"
        );
    }
    #[test]
    fn metal_rounds_a_zero_interval_up_to_its_print_resolution() {
        let trace = |zeros: usize, pairs: usize| {
            hud(9, pairs, "0.57,0.41").replacen("0.57,", "0.00,", zeros)
        };
        let ms = metal(&trace(11, 3136)).unwrap();
        assert_eq!(ms.iter().filter(|&&t| t == 0.005).count(), 11);
        assert_eq!(ms.iter().filter(|&&t| t == 0.57).count(), 3125);
        assert!(metal(&trace(5, 100)).is_ok());
        for zeros in [6, 100] {
            assert!(metal(&trace(zeros, 100)).is_err(), "{zeros}% zeros");
        }
        for bad in ["-0.00", "-0.01", "-1", "NaN", "inf", "-inf"] {
            let data = trace(0, 100).replacen("0.57", bad, 1);
            assert!(metal(&data).is_err(), "{bad}");
        }
    }
    #[test]
    fn zero_intervals_stay_invalid_outside_metal() {
        let present = format!("MsBetweenPresents\n1\n0.00\n{}", "1\n".repeat(100));
        assert!(parse(Presentmon, present.as_bytes()).is_err());
        let mango = format!(
            "os,cpu,gpu\nx,x,x\nfps,frametime\n9,0.00\n{}",
            "9,1\n".repeat(100)
        );
        assert!(parse(Mangohud, mango.as_bytes()).is_err());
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
