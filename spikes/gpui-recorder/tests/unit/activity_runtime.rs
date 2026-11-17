use super::super::ActivityPayload;
use super::*;
use std::sync::mpsc;

#[test]
fn activity_runtime_filters_own_events_without_losing_browser_context_or_permission_state()
-> Result<()> {
    let directory = tempfile::tempdir()?;
    let settings = directory.path().join("activity.json");
    OwnActivity::Off.save(&settings)?;
    let (tx, events) = mpsc::channel();
    let mut capture = Capture::default();
    capture.events = Some(events);
    let mut runtime = Runtime {
        capture,
        settings,
        stopping: false,
        simulated: false,
        problem: None,
        authorized: None,
    };
    assert_eq!(runtime.status().phase, Phase::Starting);
    tx.send(CaptureMessage::Status(true))?;
    tx.send(CaptureMessage::Activity(ActivityPayload {
        event_id: "own".into(),
        application: "Worklog".into(),
        bundle_id: "com.hellpat.worklog".into(),
        ..Default::default()
    }))?;
    let browser = ActivityPayload {
        event_id: "browser".into(),
        application: "Chrome".into(),
        url: Some("https://example.test/page".into()),
        metadata: serde_json::json!({"raw":{"children":[1,2,3]}}),
        ..Default::default()
    };
    tx.send(CaptureMessage::Activity(browser.clone()))?;
    let events = runtime.poll()?;
    assert!(matches!(events.as_slice(), [Durable::Activity(event)] if event == &browser));
    assert_eq!(runtime.status().phase, Phase::Running);
    assert!(runtime.status().error.is_none());
    tx.send(CaptureMessage::Status(false))?;
    assert!(
        runtime
            .poll()
            .unwrap_err()
            .to_string()
            .contains("Accessibility permission")
    );
    assert_eq!(runtime.status().phase, Phase::Failed);
    tx.send(CaptureMessage::Error("Collector disconnected".into()))?;
    assert!(
        runtime
            .poll()
            .unwrap_err()
            .to_string()
            .contains("Collector disconnected")
    );
    runtime.configure(serde_json::json!({}))?;
    runtime.stop();
    assert!(runtime.poll()?.is_empty());
    assert_eq!(runtime.status().phase, Phase::Stopping);
    assert!(runtime.finished());
    assert_eq!(runtime.live()["phase"], "stopping");
    Ok(())
}
