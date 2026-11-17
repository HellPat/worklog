//! Local macOS activity capture. The display is condensed; stored payloads are not.
mod queries;
pub(crate) mod storage;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ActivityPayload {
    pub event_id: String,
    pub time: i64,
    pub application: String,
    pub action: String,
    #[serde(default)]
    pub bundle_id: String,
    #[serde(default)]
    pub window: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub identifier: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub metadata: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl ActivityPayload {
    /// Lightweight GUI projection only. The original OS payload stays in SQLite.
    pub fn display(mut self) -> Self {
        self.extra.clear();
        self.metadata = serde_json::json!({"event": {
            "notification": self.metadata["event"]["notification"],
            "authorized": self.metadata["event"]["authorized"]
        }});
        self
    }
    pub fn is_worklog(&self) -> bool {
        self.bundle_id == "com.hellpat.worklog"
            || self.bundle_id.starts_with("com.hellpat.worklog.")
            || (self.bundle_id.is_empty()
                && matches!(self.application.as_str(), "Worklog" | "Worklog Activity"))
    }
    pub fn summary(&self) -> String {
        match self.action.as_str() {
            "application" => format!("Switched to {}", self.application),
            "navigation" => format!("Opened a page in {}", self.application),
            "click" | "right_click" => {
                let target = if self.target.is_empty() {
                    &self.role
                } else {
                    &self.target
                };
                if target.is_empty() {
                    format!("Clicked in {}", self.application)
                } else {
                    format!("Clicked {target}")
                }
            }
            "capture_started" => "Computer activity capture started".into(),
            "capture_stopped" => "Computer activity capture stopped".into(),
            "permission_changed" => {
                if self.metadata["event"]["authorized"] == true {
                    "Accessibility permission granted".into()
                } else {
                    "Accessibility permission unavailable".into()
                }
            }
            "accessibility" => {
                let notification = self.metadata["event"]["notification"]
                    .as_str()
                    .unwrap_or("Accessibility event");
                match notification.trim_start_matches("AX") {
                    "FocusedUIElementChanged" => "Focus changed".into(),
                    "FocusedWindowChanged" | "MainWindowChanged" => "Window changed".into(),
                    "TitleChanged" => "Page title updated".into(),
                    "ValueChanged" => "Value changed".into(),
                    "SelectedChildrenChanged" | "SelectedTextChanged" => "Selection changed".into(),
                    _ => "App updated".into(),
                }
            }
            "focus" => {
                if self.target.is_empty() {
                    format!("Focus changed in {}", self.application)
                } else {
                    format!("Focused {}", self.target)
                }
            }
            _ => format!("{} · {}", self.application, self.action),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OwnActivity {
    Off,
    #[default]
    Hidden,
    Visible,
}
impl OwnActivity {
    pub const ALL: [Self; 3] = [Self::Off, Self::Hidden, Self::Visible];
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Hidden => "Hidden",
            Self::Visible => "Visible",
        }
    }
    pub fn records(self, event: &ActivityPayload) -> bool {
        self != Self::Off || !event.is_worklog()
    }
    pub fn shows(self, event: &ActivityPayload) -> bool {
        self == Self::Visible || !event.is_worklog()
    }
    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub fn save(self, path: &std::path::Path) -> Result<()> {
        let temporary = path.with_extension("activity.tmp");
        std::fs::write(&temporary, serde_json::to_vec(&self)?)?;
        std::fs::rename(temporary, path)?;
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct ActivityEntry {
    pub id: i64,
    pub event: Arc<ActivityPayload>,
}

/// Export a complete journey group, including unknown OS attributes, as private
/// JSON. Opening is left to the UI so tests never launch an editor.
pub fn write_details(directory: &std::path::Path, entries: &[ActivityEntry]) -> Result<PathBuf> {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    std::fs::create_dir_all(directory)?;
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    let first = entries.first().context("No activity to inspect")?;
    let path = directory.join(format!("worklog-activity-{}.json", first.id));
    let value: Vec<_> = entries
        .iter()
        .map(|entry| serde_json::json!({"id":entry.id,"event":entry.event.as_ref()}))
        .collect();
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(&mut file, &value)?;
    file.write_all(b"\n")?;
    file.persist(&path)?;
    Ok(path)
}
#[derive(Clone, Debug)]
pub struct ActivityGroup {
    pub entries: Vec<ActivityEntry>,
}
impl ActivityGroup {
    pub fn id(&self) -> i64 {
        self.entries.first().map(|entry| entry.id).unwrap_or(0)
    }
    pub fn time(&self) -> i64 {
        self.entries
            .first()
            .map(|entry| entry.event.time)
            .unwrap_or(0)
    }
    pub fn summary(&self) -> String {
        if self.entries.len() == 1 {
            self.entries[0].event.summary()
        } else {
            format!(
                "{} · {} events",
                self.entries[0].event.application,
                self.entries.len()
            )
        }
    }
}
pub fn groups(entries: &[ActivityEntry]) -> Vec<ActivityGroup> {
    let mut result: Vec<ActivityGroup> = Vec::new();
    for entry in entries {
        let join = result
            .last()
            .and_then(|group| group.entries.last())
            .is_some_and(|last| {
                last.event.bundle_id == entry.event.bundle_id
                    && last.event.application == entry.event.application
                    && entry.event.time - last.event.time <= 5000
                    && entry.event.time >= last.event.time
                    && !matches!(
                        entry.event.action.as_str(),
                        "capture_started" | "capture_stopped"
                    )
                    && !matches!(
                        last.event.action.as_str(),
                        "capture_started" | "capture_stopped"
                    )
            });
        if join {
            if let Some(group) = result.last_mut() {
                group.entries.push(entry.clone());
            }
        } else {
            result.push(ActivityGroup {
                entries: vec![entry.clone()],
            });
        }
    }
    result
}
/// Consecutive visits to an application; returning after another app starts a
/// new visit. Raw events are retained, and journey_groups projects its children.
pub fn app_groups(entries: &[ActivityEntry]) -> Vec<ActivityGroup> {
    let mut visits: Vec<ActivityGroup> = Vec::new();
    for entry in entries {
        let join = visits
            .last()
            .and_then(|visit| visit.entries.last())
            .is_some_and(|last| {
                last.event.application == entry.event.application
                    && last.event.bundle_id == entry.event.bundle_id
                    && entry.event.time >= last.event.time
                    && entry.event.time - last.event.time <= 5 * 60 * 1000
                    && !matches!(
                        entry.event.action.as_str(),
                        "capture_started" | "capture_stopped"
                    )
                    && !matches!(
                        last.event.action.as_str(),
                        "capture_started" | "capture_stopped"
                    )
            });
        if join {
            if let Some(visit) = visits.last_mut() {
                visit.entries.push(entry.clone());
            }
        } else {
            visits.push(ActivityGroup {
                entries: vec![entry.clone()],
            });
        }
    }
    visits
}
/// Human journey projection: each app/window/page change or deliberate action
/// gets its own timestamped row. Background AX notifications remain inspectable
/// under that row rather than flooding the conversation.
pub fn journey_groups(entries: &[ActivityEntry]) -> Vec<ActivityGroup> {
    let mut result: Vec<ActivityGroup> = Vec::new();
    for entry in entries {
        let previous = result.last().and_then(|group| group.entries.first());
        let context_changed = previous.is_none_or(|previous| {
            previous.event.application != entry.event.application
                || previous.event.bundle_id != entry.event.bundle_id
                || previous.event.window != entry.event.window
                || (entry.event.url.is_some() && entry.event.url != previous.event.url)
        });
        let deliberate = matches!(
            entry.event.action.as_str(),
            "application"
                | "navigation"
                | "click"
                | "right_click"
                | "capture_started"
                | "capture_stopped"
                | "permission_changed"
        );
        let focused = entry.event.action == "focus"
            && !entry.event.target.is_empty()
            && previous.is_none_or(|previous| {
                previous.event.target != entry.event.target
                    || previous.event.role != entry.event.role
            });
        if context_changed || deliberate || focused {
            result.push(ActivityGroup {
                entries: vec![entry.clone()],
            });
        } else if let Some(group) = result.last_mut() {
            group.entries.push(entry.clone());
        }
    }
    result
}
pub enum CaptureMessage {
    Status(bool),
    Activity(ActivityPayload),
    Error(String),
}
pub fn parse_message(line: &str) -> Result<CaptureMessage> {
    let value: Value = serde_json::from_str(line)?;
    Ok(match value["type"].as_str() {
        Some("status") => CaptureMessage::Status(
            value["authorized"]
                .as_bool()
                .context("Missing accessibility status")?,
        ),
        Some("activity") => CaptureMessage::Activity(serde_json::from_value(value)?),
        Some("error") => CaptureMessage::Error(
            value["message"]
                .as_str()
                .unwrap_or("Activity capture failed")
                .into(),
        ),
        _ => CaptureMessage::Activity(ActivityPayload {
            event_id: uuid::Uuid::new_v4().to_string(),
            time: chrono::Utc::now().timestamp_millis(),
            application: "macOS".into(),
            action: "native_event".into(),
            metadata: value,
            ..Default::default()
        }),
    })
}
const HELPER_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.hellpat.worklog.activity</string>
<key>CFBundleName</key><string>Worklog Activity</string>
<key>CFBundleDisplayName</key><string>Worklog Activity</string>
<key>CFBundleExecutable</key><string>worklog-activity</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSUIElement</key><true/>
<key>NSAccessibilityUsageDescription</key><string>Log your app, window, and control activity locally in your Worklog timeline.</string>
</dict></plist>"#;
fn install_helper(directory: &std::path::Path, bytes: &[u8]) -> Result<PathBuf> {
    install_helper_with(directory, bytes, Command::new("/usr/bin/codesign"))
}
fn install_helper_with(
    directory: &std::path::Path,
    bytes: &[u8],
    mut signer: Command,
) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(directory)?;
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    let bundle = directory.join("Worklog Activity.app");
    let contents = bundle.join("Contents");
    let path = contents.join("MacOS/worklog-activity");
    let plist = contents.join("Info.plist");
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    bytes.hash(&mut hash);
    HELPER_PLIST.hash(&mut hash);
    let fingerprint = format!("{:016x}", hash.finish());
    let stamp = directory.join("activity-source-fingerprint");
    if !path.is_file()
        || std::fs::read_to_string(&stamp).ok().as_deref() != Some(fingerprint.as_str())
        || std::fs::read_to_string(&plist).ok().as_deref() != Some(HELPER_PLIST)
    {
        std::fs::create_dir_all(path.parent().context("Missing helper directory")?)?;
        let staged = path.with_extension(format!("{}.new", std::process::id()));
        std::fs::write(&staged, bytes)?;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(staged, &path)?;
        std::fs::write(&plist, HELPER_PLIST)?;
        let signed = signer
            .args([
                "--force",
                "--sign",
                "-",
                "--identifier",
                "com.hellpat.worklog.activity",
                "--requirements",
                "=designated => identifier \"com.hellpat.worklog.activity\";",
            ])
            .arg(&bundle)
            .output()
            .context("Could not sign the Accessibility helper")?;
        if !signed.status.success() {
            anyhow::bail!(
                "Could not sign the Accessibility helper: {}",
                String::from_utf8_lossy(&signed.stderr)
            );
        }
        std::fs::write(&stamp, &fingerprint)?;
    }
    Ok(path)
}
fn helper_path() -> Result<PathBuf> {
    let directory = PathBuf::from(std::env::var_os("HOME").context("HOME is unavailable")?)
        .join("Library/Application Support/worklog/helpers");
    install_helper(
        &directory,
        include_bytes!(concat!(env!("OUT_DIR"), "/worklog-activity")),
    )
}
/// Read the exact helper identity used by activity capture without requesting access.
pub fn accessibility_status() -> Result<bool> {
    accessibility_status_with(Command::new(helper_path()?))
}
fn accessibility_status_with(mut command: Command) -> Result<bool> {
    let result = command.arg("--permission-status").output()?;
    anyhow::ensure!(result.status.success(), "Accessibility status check failed");
    match parse_message(std::str::from_utf8(&result.stdout)?.trim())? {
        CaptureMessage::Status(authorized) => Ok(authorized),
        _ => anyhow::bail!("Accessibility helper returned an invalid status"),
    }
}
struct StartedCapture {
    child: Child,
    events: Receiver<CaptureMessage>,
    reader: thread::JoinHandle<()>,
}

type StartupJob = Box<dyn FnOnce() + Send>;
struct StartupLauncher(fn(StartupJob) -> std::io::Result<thread::JoinHandle<()>>);
impl Default for StartupLauncher {
    fn default() -> Self {
        Self(|job| {
            thread::Builder::new()
                .name("worklog-activity-startup".into())
                .spawn(job)
        })
    }
}

#[derive(Default)]
pub struct Capture {
    startup_launcher: StartupLauncher,
    starting: Option<Receiver<Result<StartedCapture>>>,
    start_cancelled: bool,
    child: Option<Child>,
    events: Option<Receiver<CaptureMessage>>,
    reader: Option<thread::JoinHandle<()>>,
    restart_requested: bool,
    permission_events: Option<Receiver<CaptureMessage>>,
}
impl Capture {
    #[cfg(test)]
    pub(crate) fn canned_messages() -> (Self, mpsc::Sender<CaptureMessage>) {
        let (tx, rx) = mpsc::channel();
        let mut capture = Self::default();
        capture.events = Some(rx);
        (capture, tx)
    }
    pub fn start(&mut self) -> Result<()> {
        self.begin_start(Self::start_collector)
    }
    fn begin_start(
        &mut self,
        start: impl FnOnce() -> Result<StartedCapture> + Send + 'static,
    ) -> Result<()> {
        if self.child.is_some() {
            self.restart_requested = true;
            return Ok(());
        }
        if self.starting.is_some() {
            self.start_cancelled = false;
            return Ok(());
        }
        let (tx, rx) = mpsc::channel();
        (self.startup_launcher.0)(Box::new(move || {
            let _ = tx.send(start());
        }))?;
        self.starting = Some(rx);
        self.start_cancelled = false;
        Ok(())
    }
    fn start_collector() -> Result<StartedCapture> {
        Self::start_collector_with(Command::new(helper_path()?))
    }
    fn start_collector_with(mut command: Command) -> Result<StartedCapture> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Could not start local computer activity capture")?;
        let output = child
            .stdout
            .take()
            .context("Activity output is unavailable")?;
        let (tx, rx) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let message = match line {
                    Ok(line) => parse_message(&line).unwrap_or_else(|error| {
                        CaptureMessage::Error(format!(
                            "Activity event could not be decoded: {error}; raw event: {line}"
                        ))
                    }),
                    Err(error) => CaptureMessage::Error(error.to_string()),
                };
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        Ok(StartedCapture {
            child,
            events: rx,
            reader,
        })
    }
    pub fn stop(&mut self) {
        self.start_cancelled = true;
        self.restart_requested = false;
        if let Some(child) = &mut self.child {
            drop(child.stdin.take());
        }
    }
    pub fn is_finished(&self) -> bool {
        self.child.is_none()
            && self.starting.is_none()
            && self
                .reader
                .as_ref()
                .is_none_or(|reader| reader.is_finished())
    }
    pub fn request_accessibility(&mut self) -> Result<()> {
        self.request_accessibility_with(helper_path()?, Command::new("/usr/bin/open"))
    }
    fn request_accessibility_with(&mut self, path: PathBuf, mut open: Command) -> Result<()> {
        let bundle = path
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .context("Missing helper app")?
            .to_path_buf();
        let (tx, rx) = mpsc::channel();
        self.permission_events = Some(rx);
        thread::spawn(move || {
            let result = (|| -> Result<()> {
                let status = open
                    .args(["-n", "-a"])
                    .arg(bundle)
                    .args(["--args", "--request"])
                    .status()?;
                if !status.success() {
                    anyhow::bail!("macOS could not open the Accessibility permission helper");
                }
                let child = Command::new(path)
                    .arg("--watch-permission")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()?;
                // An invalid status frame must also stop the watcher. Dropping
                // std::process::Child alone leaves its process running.
                struct Watcher(std::process::Child);
                impl Drop for Watcher {
                    fn drop(&mut self) {
                        let _ = self.0.kill();
                        let _ = self.0.wait();
                    }
                }
                let mut child = Watcher(child);
                let output = child
                    .0
                    .stdout
                    .take()
                    .context("Missing permission status output")?;
                for line in BufReader::new(output).lines() {
                    if tx.send(parse_message(&line?)?).is_err() {
                        let _ = child.0.kill();
                        break;
                    }
                }
                let status = child.0.wait()?;
                if !status.success() {
                    anyhow::bail!("Accessibility status check failed");
                }
                Ok(())
            })();
            if let Err(error) = result {
                let _ = tx.send(CaptureMessage::Error(error.to_string()));
            }
        });
        Ok(())
    }
    pub fn poll(&mut self) -> Vec<CaptureMessage> {
        let mut startup_events = Vec::new();
        if let Some(result) = self.starting.as_ref().map(|rx| rx.try_recv()) {
            match result {
                Ok(Ok(mut started)) => {
                    self.starting = None;
                    if self.start_cancelled {
                        drop(started.child.stdin.take());
                    }
                    self.child = Some(started.child);
                    self.reader = Some(started.reader);
                    self.events = Some(started.events);
                }
                Ok(Err(error)) => {
                    self.starting = None;
                    startup_events.push(CaptureMessage::Error(error.to_string()));
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.starting = None;
                    startup_events.push(CaptureMessage::Error(
                        "Activity startup worker stopped".into(),
                    ));
                }
            }
        }
        if self
            .child
            .as_mut()
            .is_some_and(|child| child.try_wait().ok().flatten().is_some())
            && self
                .reader
                .as_ref()
                .is_none_or(|reader| reader.is_finished())
        {
            if let Some(reader) = self.reader.take() {
                let _ = reader.join();
            }
            self.child = None;
        }
        let mut messages: Vec<_> = self
            .events
            .as_ref()
            .map(|events| events.try_iter().collect())
            .unwrap_or_default();
        messages.extend(startup_events);
        if let Some(events) = &self.permission_events {
            messages.extend(events.try_iter());
        }
        if self.child.is_none() && self.restart_requested {
            self.restart_requested = false;
            if let Err(error) = self.start() {
                messages.push(CaptureMessage::Error(error.to_string()));
            }
        }
        messages
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/activity_collector.rs"]
mod collector_contracts;

#[cfg(test)]
mod tests {
    #[test]
    fn app_visits_group_navigation_but_not_app_switches_or_long_gaps() {
        use super::*;
        let entries: Vec<_> = [
            (100, "Chrome", "a"),
            (200, "Chrome", "b"),
            (300, "Zed", "file"),
            (400, "Chrome", "c"),
            (400_000, "Chrome", "d"),
        ]
        .into_iter()
        .enumerate()
        .map(|(id, (time, application, url))| ActivityEntry {
            id: id as i64,
            event: Arc::new(ActivityPayload {
                time,
                application: application.into(),
                bundle_id: application.into(),
                action: "navigation".into(),
                url: Some(url.into()),
                ..Default::default()
            }),
        })
        .collect();
        let visits = app_groups(&entries);
        assert_eq!(
            visits
                .iter()
                .map(|visit| visit.entries.len())
                .collect::<Vec<_>>(),
            [2, 1, 1, 1]
        );
        let children = journey_groups(&visits[0].entries);
        assert_eq!(
            children.iter().map(ActivityGroup::time).collect::<Vec<_>>(),
            [100, 200]
        );
        assert_eq!(
            visits
                .iter()
                .flat_map(|group| group.entries.iter().map(|entry| entry.id))
                .collect::<Vec<_>>(),
            [0, 1, 2, 3, 4]
        );
    }
    #[test]
    fn own_activity_defaults_hidden_and_modes_keep_other_apps_unchanged() -> Result<()> {
        use super::*;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("activity.json");
        assert_eq!(OwnActivity::load(&path), OwnActivity::Hidden);
        let own = ActivityPayload {
            application: "Worklog".into(),
            bundle_id: "com.hellpat.worklog".into(),
            ..Default::default()
        };
        let other = ActivityPayload {
            application: "Chrome".into(),
            bundle_id: "com.google.Chrome".into(),
            window: "Worklog".into(),
            ..Default::default()
        };
        for mode in OwnActivity::ALL {
            mode.save(&path)?;
            assert_eq!(OwnActivity::load(&path), mode);
            assert!(mode.records(&other));
            assert!(mode.shows(&other));
        }
        assert!(!OwnActivity::Off.records(&own));
        assert!(OwnActivity::Hidden.records(&own));
        assert!(!OwnActivity::Hidden.shows(&own));
        assert!(OwnActivity::Visible.shows(&own));
        Ok(())
    }
    #[test]
    fn details_export_keeps_complete_group_and_unknown_attributes_private() -> Result<()> {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir()?;
        let event = ActivityPayload {
            event_id: "test".into(),
            metadata: serde_json::json!({"children":[{"unknown":"retained"}]}),
            ..Default::default()
        };
        let entries = vec![
            ActivityEntry {
                id: 1,
                event: Arc::new(event.clone()),
            },
            ActivityEntry {
                id: 2,
                event: Arc::new(event.clone()),
            },
        ];
        let path = write_details(&directory.path().join("details"), &entries)?;
        let exported: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(exported.as_array().unwrap().len(), 2);
        assert_eq!(exported[0]["event"], serde_json::to_value(event)?);
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            write_details(&directory.path().join("details"), &entries)?,
            path
        );
        Ok(())
    }
    #[test]
    fn journey_keeps_page_changes_and_clicks_on_their_own_timestamps() {
        use super::*;
        let entries: Vec<_> = [
            (100, "application", "https://example.org/a", ""),
            (110, "accessibility", "https://example.org/a", ""),
            (200, "click", "https://example.org/a", "Next"),
            (210, "accessibility", "https://example.org/a", ""),
            (300, "navigation", "https://example.org/b", ""),
        ]
        .into_iter()
        .enumerate()
        .map(|(id, (time, action, url, target))| ActivityEntry {
            id: id as i64,
            event: Arc::new(ActivityPayload {
                time,
                action: action.into(),
                application: "Browser".into(),
                window: "Page".into(),
                url: Some(url.into()),
                target: target.into(),
                ..Default::default()
            }),
        })
        .collect();
        let groups = journey_groups(&entries);
        assert_eq!(
            groups.iter().map(|g| g.time()).collect::<Vec<_>>(),
            vec![100, 200, 300]
        );
        assert_eq!(
            groups
                .iter()
                .flat_map(|g| g.entries.iter().map(|e| e.id))
                .collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 4]
        );
        assert_eq!(
            groups[2].entries[0].event.url.as_deref(),
            Some("https://example.org/b")
        );
    }

    use super::*;
    #[test]
    fn permission_helper_has_stable_bundle_identity_and_is_not_reinstalled() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/worklog-activity"));
        let executable = install_helper(dir.path(), bytes)?;
        let before = std::fs::metadata(&executable)?.modified()?;
        assert_eq!(install_helper(dir.path(), bytes)?, executable);
        assert_eq!(before, std::fs::metadata(&executable)?.modified()?);
        let bundle = executable
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let verified = Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(bundle)
            .output()?;
        assert!(
            verified.status.success(),
            "{}",
            String::from_utf8_lossy(&verified.stderr)
        );
        let identity = Command::new("/usr/bin/codesign")
            .args(["-d", "-r-"])
            .arg(bundle)
            .output()?;
        assert!(identity.status.success());
        let requirement = format!(
            "{}{}",
            String::from_utf8_lossy(&identity.stdout),
            String::from_utf8_lossy(&identity.stderr)
        );
        assert!(
            requirement.contains("identifier \"com.hellpat.worklog.activity\""),
            "{requirement}"
        );
        Ok(())
    }
    #[test]
    fn unknown_native_messages_keep_the_entire_payload() {
        let raw = serde_json::json!({"type":"future_notification", "attributes":{"text":"full value","error":-1}});
        let CaptureMessage::Activity(event) = parse_message(&raw.to_string()).unwrap() else {
            panic!("expected raw event")
        };
        assert_eq!(event.metadata, raw);
    }
    #[test]
    fn grouping_retains_every_event_and_session_boundaries() {
        let entries: Vec<_> = [
            (0, "capture_started"),
            (1, "focus"),
            (2, "click"),
            (8000, "focus"),
            (8001, "capture_stopped"),
        ]
        .into_iter()
        .enumerate()
        .map(|(id, (time, action))| ActivityEntry {
            id: id as i64,
            event: Arc::new(ActivityPayload {
                time,
                action: action.into(),
                application: "Editor".into(),
                bundle_id: "editor".into(),
                ..Default::default()
            }),
        })
        .collect();
        let grouped = groups(&entries);
        assert_eq!(
            grouped.iter().map(|g| g.entries.len()).collect::<Vec<_>>(),
            vec![1, 2, 1, 1]
        );
        assert_eq!(
            grouped
                .iter()
                .flat_map(|g| g.entries.iter().map(|e| e.id))
                .collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 4]
        );
    }
}

