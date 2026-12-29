use anyhow::{Context, Result, ensure};
use bench_schema::*;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::Path,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub struct Bundle {
    pub manifest: Manifest,
    pub diagnostics: BTreeMap<u16, DiagnosticStageReport>,
}

const MANIFEST: &str = "manifest.json";
const MANIFEST_LIMIT: u64 = 64 * 1024 * 1024;
const REPORT_LIMIT: u64 = 64 * 1024;

fn entry(slot: Slot) -> String {
    format!("diagnostics/{}/cinnabar_perf_report.json", slot.id())
}

fn read_limited(reader: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut buf = vec![];
    reader.take(limit + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= limit, "bundle member too large");
    Ok(buf)
}

impl Bundle {
    pub fn save(&self, path: &Path) -> Result<()> {
        self.manifest.validate().map_err(anyhow::Error::msg)?;
        let mut archive = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        archive.start_file(MANIFEST, options)?;
        let data = serde_json::to_vec(&self.manifest)?;
        ensure!(data.len() as u64 <= MANIFEST_LIMIT, "manifest too large");
        archive.write_all(&data)?;
        for (&number, report) in &self.diagnostics {
            let visit = self
                .manifest
                .visits
                .iter()
                .find(|v| {
                    v.slot.number == number
                        && v.slot.client == Client::Cinnabar
                        && v.frames.is_some()
                })
                .context("diagnostic needs a recorded Cinnabar visit")?;
            report.validate().map_err(anyhow::Error::msg)?;
            archive.start_file(entry(visit.slot), options)?;
            serde_json::to_writer_pretty(&mut archive, report)?;
        }
        let bytes = archive.finish()?.into_inner();
        File::create_new(path)?.write_all(&bytes)?;
        Ok(())
    }

    /// Never extract paths or trust a submitted score.
    pub fn open(path: &Path) -> Result<Self> {
        let mut archive = ZipArchive::new(File::open(path)?)?;
        // One manifest and at most three Cinnabar visits per scene or flight speed.
        let cases: usize = SUITE
            .scenes
            .iter()
            .map(|s| {
                if s.rail().flight {
                    SUITE.flight_speeds.len()
                } else {
                    1
                }
            })
            .sum();
        ensure!(archive.len() <= 1 + 3 * cases, "too many bundle members");
        let data = read_limited(archive.by_name(MANIFEST)?, MANIFEST_LIMIT)?;
        let manifest: Manifest = serde_json::from_slice(&data)
            .map_err(|_| anyhow::anyhow!("invalid manifest schema"))?;
        manifest.validate().map_err(anyhow::Error::msg)?;
        let mut diagnostics = BTreeMap::new();
        for v in &manifest.visits {
            if v.slot.client != Client::Cinnabar || v.frames.is_none() {
                continue;
            }
            let name = entry(v.slot);
            if archive.index_for_name(&name).is_none() {
                continue;
            }
            let bytes = read_limited(archive.by_name(&name)?, REPORT_LIMIT)?;
            let report: DiagnosticStageReport = serde_json::from_slice(&bytes)
                .map_err(|_| anyhow::anyhow!("invalid diagnostic schema"))?;
            report.validate().map_err(anyhow::Error::msg)?;
            diagnostics.insert(v.slot.number, report);
        }
        ensure!(
            archive.len() == diagnostics.len() + 1,
            "unexpected bundle member"
        );
        Ok(Self {
            manifest,
            diagnostics,
        })
    }
}
