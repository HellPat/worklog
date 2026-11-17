//! Host infrastructure contains no feature-specific GUI rendering.
pub mod client;
pub mod orchestrator;
pub mod protocol;
pub mod sensor;
pub mod storage;
use anyhow::{Context, Result};
pub use client::Client;
use std::path::{Path, PathBuf};
/// A short, per-database private runtime path (Unix sockets have a small path limit).
pub fn runtime_dir(db: &Path) -> Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let db = if db.exists() {
        std::fs::canonicalize(db)?
    } else {
        std::fs::canonicalize(db.parent().unwrap_or(Path::new(".")))?.join(
            db.file_name()
                .ok_or_else(|| anyhow::anyhow!("Missing database filename"))?,
        )
    };
    let hash = format!("{:x}", Sha256::digest(db.as_os_str().as_encoded_bytes()));
    let home = std::env::var_os("HOME").context("HOME missing")?;
    Ok(PathBuf::from(home)
        .join("Library/Caches/worklog")
        .join(&hash[..16]))
}
pub fn dispatch() -> Result<bool> {
    let args: Vec<_> = std::env::args_os().collect();
    dispatch_with(&args, |role, db, dir| match role {
        "storage" => storage::run(db, dir),
        "orchestrator" => orchestrator::run(db, dir),
        "audio" => sensor::run(protocol::SensorId::Audio, db, dir),
        "activity" => sensor::run(protocol::SensorId::Activity, db, dir),
        _ => anyhow::bail!("Unknown Worklog process role"),
    })
}
fn dispatch_with(
    args: &[std::ffi::OsString],
    run: impl FnOnce(&str, &Path, &Path) -> Result<()>,
) -> Result<bool> {
    if args.get(1).is_none_or(|s| s != "--worklog-process") {
        return Ok(false);
    }
    let role = args
        .get(2)
        .context("Missing process role")?
        .to_string_lossy();
    let db = PathBuf::from(args.get(3).context("Missing database")?);
    let dir = PathBuf::from(args.get(4).context("Missing runtime directory")?);
    run(&role, &db, &dir)?;
    Ok(true)
}
pub fn spawn(role: &str, db: &Path, dir: &Path) -> Result<std::process::Child> {
    spawn_with_executable(role, db, dir, &std::env::current_exe()?)
}
fn spawn_with_executable(
    role: &str,
    db: &Path,
    dir: &Path,
    executable: &Path,
) -> Result<std::process::Child> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(dir)?;
    let log = dir.join(format!("{role}.log"));
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > 1024 * 1024) {
        let _ = std::fs::rename(&log, log.with_extension("previous.log"));
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(log)?;
    Ok(std::process::Command::new(executable)
        .args(["--worklog-process", role])
        .arg(db)
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log)
        .spawn()?)
}

/// Startup is called on a background thread, before constructing GUI state.
pub fn ensure(db: &Path) -> Result<PathBuf> {
    let dir = runtime_dir(db)?;
    ensure_at(
        &dir,
        |endpoint| {
            protocol::call::<serde_json::Value>(
                endpoint,
                "initialize",
                serde_json::json!({"protocol":protocol::VERSION}),
            )
            .map(|_| ())
        },
        || spawn("orchestrator", db, &dir).map(|_| ()),
        &crate::time_source::SystemTime,
    )
}
fn ensure_at(
    dir: &Path,
    mut initialize: impl FnMut(&Path) -> Result<()>,
    launch: impl FnOnce() -> Result<()>,
    time: &impl crate::time_source::TimeSource,
) -> Result<PathBuf> {
    if initialize(&dir.join("control.sock")).is_err() {
        launch()?;
    }
    let until = time.now() + std::time::Duration::from_secs(90);
    loop {
        if initialize(&dir.join("storage.sock")).is_ok() {
            return Ok(dir.to_owned());
        }
        anyhow::ensure!(time.now() < until, "Worklog storage startup timed out");
        time.sleep(std::time::Duration::from_millis(50));
    }
}

pub fn outbox_dir(db: &Path) -> PathBuf {
    let mut name = db.file_name().unwrap_or_default().to_os_string();
    name.push(".outbox");
    db.with_file_name(name)
}

#[cfg(test)]
#[path = "../../tests/unit/host_bootstrap.rs"]
mod contracts;
