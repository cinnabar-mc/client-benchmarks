use crate::server::Process;
use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

pub struct Probe(PathBuf);

impl Probe {
    /// Compile the pinned helper outside the timed window, including after cargo install.
    pub fn build(dir: &Path) -> Result<Self> {
        let exe = dir.join(format!("probe{}", env::consts::EXE_SUFFIX));
        for (file, body) in [
            ("go.mod", include_str!("../probe/go.mod")),
            ("go.sum", include_str!("../probe/go.sum")),
            ("main.go", include_str!("../probe/main.go")),
            ("journal.go", include_str!("../probe/journal.go")),
            ("world.go", include_str!("../probe/world.go")),
        ] {
            fs::write(dir.join(file), body)?;
        }
        let status = Command::new("go")
            .current_dir(dir)
            .env("GOWORK", "off")
            .args(["build", "-p", "4", "-mod=readonly", "-o"])
            .arg(&exe)
            .arg(".")
            .status()
            .context("install Go 1.26.1+ for the Bedrock probe")?;
        ensure!(status.success(), "building the Bedrock probe failed");
        Ok(Self(exe))
    }

    pub fn clients(&self, request: Value, deadline: Instant) -> Result<Process> {
        let mut process = Process::start(&mut Command::new(&self.0), deadline)?;
        process.send(&request.to_string())?;
        Ok(process)
    }

    pub fn inspect<T: DeserializeOwned>(&self, request: Value, deadline: Instant) -> Result<T> {
        let out = Process::output(
            &mut Command::new(&self.0),
            Some(request.to_string()),
            deadline,
        )
        .context("world inspection failed")?;
        Ok(serde_json::from_str(&out)?)
    }
}
