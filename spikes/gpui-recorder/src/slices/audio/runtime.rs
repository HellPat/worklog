//! Audio's standalone process implementation; no GUI or database dependency.
#[cfg(test)]
#[path = "../../../tests/unit/audio_runtime.rs"]
mod contracts;
use crate::{
    audio_settings::AudioSettings,
    host::{
        protocol::{AudioLive, Draft, Durable, Phase, Status},
        sensor::Sensor,
    },
    local_audio::AudioEvent,
    recording::{ButtonState, Recording},
};
use anyhow::Result;
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ProblemKind {
    Capture,
    Device,
    Transcription,
}
pub struct Runtime {
    audio: Recording,
    config: AudioSettings,
    drafts: Vec<Draft>,
    last_voice: BTreeMap<String, Instant>,
    problems: BTreeMap<(String, ProblemKind), String>,
    stopping: bool,
    fixture: bool,
    simulated: bool,
    live: AudioLive,
    fixture_live: Option<AudioLive>,
}
impl Runtime {
    pub fn new(config: &serde_json::Value, db: &Path) -> Result<Self> {
        let config: AudioSettings = serde_json::from_value(config.clone())?;
        let simulated = std::env::var_os("WORKLOG_SENSOR_TEST").is_some();
        let mut audio = Recording::default();
        if !simulated {
            audio.toggle(&config, config.model, &db.with_file_name("audio"))?;
        }
        Ok(Self {
            audio,
            config,
            drafts: vec![],
            last_voice: BTreeMap::new(),
            problems: BTreeMap::new(),
            stopping: false,
            fixture: std::env::var_os("WORKLOG_AUDIO_FIXTURE").is_some(),
            simulated,
            live: AudioLive::default(),
            fixture_live: None,
        })
    }
    fn problem(&self) -> Option<String> {
        (!self.problems.is_empty()).then(|| {
            self.problems
                .values()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        })
    }
}
impl Sensor for Runtime {
    fn poll(&mut self) -> Result<Vec<Durable>> {
        if let Some(live) = &self.fixture_live {
            self.live = live.clone();
            if self.stopping {
                self.live.phase = Phase::Stopping;
            }
            return Ok(vec![]);
        }
        let mut durable = vec![];
        for event in self.audio.poll() {
            match event {
                AudioEvent::Partial {
                    source,
                    start,
                    delta,
                } => {
                    if let Some(d) = self.drafts.iter_mut().find(|d| d.source == source) {
                        d.text.push_str(&delta);
                    } else {
                        self.drafts.push(Draft {
                            id: uuid::Uuid::new_v4(),
                            source,
                            time: start.timestamp_millis(),
                            text: delta,
                        });
                    }
                }
                AudioEvent::Transcript(mut segment) => {
                    if let Some(i) = self.drafts.iter().position(|d| d.source == segment.source) {
                        segment.id = self.drafts.remove(i).id;
                    }
                    durable.push(Durable::Utterance(segment));
                }
                AudioEvent::TranscriptionUnavailable(error) => {
                    self.problems
                        .insert(("transcription".into(), ProblemKind::Transcription), error);
                }
                AudioEvent::Error(error) => {
                    let source = ["microphone", "system audio"]
                        .into_iter()
                        .find(|source| error.starts_with(&format!("{source}:")))
                        .unwrap_or("recording");
                    self.problems.remove(&(source.into(), ProblemKind::Device));
                    self.problems
                        .insert((source.into(), ProblemKind::Capture), error);
                }
                AudioEvent::Recovering {
                    source, message, ..
                } => {
                    self.problems.insert(
                        (source.clone(), ProblemKind::Device),
                        format!("{source}: {message}"),
                    );
                }
                AudioEvent::TranscriptionConnection { source, recovering } => {
                    if recovering {
                        self.problems.insert(
                            (source.clone(), ProblemKind::Transcription),
                            format!("{source}: transcription reconnecting"),
                        );
                    } else {
                        self.problems.remove(&(source, ProblemKind::Transcription));
                    }
                }
                AudioEvent::DeviceReady { source, .. } => {
                    if !self.audio.switching_source(source == "system audio") {
                        self.problems.remove(&(source.clone(), ProblemKind::Device));
                        self.problems.remove(&(source, ProblemKind::Capture));
                    }
                }
                _ => {}
            }
        }
        // The GUI derives its cue from the live phase. Acknowledge readiness in
        // the recorder too, so later source failures are not startup failures.
        let _ = self.audio.take_on_air_cue();
        let (input, output) = self.audio.source_levels();
        for (source, level) in [("microphone", input), ("system audio", output)] {
            if level >= 0.006
                && !self.stopping
                && self.config.transcribe
                && self.audio.transcript_phase() == Phase::Running
            {
                self.last_voice.insert(source.into(), Instant::now());
                if !self.drafts.iter().any(|d| d.source == source) {
                    self.drafts.push(Draft {
                        id: uuid::Uuid::new_v4(),
                        source: source.into(),
                        time: chrono::Utc::now().timestamp_millis(),
                        text: String::new(),
                    });
                }
            }
        }
        self.drafts.retain(|d| {
            !d.text.is_empty()
                || self
                    .last_voice
                    .get(&d.source)
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        });
        if !self.config.transcribe {
            self.drafts.clear();
        }
        let phase = if self.stopping {
            Phase::Stopping
        } else if self.simulated {
            Phase::Running
        } else {
            match self.audio.button_state() {
                ButtonState::Idle => Phase::Stopped,
                ButtonState::Starting => Phase::Starting,
                ButtonState::Reconnecting => Phase::Recovering,
                ButtonState::Finishing => Phase::Stopping,
                _ => Phase::Running,
            }
        };
        self.live = AudioLive {
            retaining_audio: Some(self.config.retain_audio),
            transcribing: Some(self.config.transcribe),
            transcript_phase: Some(if self.simulated {
                if self.config.transcribe {
                    Phase::Running
                } else {
                    Phase::Stopped
                }
            } else {
                self.audio.transcript_phase()
            }),
            phase,
            levels: self.audio.levels(),
            input: self.audio.input_level(),
            active: self.audio.audio_active(),
            drafts: self.drafts.clone(),
            problem: self.problem(),
            switching_input: self.audio.switching_source(false),
            switching_output: self.audio.switching_source(true),
        };
        if !self.stopping
            && !self.fixture
            && !self.simulated
            && !self.audio.is_running()
            && !self.audio.is_finishing()
            && durable.is_empty()
        {
            anyhow::bail!(
                "Audio sensor stopped: {}",
                self.problem().as_deref().unwrap_or("capture ended")
            );
        }
        Ok(durable)
    }
    fn stop(&mut self) {
        self.stopping = true;
        self.audio.stop();
    }
    fn configure(&mut self, config: serde_json::Value) -> Result<()> {
        // Fixture publishers must go through the sensor instead of racing its
        // live-state writer. Native capture never accepts this test input.
        if self.simulated
            && let Some(live) = config.get("fixture_live")
        {
            self.fixture_live = Some(serde_json::from_value(live.clone())?);
            return Ok(());
        }
        let config: AudioSettings = serde_json::from_value(config)?;
        self.audio.set_devices(&config);
        self.config = config;
        if !self.config.transcribe {
            self.drafts.clear();
            self.last_voice.clear();
        }
        self.problems
            .remove(&("transcription".into(), ProblemKind::Transcription));
        Ok(())
    }
    fn finished(&self) -> bool {
        !self.audio.is_running() && !self.audio.is_finishing()
    }
    fn live(&self) -> serde_json::Value {
        serde_json::to_value(&self.live).unwrap_or_default()
    }
    fn status(&self) -> Status {
        Status {
            phase: self.live.phase,
            error: self.problem(),
            pid: Some(std::process::id()),
            ..Default::default()
        }
    }
}
