//! Activity's process implementation; independent of audio and the GUI.
use super::{Capture, CaptureMessage, OwnActivity};
use crate::host::{
    protocol::{Durable, Phase, Status},
    sensor::Sensor,
};
use anyhow::Result;
use std::path::{Path, PathBuf};
pub struct Runtime {
    capture: Capture,
    settings: PathBuf,
    stopping: bool,
    simulated: bool,
    problem: Option<String>,
    authorized: Option<bool>,
}
impl Runtime {
    pub fn new(db: &Path) -> Result<Self> {
        let simulated = std::env::var_os("WORKLOG_SENSOR_TEST").is_some();
        let mut capture = Capture::default();
        if !simulated {
            capture.start()?;
        }
        Ok(Self {
            capture,
            settings: db.with_extension("activity.json"),
            stopping: false,
            simulated,
            problem: None,
            authorized: None,
        })
    }
}
impl Sensor for Runtime {
    fn poll(&mut self) -> Result<Vec<Durable>> {
        let own = OwnActivity::load(&self.settings);
        let mut durable = vec![];
        for event in self.capture.poll() {
            match event {
                CaptureMessage::Activity(event) => {
                    if own.records(&event) {
                        durable.push(Durable::Activity(event));
                    }
                }
                CaptureMessage::Status(authorized) => {
                    self.authorized = Some(authorized);
                    self.problem =
                        (!authorized).then(|| "Accessibility permission is required".into())
                }
                CaptureMessage::Error(error) => self.problem = Some(error),
            }
        }
        if !self.stopping && !self.simulated && self.capture.is_finished() && durable.is_empty() {
            anyhow::bail!(
                "Activity collector stopped: {}",
                self.problem.as_deref().unwrap_or("collector exited")
            );
        }
        Ok(durable)
    }
    fn stop(&mut self) {
        self.stopping = true;
        self.capture.stop();
    }
    fn configure(&mut self, _: serde_json::Value) -> Result<()> {
        Ok(())
    }
    fn finished(&self) -> bool {
        self.capture.is_finished()
    }
    fn status(&self) -> Status {
        Status {
            phase: if self.stopping {
                Phase::Stopping
            } else if self.simulated || self.authorized == Some(true) {
                Phase::Running
            } else if self.authorized == Some(false) {
                Phase::Failed
            } else {
                Phase::Starting
            },
            error: self.problem.clone(),
            pid: Some(std::process::id()),
            ..Default::default()
        }
    }
    fn live(&self) -> serde_json::Value {
        serde_json::to_value(self.status()).unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/activity_runtime.rs"]
mod contracts;
