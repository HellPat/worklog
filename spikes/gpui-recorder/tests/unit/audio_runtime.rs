use super::*;
use crate::host::protocol::Durable;
use std::sync::{Arc, mpsc};

fn runtime() -> (
    Runtime,
    mpsc::Sender<AudioEvent>,
    Arc<crate::local_audio::Levels>,
) {
    let (session, tx, levels) = super::super::sensor::lifecycle_contracts::session();
    (
        Runtime {
            audio: Recording::Running(session),
            config: AudioSettings::default(),
            drafts: vec![],
            last_voice: BTreeMap::new(),
            problems: BTreeMap::new(),
            stopping: false,
            fixture: false,
            simulated: false,
            live: AudioLive::default(),
            fixture_live: None,
        },
        tx,
        levels,
    )
}

fn ready(runtime: &mut Runtime, tx: &mpsc::Sender<AudioEvent>) -> Result<()> {
    for source in ["microphone", "system audio"] {
        tx.send(AudioEvent::SourceReady {
            source: source.into(),
        })?;
    }
    runtime.poll()?;
    assert_eq!(runtime.status().phase, Phase::Running);
    Ok(())
}

#[test]
fn a_failure_after_on_air_keeps_the_other_source_alive() -> Result<()> {
    for source in ["microphone", "system audio"] {
        let (mut r, tx, _) = runtime();
        ready(&mut r, &tx)?;
        tx.send(AudioEvent::Error(format!("{source}: Device disconnected")))?;
        r.poll()?;
        assert_eq!(
            r.status().phase,
            Phase::Running,
            "Losing {source} stopped the other ready source"
        );
        assert!(r.audio.is_running());
        assert!(
            r.status()
                .error
                .as_deref()
                .is_some_and(|e| e.contains(source))
        );
    }
    Ok(())
}

#[test]
fn recovering_one_source_does_not_clear_the_other_sources_problem() -> Result<()> {
    let (mut r, tx, _) = runtime();
    ready(&mut r, &tx)?;
    tx.send(AudioEvent::Recovering {
        source: "system audio".into(),
        generation: 2,
        message: "Output disconnected".into(),
    })?;
    r.poll()?;
    tx.send(AudioEvent::TranscriptionConnection {
        source: "microphone".into(),
        recovering: true,
    })?;
    r.poll()?;
    tx.send(AudioEvent::TranscriptionConnection {
        source: "microphone".into(),
        recovering: false,
    })?;
    r.poll()?;
    assert!(
        r.status()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Output disconnected")),
        "Microphone recovery hid an unresolved output error"
    );
    tx.send(AudioEvent::DeviceReady {
        source: "system audio".into(),
        generation: 1,
    })?;
    r.poll()?;
    assert!(
        r.status().error.is_some(),
        "A stale device reply cleared the current problem"
    );
    tx.send(AudioEvent::DeviceReady {
        source: "system audio".into(),
        generation: 2,
    })?;
    r.poll()?;
    assert!(r.status().error.is_none());
    Ok(())
}

#[test]
fn device_and_transcription_recovery_are_independent_even_on_the_same_source() -> Result<()> {
    let (mut r, tx, _) = runtime();
    ready(&mut r, &tx)?;
    tx.send(AudioEvent::Recovering {
        source: "microphone".into(),
        generation: 1,
        message: "Device reconnecting".into(),
    })?;
    tx.send(AudioEvent::TranscriptionConnection {
        source: "microphone".into(),
        recovering: true,
    })?;
    r.poll()?;
    tx.send(AudioEvent::DeviceReady {
        source: "microphone".into(),
        generation: 1,
    })?;
    r.poll()?;
    assert!(
        r.status()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("transcription reconnecting"))
    );
    tx.send(AudioEvent::TranscriptionConnection {
        source: "microphone".into(),
        recovering: false,
    })?;
    r.poll()?;
    assert!(r.status().error.is_none());
    Ok(())
}

#[test]
fn voice_placeholders_become_live_words_and_final_ids_without_persisting_drafts() -> Result<()> {
    let (mut r, tx, levels) = runtime();
    ready(&mut r, &tx)?;
    levels.update(false, &[0.1; 64]);
    levels.update(true, &[0.2; 64]);
    assert!(r.poll()?.is_empty());
    assert_eq!(r.drafts.len(), 2);
    let id = r
        .drafts
        .iter()
        .find(|d| d.source == "microphone")
        .unwrap()
        .id;
    let start = chrono::Utc::now();
    for delta in ["A complete ", "sentence"] {
        tx.send(AudioEvent::Partial {
            source: "microphone".into(),
            start,
            delta: delta.into(),
        })?;
    }
    assert!(r.poll()?.is_empty());
    assert_eq!(
        r.drafts
            .iter()
            .find(|d| d.source == "microphone")
            .unwrap()
            .text,
        "A complete sentence"
    );
    levels.update(false, &[0.; 64]);
    levels.update(true, &[0.; 64]);
    r.last_voice
        .values_mut()
        .for_each(|time| *time = Instant::now() - Duration::from_secs(3));
    r.poll()?;
    assert_eq!(r.drafts.len(), 1, "Silent placeholders did not expire");
    tx.send(AudioEvent::Transcript(crate::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start,
        end: start + chrono::Duration::seconds(2),
        text: "A complete sentence".into(),
    }))?;
    let final_events = r.poll()?;
    assert!(
        matches!(final_events.as_slice(), [Durable::Utterance(s)] if s.id == id && s.text == "A complete sentence")
    );
    assert!(r.drafts.is_empty());
    r.stop();
    assert_eq!(r.poll()?.len(), 0);
    assert_eq!(r.status().phase, Phase::Stopping);
    Ok(())
}

