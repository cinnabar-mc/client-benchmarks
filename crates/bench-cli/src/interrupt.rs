//! Turns Ctrl-C into an error, so that temporary worlds and child processes are cleaned up.
use anyhow::{Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Make [`check`] fail after Ctrl-C or a termination signal. A second one exits at once.
pub fn watch() -> Result<()> {
    ctrlc::set_handler(|| {
        if INTERRUPTED.swap(true, Relaxed) {
            std::process::exit(130);
        }
    })?;
    Ok(())
}

/// Call this in every loop that can take long.
pub fn check() -> Result<()> {
    ensure!(!INTERRUPTED.load(Relaxed), "interrupted");
    Ok(())
}
