use crate::server::Process;
use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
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

    pub fn clients(&self, request: Value) -> Result<Process> {
        let mut process = Process::start(&mut Command::new(&self.0))?;
        process.send(&request.to_string())?;
        Ok(process)
    }

    pub fn inspect<T: DeserializeOwned>(&self, request: Value) -> Result<T> {
        let mut child = Command::new(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())?;
        let out = child.wait_with_output()?;
        ensure!(out.status.success(), "world inspection failed");
        Ok(serde_json::from_slice(&out.stdout)?)
    }
}
