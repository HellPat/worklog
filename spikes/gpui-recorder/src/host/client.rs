//! GUI adapter: all IPC waits happen on a worker. No sensor is owned by the window.
#[cfg(test)]
#[path = "../../tests/unit/host_client.rs"]
mod edge_contracts;
#[cfg(test)]
#[path = "../../tests/support/canned_endpoint.rs"]
mod endpoint;
use super::{
    protocol::{self, AudioLive, Durable, Page, Phase, SensorId, Start, Status},
    storage::Outbox,
};
use crate::time_source::TimeSource;
use crate::{
    activity::ActivityEntry, audio_settings::AudioSettings, local_audio::ModelChoice,
    recording::ButtonState,
};
use anyhow::Result;
#[cfg(test)]
pub(crate) use endpoint::Endpoint;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::Duration,
};
/// UI-facing updates. Live words and amplitude travel in replaceable snapshots;
/// finalized transcript, readiness, and problem transitions have explicit types.
#[derive(Clone, Debug)]
pub enum Event {
    Transcript(crate::model::Segment),
    TranscriptDeleted(i64),
    AudioProblem {
        previous: Option<String>,
        current: Option<String>,
    },
    Ready,
    ServiceError(String),
}
enum Command {
    Start(SensorId, AudioSettings),
    Stop(SensorId),
    Configure(AudioSettings),
    Comment(Durable),
    Close,
}
struct CommandEnvelope {
    revision: u64,
    command: Command,
}
enum Update {
    Status(u64, BTreeMap<SensorId, Status>),
    Live(AudioLive),
    Event(Event),
    Activity(ActivityEntry),
    Changed,
    Error(String),
    Closed,
}
#[derive(Default)]
struct Latest {
    status: Option<(u64, BTreeMap<SensorId, Status>)>,
    live: Option<AudioLive>,
}
pub struct Client {
    latest: Arc<Mutex<Latest>>,
    commands: Sender<CommandEnvelope>,
    revision: u64,
    updates: Receiver<Update>,
    pub selected: [bool; 2],
    pub statuses: BTreeMap<SensorId, Status>,
    live: AudioLive,
    events: Vec<Event>,
    activity: Vec<ActivityEntry>,
    changed: bool,
    ui_changed: bool,
    stopping: bool,
    cue: bool,
    ready: bool,
    seen_finals: BTreeSet<uuid::Uuid>,
    closing: bool,
    closed: bool,
}
impl Client {
    pub fn new(db: &Path) -> Self {
        Self::connect(db, None)
    }
    /// Connect to a discovered host at an explicit runtime directory.
    pub fn at(db: &Path, dir: std::path::PathBuf) -> Self {
        Self::connect(db, Some(dir))
    }
    fn connect(db: &Path, dir: Option<std::path::PathBuf>) -> Self {
        let (client, rx, tx) = Self::channels();
        let worker_latest = client.latest.clone();
        let initial_cursor = crate::Store::open_view(db)
            .and_then(|s| s.change_cursor())
            .unwrap_or(0);
        let db = db.to_owned();
        thread::spawn(move || {
            if let Err(error) = worker(&db, rx, &tx, worker_latest, initial_cursor, dir) {
                let _ = tx.send(Update::Error(format!("Worklog service: {error:#}")));
            }
        });
        client
    }
    fn channels() -> (Self, Receiver<CommandEnvelope>, SyncSender<Update>) {
        let (commands, rx) = mpsc::channel();
        let (tx, updates) = mpsc::sync_channel(512);
        let latest = Arc::new(Mutex::new(Latest::default()));
        let client = Self {
            latest,
            commands,
            revision: 0,
            updates,
            selected: [true, true],
            statuses: BTreeMap::new(),
            live: AudioLive::default(),
            events: vec![],
            activity: vec![],
            changed: false,
            ui_changed: false,
            stopping: false,
            cue: false,
            ready: false,
            seen_finals: BTreeSet::new(),
            closing: false,
            closed: false,
        };
        (client, rx, tx)
    }

    #[cfg(test)]
    pub(crate) fn disconnected() -> Self {
        Self::channels().0
    }

    #[cfg(test)]
    pub(crate) fn canned() -> (Self, Canned) {
        let (client, commands, updates) = Self::channels();
        (
            client,
            Canned {
                _commands: commands,
                updates,
            },
        )
    }