/// Consecutive events under the same app/page headline share one tree node.
/// Blank AX notifications inherit the current page instead of becoming titles.
pub fn page_groups(entries: &[ActivityEntry]) -> Vec<ActivityGroup> {
    let mut groups: Vec<ActivityGroup> = Vec::new();
    let mut headline = String::new();
    let mut url: Option<String> = None;
    for entry in entries {
        let e = &entry.event;
        let same_app = groups
            .last()
            .and_then(|g| g.entries.last())
            .is_some_and(|last| {
                last.event.application == e.application && last.event.bundle_id == e.bundle_id
            });
        let changed = !same_app
            || (!e.window.is_empty() && e.window != headline)
            || (e.url.is_some() && url.is_some() && e.url != url);
        if changed || groups.is_empty() {
            headline = e.window.clone();
            url = e.url.clone();
            groups.push(ActivityGroup {
                entries: vec![entry.clone()],
            });
        } else if let Some(group) = groups.last_mut() {
            if e.url.is_some() {
                url = e.url.clone();
            }
            group.entries.push(entry.clone());
        }
    }
    groups
}

#[cfg(test)]
mod page_group_tests {
    use super::*;
    fn event(id: i64, title: &str, url: Option<&str>) -> ActivityEntry {
        ActivityEntry {
            id,
            event: Arc::new(ActivityPayload {
                event_id: id.to_string(),
                time: id,
                application: "Chrome".into(),
                window: title.into(),
                url: url.map(str::to_owned),
                action: "accessibility".into(),
                ..Default::default()
            }),
        }
    }
    #[test]
    fn repeated_headlines_nest_without_merging_different_pages() {
        let entries = vec![
            event(1, "First", Some("https://one.test")),
            event(2, "First", None),
            event(3, "", None),
            event(4, "Second", None),
            event(5, "Second", None),
            event(6, "Second", Some("https://two.test")),
            event(7, "Second", Some("https://three.test")),
            event(8, "First", None),
        ];
        let groups = page_groups(&entries);
        assert_eq!(
            groups.iter().map(|g| g.entries.len()).collect::<Vec<_>>(),
            vec![3, 3, 1, 1]
        );
        assert_eq!(
            groups
                .iter()
                .flat_map(|g| g.entries.iter().map(|e| e.id))
                .collect::<Vec<_>>(),
            (1..=8).collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
mod startup_cancellation_tests {
    use super::*;
    #[test]
    fn shutdown_waits_for_pending_helper_startup_and_reports_failures() {
        let (tx, rx) = mpsc::channel();
        let mut capture = Capture::default();
        capture.starting = Some(rx);
        capture.stop();
        assert!(!capture.is_finished());
        assert!(capture.poll().is_empty());
        assert!(
            tx.send(Err(anyhow::anyhow!("Synthetic helper failure")))
                .is_ok()
        );
        assert!(
            matches!(capture.poll().as_slice(),[CaptureMessage::Error(message)] if message.contains("Synthetic helper failure"))
        );
        assert!(capture.is_finished());
    }
}

pub mod runtime;

#[cfg(test)]
mod human_readable_activity_contracts {
    use super::*;
    #[test]
    fn native_events_have_short_meaningful_titles_instead_of_raw_ax_notifications() {
        let mut e = ActivityPayload {
            application: "Chrome".into(),
            ..Default::default()
        };
        for (action, expected) in [
            ("capture_started", "Computer activity capture started"),
            ("capture_stopped", "Computer activity capture stopped"),
            ("focus", "Focus changed in Chrome"),
            ("click", "Clicked in Chrome"),
            ("right_click", "Clicked in Chrome"),
            ("something_new", "Chrome · something_new"),
        ] {
            e.action = action.into();
            assert_eq!(e.summary(), expected);
        }
        e.role = "AXButton".into();
        e.action = "click".into();
        assert_eq!(e.summary(), "Clicked AXButton");
        e.target = "Continue".into();
        assert_eq!(e.summary(), "Clicked Continue");
        e.action = "focus".into();
        assert_eq!(e.summary(), "Focused Continue");
        e.action = "permission_changed".into();
        e.metadata = serde_json::json!({"event":{"authorized":true}});
        assert_eq!(e.summary(), "Accessibility permission granted");
        e.metadata = serde_json::json!({"event":{"authorized":false}});
        assert_eq!(e.summary(), "Accessibility permission unavailable");
        e.action = "accessibility".into();
        for (notification, expected) in [
            ("AXFocusedUIElementChanged", "Focus changed"),
            ("AXFocusedWindowChanged", "Window changed"),
            ("AXMainWindowChanged", "Window changed"),
            ("AXTitleChanged", "Page title updated"),
            ("AXValueChanged", "Value changed"),
            ("AXSelectedChildrenChanged", "Selection changed"),
            ("AXSelectedTextChanged", "Selection changed"),
            ("AXNewEvent", "App updated"),
        ] {
            e.metadata = serde_json::json!({"event":{"notification":notification}});
            assert_eq!(e.summary(), expected);
        }
        e.metadata = Value::Null;
        assert_eq!(e.summary(), "App updated");
    }
    #[test]
    fn collector_status_and_error_frames_are_explicit_and_malformed_status_is_rejected()
    -> Result<()> {
        assert!(matches!(
            parse_message(r#"{"type":"status","authorized":true}"#)?,
            CaptureMessage::Status(true)
        ));
        assert!(matches!(
            parse_message(r#"{"type":"status","authorized":false}"#)?,
            CaptureMessage::Status(false)
        ));
        assert!(parse_message(r#"{"type":"status"}"#).is_err());
        for (json, expected) in [
            (r#"{"type":"error","message":"Denied"}"#, "Denied"),
            (r#"{"type":"error"}"#, "Activity capture failed"),
        ] {
            let CaptureMessage::Error(error) = parse_message(json)? else {
                anyhow::bail!("Wrong frame kind");
            };
            assert_eq!(error, expected);
        }
        assert!(parse_message("not json").is_err());
        Ok(())
    }
    #[test]
    fn own_activity_identity_handles_helper_bundles_and_old_nameless_imports() {
        for (application, bundle, expected) in [
            ("Worklog", "", true),
            ("Worklog Activity", "", true),
            ("Worklog", "other.bundle", false),
            ("Other", "com.hellpat.worklog.helper", true),
            ("Other", "", false),
        ] {
            let e = ActivityPayload {
                application: application.into(),
                bundle_id: bundle.into(),
                ..Default::default()
            };
            assert_eq!(e.is_worklog(), expected);
        }
    }
}
