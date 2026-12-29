//! External collectors end here. No client FPS value enters a frame trace.
use anyhow::{Result, bail, ensure};
use bench_schema::{Collector, FrameIntervals};
use csv::{ReaderBuilder, Trim};
use std::io::{BufRead, BufReader, Read};

pub fn parse(collector: Collector, source: impl Read) -> Result<FrameIntervals> {
    let ms = match collector {
        Collector::Presentmon => csv_intervals(source, "MsBetweenPresents", false)?,
        Collector::Mangohud => csv_intervals(source, "frametime", true)?,
        Collector::MetalHud => metal_intervals(BufReader::new(source))?,
    };
    FrameIntervals::try_from(ms).map_err(anyhow::Error::msg)
}

fn csv_intervals(source: impl Read, column: &str, preamble: bool) -> Result<Vec<f64>> {
    let mut csv = ReaderBuilder::new()
        .has_headers(false)
        .trim(Trim::All)
        .flexible(true)
        .from_reader(source);
    let mut rows = csv.records();
    let header = loop {
        let Some(row) = rows.next() else {
            bail!("missing {column} column");
        };
        let row = row?;
        if row.iter().any(|s| s.eq_ignore_ascii_case(column)) {
            break row;
        }
        ensure!(preamble, "expected PresentMon --v1_metrics CSV");
    };
    let find = |name: &str| header.iter().position(|s| s.eq_ignore_ascii_case(name));
    let index = find(column).unwrap();
    ensure!(
        header
            .iter()
            .filter(|s| s.eq_ignore_ascii_case(column))
            .count()
            == 1,
        "ambiguous interval column"
    );
    let frame_type = find("FrameType");
    let identity = [find("ProcessID"), find("SwapChainAddress")];
    let mut stream = None;
    let mut ms = vec![];
    for (i, row) in rows.enumerate() {
        let row = row?;
        ensure!(row.len() == header.len(), "truncated CSV row {}", i + 1);
        if !preamble {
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
            let id = identity.map(|pos| pos.map(|p| row[p].to_owned()));
            ensure!(
                stream.get_or_insert(id.clone()) == &id,
                "mixed process or swap chain"
            );
        }
        let cell = &row[index];
        if !preamble
            && i == 0
            && (cell == "NA" || cell.is_empty() || cell.parse::<f64>().ok() == Some(0.))
        {
            continue;
        }
        ms.push(cell.parse::<f64>()?);
    }
    Ok(ms)
}

/// Apple emits one line per batch with a frame index, two memory values, then interval/GPU pairs.
fn metal_intervals(source: impl BufRead) -> Result<Vec<f64>> {
    let mut ms = vec![];
    let mut next = None;
    for line in source.lines() {
        let line = line?;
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
        assert_eq!(
            parse(Presentmon, data.as_bytes()).unwrap().as_ms(),
            [12.5, 10.5]
        );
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
            parse(Mangohud, csv.as_bytes()).unwrap().as_ms(),
            [12.25, 9.75]
        );
        assert!(parse(Mangohud, b"fps,elapsed\n60,1".as_slice()).is_err());
    }
    #[test]
    fn metal_discards_memory_and_gpu_fields_and_requires_contiguous_batches() {
        let data =
            "private log\nprocess: metal-HUD: 12,1,2,16.2,2.2,15.8,2.4\nmetal-HUD: 14,1,2,17.1,5";
        assert_eq!(
            parse(MetalHud, data.as_bytes()).unwrap().as_ms(),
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
}