    fn send_command(&mut self, command: Command) -> Result<()> {
        self.revision += 1;
        self.commands.send(CommandEnvelope {
            revision: self.revision,
            command,
        })?;
        Ok(())
    }
    pub fn stop(&mut self) {
        self.stopping = true;
        for id in [SensorId::Audio, SensorId::Activity] {
            let _ = self.send_command(Command::Stop(id));
        }
    }
    pub fn toggle(
        &mut self,
        devices: &AudioSettings,
        _model: ModelChoice,
        _directory: &Path,
    ) -> Result<()> {
        if self.is_running() || self.is_starting() {
            self.stop();
        } else {
            anyhow::ensure!(
                self.selected.iter().any(|v| *v),
                "Choose at least one sensor"
            );
            self.stopping = false;
            for (i, id) in [SensorId::Audio, SensorId::Activity]
                .into_iter()
                .enumerate()
            {
                if self.selected[i] {
                    self.start_one(id, devices)?;
                }
            }
        }
        Ok(())
    }
    fn start_one(&mut self, id: SensorId, devices: &AudioSettings) -> Result<()> {
        self.send_command(Command::Start(id, devices.clone()))?;
        self.statuses.insert(
            id,
            Status {
                phase: Phase::Starting,
                ..Default::default()
            },
        );
        Ok(())
    }
    pub fn select(&mut self, id: SensorId, enabled: bool, devices: &AudioSettings) -> Result<()> {
        let running = self.is_running();
        self.selected[if id == SensorId::Audio { 0 } else { 1 }] = enabled;
        if running {
            if enabled {
                self.start_one(id, devices)?;
            } else {
                self.send_command(Command::Stop(id))?;
                self.statuses.entry(id).or_default().phase = Phase::Stopping;
            }
        }
        Ok(())
    }
    /// Apply one sensor directly, without restarting an already active peer.
    pub fn set_active(
        &mut self,
        id: SensorId,
        enabled: bool,
        devices: &AudioSettings,
    ) -> Result<()> {
        anyhow::ensure!(!self.closing, "Worklog is closing");
        let phase = self
            .statuses
            .get(&id)
            .map(|s| s.phase)
            .unwrap_or(Phase::Stopped);
        if enabled {
            if !matches!(phase, Phase::Starting | Phase::Running | Phase::Recovering) {
                self.start_one(id, devices)?;
            }
            self.stopping = false;
        } else if !matches!(phase, Phase::Stopped | Phase::Stopping) {
            self.send_command(Command::Stop(id))?;
            self.statuses.entry(id).or_default().phase = Phase::Stopping;
        }
        self.selected[if id == SensorId::Audio { 0 } else { 1 }] = enabled;
        self.ui_changed = true;
        Ok(())
    }
    pub fn audio_modes(&self) -> (Option<bool>, Option<bool>, Option<Phase>) {
        (
            self.live.retaining_audio,
            self.live.transcribing,
            self.live.transcript_phase,
        )
    }
    pub fn audio_switching(&self) -> bool {
        self.live.switching_input || self.live.switching_output
    }
    pub fn set_devices(&mut self, devices: &AudioSettings) -> bool {
        if !self.audio_running() {
            return false;
        }
        self.send_command(Command::Configure(devices.clone()))
            .is_ok()
    }
    pub fn is_running(&self) -> bool {
        self.statuses.values().any(|s| {
            matches!(
                s.phase,
                Phase::Starting | Phase::Running | Phase::Recovering | Phase::Failed
            )
        }) && !self.stopping
    }
    pub fn audio_running(&self) -> bool {
        self.statuses.get(&SensorId::Audio).is_some_and(|s| {
            matches!(
                s.phase,
                Phase::Starting | Phase::Running | Phase::Recovering
            )
        })
    }
    pub fn is_finishing(&self) -> bool {
        self.stopping
            || (!self.is_running() && self.statuses.values().any(|s| s.phase == Phase::Stopping))
    }
    pub fn is_starting(&self) -> bool {
        self.statuses.values().any(|s| s.phase == Phase::Starting) && !self.stopping
    }
    pub fn button_state(&self) -> ButtonState {
        if self.is_finishing() {
            ButtonState::Finishing
        } else if self.is_starting() {
            ButtonState::Starting
        } else if self.live.switching_input || self.live.switching_output {
            ButtonState::Switching
        } else if self.statuses.values().any(|s| s.phase == Phase::Recovering) {
            ButtonState::Reconnecting
        } else if self.is_running() {
            ButtonState::OnAir
        } else {
            ButtonState::Idle
        }
    }
    pub fn poll(&mut self) -> Vec<Event> {
        let mut updates: Vec<_> = self.updates.try_iter().collect();
        if let Ok(mut latest) = self.latest.lock() {
            if let Some(status) = latest.status.take() {
                updates.push(Update::Status(status.0, status.1));
            }
            if let Some(live) = latest.live.take() {
                updates.push(Update::Live(live));
            }
        }
        for update in updates {
            match update {
                Update::Status(revision, states) => {
                    if revision < self.revision {
                        continue;
                    }
                    self.ui_changed |= self.statuses != states;
                    self.statuses = states;
                    if self.stopping
                        && self.statuses.values().all(|s| s.phase == Phase::Stopped)
                        && !self.statuses.is_empty()
                    {
                        self.stopping = false;
                    }
                }
                Update::Live(live) => {
                    let ready = live.phase == Phase::Running;
                    if ready && !self.ready {
                        self.cue = true;
                        self.events.push(Event::Ready);
                    }
                    self.ready = ready;
                    if live.problem != self.live.problem {
                        self.events.push(Event::AudioProblem {
                            previous: self.live.problem.clone(),
                            current: live.problem.clone(),
                        });
                    }
                    self.live = live;
                }
                Update::Event(event) => {
                    if let Event::Transcript(segment) = &event {
                        if !self.seen_finals.insert(segment.id) {
                            continue;
                        }
                    }
                    self.events.push(event);
                }
                Update::Activity(event) => self.activity.push(event),
                Update::Changed => self.changed = true,
                Update::Error(error) => self.events.push(Event::ServiceError(error)),
                Update::Closed => self.closed = true,
            }
        }
        std::mem::take(&mut self.events)
    }
    pub fn drafts(&self) -> Vec<crate::LiveUtterance> {
        self.live
            .drafts
            .iter()
            .filter(|d| !self.seen_finals.contains(&d.id))
            .map(|d| crate::LiveUtterance {
                source: d.source.clone(),
                time: d.time,
                text: if d.text.is_empty() {
                    "Listening…".into()
                } else {
                    d.text.clone()
                },
            })
            .collect()
    }
    pub fn poll_activity(&mut self) -> Vec<ActivityEntry> {
        std::mem::take(&mut self.activity)
    }
    pub fn take_state_changed(&mut self) -> bool {
        std::mem::take(&mut self.ui_changed)
    }
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
    pub fn take_on_air_cue(&mut self) -> bool {
        std::mem::take(&mut self.cue)
    }
    pub fn input_level(&self) -> f32 {
        if self.audio_running() {
            self.live.input
        } else {
            0.
        }
    }
    pub fn levels(&self) -> [f32; 5] {
        if self.audio_running() {
            self.live.levels
        } else {
            [0.; 5]
        }
    }
    pub fn audio_active(&self) -> bool {
        self.audio_running() && self.live.active
    }
    pub fn switching_source(&self, output: bool) -> bool {
        if output {
            self.live.switching_output
        } else {
            self.live.switching_input
        }
    }
    pub fn close(&mut self) {
        if !self.closing {
            self.closing = true;
            let _ = self.send_command(Command::Close);
        }
    }
    pub fn closed(&self) -> bool {
        self.closed
    }
    pub fn comment(&self, time: i64, body: String) -> Result<()> {
        self.commands.send(CommandEnvelope {
            revision: 0,
            command: Command::Comment(Durable::Comment {
                id: uuid::Uuid::new_v4().to_string(),
                time,
                body,
            }),
        })?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/support/canned_client.rs"]
mod canned;
#[cfg(test)]
pub(crate) use canned::Canned;
fn worker(
    db: &Path,
    commands: Receiver<CommandEnvelope>,
    output: &SyncSender<Update>,
    latest: Arc<Mutex<Latest>>,
    initial_cursor: i64,
    dir: Option<std::path::PathBuf>,
) -> Result<()> {
    worker_with(
        db,
        commands,
        output,
        latest,
        initial_cursor,
        dir,
        &crate::time_source::SystemTime,
        |dir| super::spawn("orchestrator", db, dir).map(|_| ()),
    )
}
fn worker_with(
    db: &Path,
    commands: Receiver<CommandEnvelope>,
    output: &SyncSender<Update>,
    latest: Arc<Mutex<Latest>>,
    initial_cursor: i64,
    dir: Option<std::path::PathBuf>,
    time: &impl TimeSource,
    launch: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    let dir = match dir {
        Some(dir) => dir,
        None => super::runtime_dir(db)?,
    };
    let endpoint = dir.join("control.sock");
    let storage = dir.join("storage.sock");
    if protocol::call::<Value>(
        &endpoint,
        "initialize",
        json!({"protocol":protocol::VERSION}),
    )
    .is_err()
    {
        launch(&dir)?;
    }
    let until = time.now() + Duration::from_secs(60);
    while protocol::call::<Value>(
        &storage,
        "initialize",
        json!({"protocol":protocol::VERSION}),
    )
    .is_err()
    {
        anyhow::ensure!(time.now() < until, "Storage startup timed out");
        time.sleep(Duration::from_millis(100));
    }
    let store = crate::Store::open_view(db)?;
    let outbox = Outbox::new(super::outbox_dir(db).join("comments"), storage.clone())?;
    let mut cursor = initial_cursor;
    let mut status_at = time.now() - Duration::from_secs(1);
    let mut previous_live = Value::Null;
    let mut revision = 0;
    loop {
        loop {
            let envelope = match commands.try_recv() {
                Ok(command) => command,
                Err(mpsc::TryRecvError::Empty) => break,
                // A closed GUI adapter must not keep respawning its host.
                // Sensors already running remain independently supervised.
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            };
            revision = revision.max(envelope.revision);
            let result = match envelope.command {
                Command::Start(sensor, audio) => protocol::call::<Value>(
                    &endpoint,
                    "sensor.start",
                    Start {
                        sensor,
                        config: serde_json::to_value(audio)?,
                    },
                ),
                Command::Stop(sensor) => {
                    protocol::call::<Value>(&endpoint, "sensor.stop", json!({"sensor":sensor}))
                }
                Command::Configure(audio) => protocol::call::<Value>(
                    &endpoint,
                    "sensor.configure",
                    Start {
                        sensor: SensorId::Audio,
                        config: serde_json::to_value(audio)?,
                    },
                ),
                Command::Comment(event) => outbox.enqueue(&event).map(|_| json!(true)),
                Command::Close => {
                    while outbox.pending() {
                        outbox.flush_one()?;
                    }
                    let _ = protocol::call::<Value>(&endpoint, "host.shutdown", json!({}));
                    output.send(Update::Closed)?;
                    return Ok(());
                }
            };
            if let Err(error) = result {
                output.send(Update::Error(error.to_string()))?;
            }
        }
        if outbox.pending() {
            let _ = outbox.flush_one();
        }
        if time.now().duration_since(status_at) >= Duration::from_millis(250) {
            status_at = time.now();
            match protocol::call::<Value>(&endpoint, "sensors.list", json!({})) {
                Ok(value) => {
                    let statuses = serde_json::from_value(value["status"].clone())?;
                    if let Ok(mut l) = latest.lock() {
                        l.status = Some((revision, statuses));
                    }
                }
                Err(_) => {
                    let _ = launch(&dir);
                }
            }
        }
        if let Ok(live) = protocol::call::<Value>(&storage, "live.snapshot", json!({})) {
            if live != previous_live {
                if let Ok(audio) = serde_json::from_value::<AudioLive>(live["audio"].clone()) {
                    if let Ok(mut l) = latest.lock() {
                        l.live = Some(audio);
                    }
                }
                previous_live = live;
            }
        }
        if let Ok(page) =
            protocol::call::<Page>(&storage, "events.subscribe", json!({"cursor":cursor}))
        {
            for change in &page.changes {
                if change.operation == "delete"
                    && change.kind == "transcript"
                    && let Some(id) = change
                        .key
                        .strip_prefix("message:")
                        .and_then(|value| value.parse::<i64>().ok())
                {
                    output.send(Update::Event(Event::TranscriptDeleted(id)))?;
                }
                if change.operation != "delete" {
                    match change.kind.as_str() {
                        "transcript" => {
                            if let Some(id) = change
                                .key
                                .strip_prefix("message:")
                                .and_then(|s| s.parse::<i64>().ok())
                            {
                                if let Ok(segment) = store.segment_for_message(id) {
                                    output.send(Update::Event(Event::Transcript(segment)))?;
                                }
                            }
                        }
                        "activity" => {
                            if let Some(id) = change.key.strip_prefix("activity:") {
                                output.send(Update::Activity(store.display_activity(id)?))?;
                            }
                        }
                        _ => {}
                    }
                }
                output.send(Update::Changed)?;
            }
            cursor = page.cursor;
        }
        time.sleep(Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn states(audio: Phase, activity: Phase) -> BTreeMap<SensorId, Status> {
        [(SensorId::Audio, audio), (SensorId::Activity, activity)]
            .into_iter()
            .map(|(id, phase)| {
                (
                    id,
                    Status {
                        phase,
                        ..Default::default()
                    },
                )
            })
            .collect()
    }
    #[test]
    fn starting_both_rejects_status_from_before_the_click() -> Result<()> {
        let (mut client, commands, updates) = Client::channels();
        client.toggle(
            &AudioSettings::default(),
            ModelChoice::ALL[0],
            Path::new("unused"),
        )?;
        assert_eq!(commands.try_iter().count(), 2);
        assert_eq!(client.button_state(), ButtonState::Starting);
        updates.send(Update::Status(0, states(Phase::Stopped, Phase::Stopped)))?;
        client.poll();
        assert_eq!(client.button_state(), ButtonState::Starting);
        assert!(!client.take_state_changed());
        updates.send(Update::Status(2, states(Phase::Running, Phase::Running)))?;
        client.poll();
        assert_eq!(client.button_state(), ButtonState::OnAir);
        assert!(client.take_state_changed());
        assert!(!client.take_state_changed());
        client.stop();
        assert_eq!(client.button_state(), ButtonState::Finishing);
        updates.send(Update::Status(2, states(Phase::Running, Phase::Running)))?;
        client.poll();
        assert_eq!(client.button_state(), ButtonState::Finishing);
        updates.send(Update::Status(4, states(Phase::Stopped, Phase::Stopped)))?;
        client.poll();
        assert_eq!(client.button_state(), ButtonState::Idle);
        Ok(())
    }
    #[test]
    fn either_active_sensor_keeps_stop_available() -> Result<()> {
        let (mut client, _commands, updates) = Client::channels();
        for (audio, activity) in [
            (Phase::Running, Phase::Running),
            (Phase::Stopped, Phase::Running),
            (Phase::Running, Phase::Stopped),
        ] {
            updates.send(Update::Status(0, states(audio, activity)))?;
            client.poll();
            assert_eq!(client.button_state(), ButtonState::OnAir);
        }
        client.select(SensorId::Audio, false, &AudioSettings::default())?;
        updates.send(Update::Status(1, states(Phase::Stopped, Phase::Running)))?;
        client.poll();
        assert_eq!(client.button_state(), ButtonState::OnAir);
        updates.send(Update::Status(1, states(Phase::Stopped, Phase::Recovering)))?;
        client.poll();
        assert_eq!(client.button_state(), ButtonState::Reconnecting);
        Ok(())
    }
    #[test]
    fn final_replaces_live_draft_and_duplicates_do_not_reappear() -> Result<()> {
        let (mut client, _commands, updates) = Client::channels();
        let id = uuid::Uuid::new_v4();
        let now = chrono::Utc::now();
        updates.send(Update::Live(AudioLive {
            phase: Phase::Running,
            active: true,
            drafts: vec![protocol::Draft {
                id,
                source: "microphone".into(),
                time: now.timestamp_millis(),
                text: String::new(),
            }],
            ..Default::default()
        }))?;
        client.poll();
        assert_eq!(client.drafts()[0].text, "Listening…");
        assert!(client.take_on_air_cue());
        assert!(!client.take_on_air_cue());
        let segment = crate::model::Segment {
            id,
            source: "microphone".into(),
            start: now,
            end: now,
            text: "Completed speech".into(),
        };
        updates.send(Update::Event(Event::Transcript(segment.clone())))?;
        assert_eq!(client.poll().len(), 1);
        assert!(client.drafts().is_empty());
        updates.send(Update::Event(Event::Transcript(segment)))?;
        assert!(client.poll().is_empty());
        Ok(())
    }
}