#[test]
fn speech_without_a_voice_cue_preserves_identity_and_unclassified_failures() -> Result<()> {
    let (mut r, tx, _) = runtime();
    assert!(r.poll()?.is_empty());
    assert_eq!(r.status().phase, Phase::Starting);
    ready(&mut r, &tx)?;
    let start = chrono::Utc::now();
    tx.send(AudioEvent::Partial {
        source: "system audio".into(),
        start,
        delta: "Remote words".into(),
    })?;
    r.poll()?;
    assert_eq!(r.drafts.len(), 1);
    assert_eq!(r.drafts[0].time, start.timestamp_millis());
    assert_eq!(r.drafts[0].source, "system audio");
    assert_eq!(r.drafts[0].text, "Remote words");
    let standalone = crate::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start,
        end: start + chrono::Duration::seconds(1),
        text: "Already final".into(),
    };
    tx.send(AudioEvent::Transcript(standalone.clone()))?;
    assert!(matches!(r.poll()?.as_slice(), [Durable::Utterance(s)] if s.id == standalone.id));
    assert_eq!(
        r.drafts.len(),
        1,
        "An unrelated final removed the other speaker's draft"
    );
    tx.send(AudioEvent::TranscriptionConnection {
        source: "microphone".into(),
        recovering: true,
    })?;
    r.poll()?;
    assert_eq!(r.status().phase, Phase::Recovering);
    tx.send(AudioEvent::Error("Worker channel closed".into()))?;
    r.poll()?;
    assert!(
        r.problem()
            .is_some_and(|p| p.contains("Worker channel closed"))
    );
    assert!(
        r.problems
            .contains_key(&("recording".into(), ProblemKind::Capture))
    );
    assert!(r.status().pid.is_some());
    Ok(())
}

#[test]
fn runtime_configuration_rejects_invalid_values_and_stopping_keeps_fixture_payloads_consistent()
-> Result<()> {
    let (mut r, _, _) = runtime();
    assert!(Runtime::new(&serde_json::json!("bad config"), Path::new("unused")).is_err());
    assert!(
        r.configure(serde_json::json!({"model":"Not an engine"}))
            .is_err()
    );
    r.configure(serde_json::json!({"input":"Next microphone","output":"Next output"}))?;
    r.simulated = true;
    assert!(
        r.configure(serde_json::json!({"fixture_live":{"phase":"invalid"}}))
            .is_err()
    );
    let live = AudioLive {
        phase: Phase::Running,
        drafts: vec![Draft {
            id: uuid::Uuid::new_v4(),
            source: "microphone".into(),
            time: 123,
            text: "In flight".into(),
        }],
        ..Default::default()
    };
    r.configure(serde_json::json!({"fixture_live":live}))?;
    assert!(r.poll()?.is_empty());
    assert_eq!(r.live()["drafts"][0]["text"], "In flight");
    assert_eq!(r.status().phase, Phase::Running);
    r.stop();
    r.poll()?;
    assert_eq!(r.status().phase, Phase::Stopping);
    let until = Instant::now() + Duration::from_secs(2);
    while !r.finished() {
        r.audio.poll();
        anyhow::ensure!(Instant::now() < until, "Canned recorder did not stop");
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[test]
fn unexpected_capture_end_is_a_sensor_error_but_fixture_end_and_requested_stop_are_not()
-> Result<()> {
    let (mut r, _, _) = runtime();
    r.audio = Recording::default();
    assert!(r.finished());
    assert!(r.poll().unwrap_err().to_string().contains("capture ended"));
    assert_eq!(r.live.phase, Phase::Stopped);
    r.fixture = true;
    assert!(r.poll()?.is_empty());
    r.fixture = false;
    r.simulated = true;
    assert!(r.poll()?.is_empty());
    assert_eq!(r.status().phase, Phase::Running);
    r.simulated = false;
    r.stop();
    assert!(r.poll()?.is_empty());
    assert_eq!(r.status().phase, Phase::Stopping);
    Ok(())
}
