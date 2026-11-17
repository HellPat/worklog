use anyhow::{Context, Result, ensure};
use cucumber::{World, given, then, when};
use team_up_gpui_spike::{
    context::{Manager, Request},
    gui::testing::Fixture,
    host::protocol::{Phase, SensorId},
};
#[derive(Debug, Default, World)]
struct Gui {
    app: Option<Fixture>,
    selection: String,
    capture_mask: u8,
    remembered_sensor: Option<(SensorId, u32)>,
    id: Option<String>,
    session_ref: Option<String>,
    speech: Option<team_up_gpui_spike::model::Segment>,
}
impl Gui {
    fn app(&mut self) -> Result<&mut Fixture> {
        self.app.as_mut().context("No Worklog window")
    }
}
#[when("a short reply interrupts a longer utterance")]
fn overlapping_speech(w: &mut Gui) -> Result<()> {
    w.app()?.publish_interruption()
}
#[then("the reply sits beside the longer speech with two speaker timing marks")]
fn overlap_visible(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| app.interruption_is_visible())
}
#[given("the next system effect fails")]
#[when("the next system effect fails")]
fn fail_effect(w: &mut Gui) -> Result<()> {
    w.app()?.fail_next_effect();
    Ok(())
}
#[when(regex = r"^I activate permission action ([0-2])$")]
fn permission_action(w: &mut Gui, index: usize) -> Result<()> {
    w.app()?.scroll_to_control(("permission-action", index))?;
    w.app()?.click(("permission-action", index))
}
#[when(regex = r"^I open privacy settings for feature ([0-2])$")]
fn privacy_action(w: &mut Gui, index: usize) -> Result<()> {
    w.app()?.scroll_to_control(("permission-settings", index))?;
    w.app()?.click(("permission-settings", index))
}
#[then(regex = r"^the configured system receives (.+)$")]
fn received_effect(w: &mut Gui, effect: String) -> Result<()> {
    ensure!(
        w.app()?.effect_calls().contains(&effect),
        "Missing system effect {effect}"
    );
    Ok(())
}
#[then("the system failure is reported")]
fn effect_failed(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.effect_error().as_deref() == Some("Canned system failure"),
        "System error was not propagated"
    );
    Ok(())
}
#[then("the system failure is cleared")]
fn effect_recovered(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.effect_error().is_none(),
        "Old system error remains"
    );
    Ok(())
}
#[then("the system audio check is verified")]
fn audio_verified(w: &mut Gui) -> Result<()> {
    w.app()?
        .wait(|app| Ok(app.system_check() == team_up_gpui_spike::setup::AudioCheck::Verified))
}
#[when(regex = r"^the system audio probe will return (failure|silence)$")]
fn probe_result(w: &mut Gui, result: String) -> Result<()> {
    if result == "failure" {
        w.app()?.fail_next_effect();
    } else {
        w.app()?.silent_audio_probe();
    }
    Ok(())
}
#[then("the system audio check offers retry")]
fn probe_retry(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(matches!(
            app.system_check(),
            team_up_gpui_spike::setup::AudioCheck::Failed(_)
                | team_up_gpui_spike::setup::AudioCheck::NoAudio
        ))
    })?;
    ensure!(
        w.app()?.label(("permission-action", 1usize))?.as_deref() == Some("Retry check"),
        "Probe failure has no retry action"
    );
    Ok(())
}
#[when(regex = r"^I test the (input|output) device$")]
fn test_device(w: &mut Gui, source: String) -> Result<()> {
    let id = format!("test-{source}");
    w.app()?.scroll_to_control(id.clone())?;
    w.app()?.click(id)
}
#[then("the device test finishes successfully")]
fn device_success(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(matches!(
            app.device_check(),
            team_up_gpui_spike::device_test::State::Finished(_)
        ))
    })
}
#[then("the device test fails and can be retried")]
fn device_failure(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| Ok(matches!(app.device_check(), team_up_gpui_spike::device_test::State::Failed(ref e) if e == "Canned system failure")))?;
    ensure!(
        !w.app()?.disabled("test-input")?,
        "Device test remained disabled"
    );
    Ok(())
}
#[when("I toggle launch at login")]
fn toggle_login(w: &mut Gui) -> Result<()> {
    w.app()?.scroll_to_control("launch-at-login")?;
    w.app()?.click("launch-at-login")
}
#[when("macOS requires login item approval")]
fn approval_required(w: &mut Gui) -> Result<()> {
    w.app()?.require_login_approval()
}
#[when("I open login item settings")]
fn login_settings(w: &mut Gui) -> Result<()> {
    w.app()?.scroll_to_control("approve-login-item")?;
    w.app()?.click("approve-login-item")
}
#[then("the close dialog has a blurred snapshot")]
fn backdrop(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.has_modal_snapshot() && w.app()?.effect_calls().contains(&"snapshot".into()),
        "Snapshot dependency was not used for the close backdrop"
    );
    ensure!(
        w.app()?.visible("confirm-close")?,
        "Close dialog not rendered"
    );
    Ok(())
}
#[given("an idle Worklog window")]
fn window(w: &mut Gui) -> Result<()> {
    w.app = Some(Fixture::new()?);
    w.selection = "both".into();
    Ok(())
}
#[when(regex = r"^I start (both|audio|activity) capture$")]
fn configure_capture(w: &mut Gui, selection: String) -> Result<()> {
    w.selection = selection;
    start(w)
}
#[when("I click Start")]
fn start(w: &mut Gui) -> Result<()> {
    let selection = w.selection.clone();
    let app = w.app()?;
    if selection == "both" {
        if !matches!(
            app.phase(SensorId::Audio),
            Some(Phase::Running | Phase::Starting | Phase::Recovering)
        ) && !matches!(
            app.phase(SensorId::Activity),
            Some(Phase::Running | Phase::Starting | Phase::Recovering)
        ) {
            return app.click("record-control");
        }
        for (sensor, id) in [
            (SensorId::Audio, "sensor-audio"),
            (SensorId::Activity, "sensor-activity"),
        ] {
            if !matches!(
                app.phase(sensor),
                Some(Phase::Running | Phase::Starting | Phase::Recovering)
            ) {
                app.click(id)?;
            }
        }
        if app.label("capture-state-transcript")?.as_deref() == Some("Transcript: Off") {
            app.click("sensor-transcript")?;
        }
        Ok(())
    } else if selection == "audio" {
        app.click("sensor-audio")?;
        app.click("sensor-transcript")
    } else {
        app.click("sensor-activity")
    }
}
#[then("the requested sensors show Starting")]
fn starting(w: &mut Gui) -> Result<()> {
    let state_id = if w.selection == "activity" {
        "capture-state-activity"
    } else {
        "capture-state-audio"
    };
    ensure!(
        w.app()?
            .label(state_id)?
            .is_some_and(|s| s.ends_with("Starting…")),
        "Capture did not show its initialization state"
    );
    Ok(())
}
#[then("the selected sensors are running")]
#[when("the selected sensors are running")]
fn active(w: &mut Gui) -> Result<()> {
    let selection = w.selection.clone();
    w.app()?.wait(|app| {
        let audio = app.phase(SensorId::Audio) == Some(Phase::Running);
        let activity = app.phase(SensorId::Activity) == Some(Phase::Running);
        Ok(!app.disabled("record-control")?
            && audio == (selection != "activity")
            && activity == (selection != "audio"))
    })
}
#[when("I click Stop")]
fn stop(w: &mut Gui) -> Result<()> {
    w.app()?.click("record-control")
}
#[then("all sensors are Off")]
fn stopped(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.phase(SensorId::Audio) == Some(Phase::Stopped)
            && app.phase(SensorId::Activity) == Some(Phase::Stopped)
            && !app.disabled("record-control")?
            && app
                .label("record-control")?
                .as_deref()
                .is_some_and(|label| label.starts_with("Start ")))
    })
}
#[when("I stop Audio")]
fn disable_audio(w: &mut Gui) -> Result<()> {
    w.app()?.click("sensor-audio")?;
    if w.app()?.label("capture-state-transcript")?.as_deref() != Some("Transcript: Off") {
        w.app()?.click("sensor-transcript")?;
    }
    Ok(())
}
#[then("Activity stays running while Audio is Off")]
fn independent(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.phase(SensorId::Audio) == Some(Phase::Stopped)
            && app.phase(SensorId::Activity) == Some(Phase::Running)
            && !app.disabled("record-control")?)
    })
}
#[when("I hide the sidebar")]
fn hide(w: &mut Gui) -> Result<()> {
    w.app()?.click("collapse-sidebar")
}
#[when("I show the sidebar")]
fn show(w: &mut Gui) -> Result<()> {
    w.app()?.click("expand-sidebar")
}
#[then("the sidebar is collapsed")]
fn collapsed(w: &mut Gui) -> Result<()> {
    ensure!(w.app()?.sidebar_collapsed(), "Sidebar still expanded");
    Ok(())
}
#[then("the sidebar is expanded")]
fn expanded(w: &mut Gui) -> Result<()> {
    ensure!(!w.app()?.sidebar_collapsed(), "Sidebar still collapsed");
    Ok(())
}
#[when("I open Settings")]
fn settings(w: &mut Gui) -> Result<()> {
    w.app()?.click("settings")
}
#[then("the capture control and sidebar are absent")]
fn utility(w: &mut Gui) -> Result<()> {
    let app = w.app()?;
    ensure!(
        !app.visible("record-control")?
            && !app.visible("sensor-audio")?
            && !app.visible("collapse-sidebar")?,
        "Settings contains timeline controls"
    );
    Ok(())
}
#[then("there is a Back button")]
fn back(w: &mut Gui) -> Result<()> {
    ensure!(w.app()?.has_label("Back")?, "Missing settings Back button");
    Ok(())
}
#[given("a context session")]
fn access(w: &mut Gui) -> Result<()> {
    w.app()?.create_context()?;
    let app = w.app()?;
    let id = app.context_id()?;
    w.session_ref = Some(id.clone());
    w.id = Some(id);
    Ok(())
}
#[then("the context card has Copy, Pause, Finish, and Delete controls")]
fn card(w: &mut Gui) -> Result<()> {
    let app = w.app()?;
    for label in [
        "Copy context prompt",
        "Pause context session",
        "Finish context session",
        "Delete context session",
    ] {
        ensure!(app.has_label(label)?, "Access card missing {label}");
    }
    Ok(())
}
#[when("I delete the context session")]
fn revoke(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Delete context session")
}
#[then("the card is removed and the session cannot read the timeline")]
fn revoked(w: &mut Gui) -> Result<()> {
    let id = w.id.clone().context("No access ID")?;
    let token = w.session_ref.clone().context("No session reference")?;
    let app = w.app()?;
    ensure!(
        !app.visible(format!("context-{id}"))?,
        "Deleted card is visible"
    );
    ensure!(
        app.context_manager()?
            .read(
                &token,
                &Request::default(),
                chrono::Utc::now().timestamp_millis()
            )
            .is_err(),
        "Deleted session still works"
    );
    Ok(())
}
#[when("I pause the context session")]
fn pause(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Pause context session")
}
#[then("the context card offers Resume")]
fn paused(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.has_label("Resume context session")?,
        "Resume not available"
    );
    Ok(())
}
#[when("I resume the context session")]
fn resume(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Resume context session")
}
#[then("another context interval begins")]
fn resumed(w: &mut Gui) -> Result<()> {
    let id = w.id.clone().context("No ID")?;
    let s = w.app()?.context_manager()?.get(&id)?;
    ensure!(
        s.intervals.len() == 2 && s.intervals[0].1.is_some() && s.intervals[1].1.is_none(),
        "Pause was not excluded"
    );
    Ok(())
}
#[then("deletion remains after reopening storage")]
fn permanent(w: &mut Gui) -> Result<()> {
    let id = w.id.clone().context("No ID")?;
    let m: Manager = w.app()?.context_manager()?;
    ensure!(
        m.restart(&id, chrono::Utc::now().timestamp_millis())
            .is_err(),
        "Revocation can be undone"
    );
    Ok(())
}
fn main() -> Result<()> {
    if team_up_gpui_spike::host::dispatch()? {
        return Ok(());
    }
    tokio::runtime::Runtime::new()?.block_on(
        Gui::cucumber()
            .max_concurrent_scenarios(1)
            .after(|_, _, _, _, world| {
                Box::pin(async move {
                    if let Some(world) = world {
                        // run_and_exit retains scenario worlds until process::exit.
                        // Explicitly stop each fixture host before that happens.
                        drop(world.app.take());
                    }
                })
            })
            .fail_on_skipped()
            .run_and_exit(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts/gui.feature"),
            ),
    );
    Ok(())
}

#[given("a historical note is stored")]
#[when("a historical note is stored")]
fn historical_note(w: &mut Gui) -> Result<()> {
    w.app()?.seed_historical_note("Remember the decision")
}
#[then("comment creation is unavailable")]
fn no_comment_controls(w: &mut Gui) -> Result<()> {
    ensure!(
        !w.app()?.has_label("Comment or take a note")? && !w.app()?.visible("send-note")?,
        "Comment form is still visible"
    );
    w.app()?.open_timeline_actions()?;
    ensure!(
        !w.app()?.visible("comment-at-time")? && w.app()?.visible("range-at-time")?,
        "Timeline comment action is still visible"
    );
    Ok(())
}
#[then("the note appears on the timeline and in storage")]
fn persisted_note(w: &mut Gui) -> Result<()> {
    w.app()?
        .wait(|app| Ok(app.comment_count()? == 1 && app.comment_visible()?))
}
#[then("no timeline note is stored")]
fn no_note(w: &mut Gui) -> Result<()> {
    ensure!(w.app()?.comment_count()? == 0, "Empty note persisted");
    Ok(())
}
#[then("capture is Off")]
fn idle(w: &mut Gui) -> Result<()> {
    ensure!(
        !w.app()?.disabled("record-control")?
            && w.app()?
                .label("record-control")?
                .as_deref()
                .is_some_and(|label| label.starts_with("Start ")),
        "Idle capture state lost"
    );
    Ok(())
}
#[when("I disable transcript access")]
fn transcript_scope(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Include Transcript")
}
#[when("I enable activity access")]
fn activity_scope(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Include Activity")
}
#[then("the session has no transcript data")]
fn no_transcript_scope(w: &mut Gui) -> Result<()> {
    let id = w.id.clone().context("No access ID")?;
    ensure!(
        !w.app()?.context_manager()?.get(&id)?.transcript,
        "Transcript still allowed"
    );
    let token = w.session_ref.clone().context("No session reference")?;
    ensure!(
        w.app()?
            .context_manager()?
            .read(
                &token,
                &Request::default(),
                chrono::Utc::now().timestamp_millis()
            )
            .is_err(),
        "All-disabled session still readable"
    );
    Ok(())
}
#[then("the same session can read activity")]
fn activity_allowed(w: &mut Gui) -> Result<()> {
    let token = w.session_ref.clone().context("No session reference")?;
    let batch = w.app()?.context_manager()?.read(
        &token,
        &Request::default(),
        chrono::Utc::now().timestamp_millis(),
    )?;
    ensure!(
        batch["events"].as_array().is_some_and(Vec::is_empty),
        "Unexpected fixture events"
    );
    Ok(())
}
#[when("I copy the context prompt")]
fn copy_access(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Copy context prompt")
}
#[then("the clipboard contains scoped instructions and the session ID")]
fn clipboard(w: &mut Gui) -> Result<()> {
    let text = w.app()?.clipboard().context("Clipboard empty")?;
    ensure!(
        text.contains(w.session_ref.as_deref().context("No session reference")?)
            && text.contains("timeline --limit 50"),
        "Incomplete copied prompt"
    );
    Ok(())
}
#[when("I request to close Worklog")]
fn close(w: &mut Gui) -> Result<()> {
    w.app()?.click("close-worklog")
}
#[then("a stop and close confirmation appears")]
fn confirmation(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.visible("confirm-close")?,
        "Close confirmation missing"
    );
    ensure!(
        w.app()?.shutdown_state() == team_up_gpui_spike::shutdown::State::Confirming,
        "Close bypassed confirmation"
    );
    Ok(())
}
#[when("I keep Worklog open")]
fn cancel_close(w: &mut Gui) -> Result<()> {
    w.app()?.click("cancel-close")
}
#[when("I click Back")]
fn back_to_timeline(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Back")
}

#[when("the audio sensor detects voice")]
fn voice(w: &mut Gui) -> Result<()> {
    let now = chrono::Utc::now();
    let segment = team_up_gpui_spike::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start: now,
        end: now + chrono::Duration::seconds(4),
        text: "A completed sentence".into(),
    };
    w.app()?
        .live(team_up_gpui_spike::host::protocol::AudioLive {
            phase: Phase::Running,
            active: true,
            input: 0.1,
            levels: [0.4; 5],
            drafts: vec![team_up_gpui_spike::host::protocol::Draft {
                id: segment.id,
                source: segment.source.clone(),
                time: now.timestamp_millis(),
                text: String::new(),
            }],
            ..Default::default()
        })?;
    w.speech = Some(segment);
    Ok(())
}

#[then("a listening bubble appears without a stored utterance")]
fn listening(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.drafts() == ["Listening…"]
            && app.visible("live-utterance-microphone")?
            && app.transcript_count() == 0)
    })
}
#[when("the audio sensor sends partial words")]
fn partial(w: &mut Gui) -> Result<()> {
    let s = w.speech.clone().context("No speech")?;
    w.app()?
        .live(team_up_gpui_spike::host::protocol::AudioLive {
            phase: Phase::Running,
            active: true,
            drafts: vec![team_up_gpui_spike::host::protocol::Draft {
                id: s.id,
                source: s.source,
                time: s.start.timestamp_millis(),
                text: "A completed".into(),
            }],
            ..Default::default()
        })
}
#[then("the listening bubble contains those words")]
fn partial_visible(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| Ok(app.drafts() == ["A completed"]))
}
#[when("the audio sensor persists the completed utterance")]
fn final_speech(w: &mut Gui) -> Result<()> {
    let s = w.speech.clone().context("No speech")?;
    w.app()?.publish(s)
}
#[then("one final bubble replaces the live bubble")]
fn final_visible(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.transcript_count() == 1
            && app.final_speech_visible()?
            && app.drafts().is_empty()
            && !app.visible("live-utterance-microphone")?)
    })
}

#[when("I finish the context session")]
fn finish_session(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Finish context session")
}
#[then("the finished session stays readable and cannot resume")]
fn finished_session(w: &mut Gui) -> Result<()> {
    let id = w.id.clone().context("No session")?;
    let m = w.app()?.context_manager()?;
    ensure!(m.get(&id)?.finished_at.is_some(), "Not finished");
    m.read(
        &id,
        &Request::default(),
        chrono::Utc::now().timestamp_millis(),
    )?;
    ensure!(
        !w.app()?.has_label("Resume context session")?,
        "Finished session offers resume"
    );
    ensure!(
        w.app()?.has_label("Copy context prompt")?,
        "Finished session cannot be copied"
    );
    Ok(())
}

#[then("Audio shows Recording, Transcript shows Live and Activity shows Active")]
fn both_visible(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.label("capture-state-audio")?.as_deref() == Some("Audio file: Recording"),
        "Audio status missing"
    );
    ensure!(
        w.app()?.label("capture-state-transcript")?.as_deref() == Some("Transcript: Live"),
        "Transcript status missing"
    );
    ensure!(
        w.app()?.label("capture-state-activity")?.as_deref() == Some("Computer activity: Active"),
        "Activity status missing"
    );
    ensure!(
        !w.app()?.disabled("record-control")?,
        "Combined capture lost Stop"
    );
    Ok(())
}

#[when("Chrome sends several actions on two pages")]
fn chrome_journey(w: &mut Gui) -> Result<()> {
    let now = chrono::Utc::now().timestamp_millis() - 5000;
    for (index, title) in ["Guide", "Guide", "Reference"].into_iter().enumerate() {
        w.app()?
            .publish_activity(team_up_gpui_spike::activity::ActivityPayload {
                event_id: format!("event-{index}"),
                time: now + index as i64 * 1000,
                application: "Google Chrome".into(),
                bundle_id: "com.google.Chrome".into(),
                action: if index == 1 { "click" } else { "navigation" }.into(),
                window: title.into(),
                target: "Link".into(),
                url: Some(format!("https://example.test/{title}")),
                metadata: serde_json::json!({"AXChildren":[{"label":"Hidden raw context","index":index}]}),
                extra: [("unhandled_native".into(), serde_json::json!({"raw":format!("event-{index}")}))].into_iter().collect(),
                ..Default::default()
            })?;
    }
    w.app()?.wait(|app| Ok(app.activity_count() == 3))
}
#[then("no activity inspection is available")]
fn no_inspection(w: &mut Gui) -> Result<()> {
    ensure!(
        !w.app()?.has_label("Inspect activity in editor")?,
        "Empty activity offered inspection"
    );
    ensure!(
        w.app()?.activity_export_path().is_none(),
        "An empty timeline exported a document"
    );
    ensure!(
        w.app()?.inspect_activity().is_err(),
        "An absent activity was inspectable"
    );
    Ok(())
}
#[when("I inspect computer activity")]
fn inspect_activity(w: &mut Gui) -> Result<()> {
    w.app()?.inspect_activity()
}
#[then("the editor receives the full private activity journey")]
fn inspected_document(w: &mut Gui) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let path = w
        .app()?
        .activity_export_path()
        .context("No editor document")?;
    let metadata = std::fs::metadata(&path)?;
    ensure!(
        metadata.permissions().mode() & 0o777 == 0o600,
        "Activity export is not private"
    );
    let entries: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    ensure!(
        entries.as_array().is_some_and(|entries| entries.len() == 3),
        "Incomplete app journey exported"
    );
    ensure!(
        entries[0]["event"]["metadata"]["AXChildren"][0]["label"] == "Hidden raw context",
        "Inspection exported the condensed GUI payload"
    );
    ensure!(
        entries[0]["event"]["unhandled_native"]["raw"] == "event-0",
        "Unknown OS attributes were lost"
    );
    Ok(())
}
#[then("both page headings appear under the app")]
fn page_headings(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.has_label("Expand page Guide")? && w.app()?.has_label("Expand page Reference")?,
        "Page grouping missing"
    );
    Ok(())
}
#[when("I expand the guide page")]
fn expand_page(w: &mut Gui) -> Result<()> {
    w.app()?.click_label("Expand page Guide")
}
#[then("the guide page can be collapsed again")]
fn collapse_page(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.has_label("Collapse page Guide")?,
        "Page did not expand"
    );
    w.app()?.click_label("Collapse page Guide")?;
    ensure!(
        w.app()?.has_label("Expand page Guide")?,
        "Page did not collapse"
    );
    Ok(())
}
#[when("I select yesterday in the calendar")]
fn yesterday(w: &mut Gui) -> Result<()> {
    use chrono::Datelike;
    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Berlin)
        .date_naive();
    let yesterday = today - chrono::Duration::days(1);
    if today.month() != yesterday.month() {
        w.app()?.click("previous-month")?;
    }
    let label = w
        .app()?
        .visible_calendar_dates()?
        .into_iter()
        .find(|label| label.starts_with(&yesterday.to_string()))
        .context("Yesterday is missing from calendar")?;
    w.app()?.click_label(&label)
}
#[given("yesterday and today have saved speech and activity")]
fn saved_days(w: &mut Gui) -> Result<()> {
    w.app()?.seed_calendar_history()
}
#[then("only yesterday's saved speech and activity are loaded")]
fn yesterday_loaded(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| app.shows_calendar_history())
}
#[then("the minimap rail uses compact icon controls")]
fn compact_maps(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.minimap_width()? <= 96.1,
        "Minimap rail is too wide"
    );
    ensure!(
        w.app()?.has_label("Show Talk timeline")?
            && w.app()?.has_label("Show Activity timeline")?,
        "Timeline icons lost their accessible names"
    );
    ensure!(
        w.app()?.minimap_icons_align()?,
        "Timeline icons are not aligned over the minimaps"
    );
    Ok(())
}
#[then("the capture control is absent")]
fn no_capture(w: &mut Gui) -> Result<()> {
    ensure!(
        !w.app()?.visible("record-control")? && !w.app()?.visible("sensor-audio")?,
        "Past day permits capture"
    );
    Ok(())
}
#[when("I hover the minimap")]
fn hover_minimap(w: &mut Gui) -> Result<()> {
    let minimap = w.app()?.active_minimap();
    w.app()?.hover(minimap)
}
#[then("the minimap lens is visible")]
fn lens(w: &mut Gui) -> Result<()> {
    ensure!(w.app()?.visible("minimap-lens")?, "Lens missing");
    Ok(())
}

#[when("I click a message in the minimap lens")]
fn click_lens(w: &mut Gui) -> Result<()> {
    w.app()?.click_lens_message()
}
#[then("the minimap lens is closed")]
fn lens_closed(w: &mut Gui) -> Result<()> {
    ensure!(
        !w.app()?.visible("minimap-lens")?,
        "Lens did not jump and dismiss"
    );
    Ok(())
}
#[then("the calendar has exactly this month's days")]
fn calendar_days(w: &mut Gui) -> Result<()> {
    use chrono::Datelike;
    let (month, _) = w.app()?.calendar();
    let next = (month + chrono::Duration::days(32))
        .with_day(1)
        .context("Invalid month")?;
    let days = (next - month).num_days() as usize;
    let labels = w.app()?.visible_calendar_dates()?;
    ensure!(
        labels.len() == days,
        "Calendar has {} days, expected {days}",
        labels.len()
    );
    for day in 1..=days {
        let date = month
            .with_day(day as u32)
            .context("Invalid day")?
            .to_string();
        ensure!(
            labels.iter().any(|label| label.starts_with(&date)),
            "Missing {date}"
        );
    }
    Ok(())
}
#[then("the next month button is disabled")]
fn next_month_disabled(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.disabled("next-month")?,
        "Future month is available"
    );
    Ok(())
}
#[when("I visit the previous month")]
fn previous_month(w: &mut Gui) -> Result<()> {
    w.app()?.click("previous-month")
}
#[when("I return to the next month")]
fn next_month(w: &mut Gui) -> Result<()> {
    w.app()?.click("next-month")
}
#[when(regex = r"^I select own activity (Off|Hidden|Visible)$")]
fn select_own_activity(w: &mut Gui, mode: String) -> Result<()> {
    w.app()?.scroll_to_label(&mode)?;
    w.app()?.click_label(&mode)
}
#[then(regex = r"^own activity (Off|Hidden|Visible) is saved$")]
fn own_activity_saved(w: &mut Gui, mode: String) -> Result<()> {
    ensure!(
        w.app()?.own_activity_mode().label() == mode,
        "Own activity preference was not saved"
    );
    Ok(())
}
#[when("I enable recording on launch and a 30 minute inactivity limit")]
fn configure_startup(w: &mut Gui) -> Result<()> {
    w.app()?
        .scroll_to_label("Start recording when Worklog opens")?;
    w.app()?.click("record-on-launch")?;
    w.app()?.scroll_to_label("After 30 minutes")?;
    w.app()?.click_label("After 30 minutes")
}
#[then("these startup preferences are saved")]
fn saved_startup(w: &mut Gui) -> Result<()> {
    let options = w.app()?.startup_options();
    ensure!(
        options.record_on_launch && options.stop_after_minutes == Some(30),
        "Startup options not persisted"
    );
    Ok(())
}

#[given(
    regex = r"^Worklog opens with automatic recording enabled and microphone (allowed|denied)$"
)]
fn automatic_recording(w: &mut Gui, permission: String) -> Result<()> {
    w.app = Some(Fixture::with_automatic_recording(permission == "allowed")?);
    w.selection = "both".into();
    Ok(())
}
#[then("the setup page is visible and capture has not started")]
fn automatic_permission_required(w: &mut Gui) -> Result<()> {
    w.app()?.scroll_to_label("Start using Worklog")?;
    ensure!(
        w.app()?.visible("setup-start")?,
        "Missing setup when permission is denied"
    );
    w.app()?
        .wait(|app| Ok(app.phase(SensorId::Audio) == Some(Phase::Stopped)))?;
    ensure!(
        !w.app()?.visible("record-control")? && !w.app()?.visible("sensor-audio")?,
        "Capture control appeared over setup"
    );
    Ok(())
}
#[when("both audio sources stream words")]
fn both_live_sources(w: &mut Gui) -> Result<()> {
    let now = chrono::Utc::now().timestamp_millis();
    w.app()?
        .live(team_up_gpui_spike::host::protocol::AudioLive {
            phase: Phase::Running,
            active: true,
            input: 0.2,
            levels: [0.5; 5],
            drafts: [
                ("microphone", "My live words remain readable"),
                ("system audio", "Their live words remain readable"),
            ]
            .into_iter()
            .map(|(source, text)| team_up_gpui_spike::host::protocol::Draft {
                id: uuid::Uuid::new_v4(),
                source: source.into(),
                time: now,
                text: text.into(),
            })
            .collect(),
            ..Default::default()
        })
}
#[then("both live bubbles have readable widths in separate columns")]
fn both_live_columns(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.visible("live-utterance-microphone")?
            && app.visible("live-utterance-system audio")?)
    })?;
    let (me_x, me_width) = w.app()?.live_speech_bounds("microphone")?;
    let (them_x, them_width) = w.app()?.live_speech_bounds("system audio")?;
    ensure!(
        me_width > 150. && them_width > 150.,
        "Speech bubbles collapsed: {me_width}, {them_width}"
    );
    ensure!(
        them_x + them_width < me_x,
        "Speakers do not have separate timeline columns"
    );
    ensure!(
        w.app()?
            .has_label("Live transcript Me: My live words remain readable")?,
        "Me not announced"
    );
    ensure!(
        w.app()?
            .has_label("Live transcript Them: Their live words remain readable")?,
        "Them not announced"
    );
    Ok(())
}

#[given(regex = r"^permissions are (unknown|checking|denied|restricted|granted)$")]
fn permission_state(w: &mut Gui, state: String) -> Result<()> {
    w.app()?.permission_state(&state)
}
#[then(regex = r"^the permission actions read (.+), (.+), (.+)$")]
fn permission_actions(w: &mut Gui, voice: String, audio: String, activity: String) -> Result<()> {
    for (i, label) in [voice, audio, activity].iter().enumerate() {
        ensure!(
            w.app()?.label(("permission-action", i))?.as_deref() == Some(label),
            "Wrong permission action for {i}"
        );
    }
    Ok(())
}
#[then(regex = r"^the microphone action is (enabled|disabled)$")]
fn microphone_available(w: &mut Gui, availability: String) -> Result<()> {
    ensure!(
        w.app()?.disabled(("permission-action", 0usize))? == (availability == "disabled"),
        "Wrong microphone availability"
    );
    Ok(())
}
#[when("I finish setup")]
fn finish_setup(w: &mut Gui) -> Result<()> {
    w.app()?.scroll_to_label("Start using Worklog")?;
    w.app()?.click("setup-start")
}
#[then("setup is remembered and capture is Off")]
fn remembered_setup(w: &mut Gui) -> Result<()> {
    ensure!(w.app()?.setup_completed(), "Setup not saved");
    idle(w)
}
#[when("I choose Settings after setup")]
fn setup_settings(w: &mut Gui) -> Result<()> {
    w.app()?.scroll_to_label("Open Settings")?;
    w.app()?.click("setup-settings")
}
#[when(regex = r"^I select the (Nemotron|Whisper|Parakeet) engine$")]
fn configure_engine(w: &mut Gui, engine: String) -> Result<()> {
    w.app()?.scroll_to_label(&engine)?;
    w.app()?.click_label(&engine)
}
#[then(regex = r"^the (Nemotron|Whisper|Parakeet) engine preference is saved$")]
fn saved_engine(w: &mut Gui, engine: String) -> Result<()> {
    ensure!(
        w.app()?.chosen_engine().short_name() == engine,
        "Engine preference did not persist"
    );
    Ok(())
}
#[when("I drag a range on the minimap")]
fn drag_range(w: &mut Gui) -> Result<()> {
    w.app()?.drag_minimap()
}
#[then("the selected range can be shared")]
fn selected_range(w: &mut Gui) -> Result<()> {
    let s = w
        .app()?
        .selected_range()
        .context("No range after dragging")?;
    ensure!(s.to > s.from, "Empty range");
    ensure!(w.app()?.visible("share-selection")?, "Share action missing");
    Ok(())
}
#[when("I share the selected range")]
fn share_range(w: &mut Gui) -> Result<()> {
    w.app()?.click("share-selection")
}
#[when("I drag a range on the central timeline")]
fn drag_timeline(w: &mut Gui) -> Result<()> {
    w.app()?.drag_timeline()
}
#[when("I click the central timeline")]
fn click_timeline(w: &mut Gui) -> Result<()> {
    w.app()?.click("transcript-track")
}
#[when("I click the minimap rail")]
fn click_minimap_rail(w: &mut Gui) -> Result<()> {
    w.app()?.click("day-minimap")
}
#[then("the timeline insertion menu is visible")]
fn insertion_menu(w: &mut Gui) -> Result<()> {
    ensure!(
        !w.app()?.visible("comment-at-time")? && w.app()?.visible("range-at-time")?,
        "Insertion actions missing"
    );
    Ok(())
}
#[when("I press Escape")]
fn escape(w: &mut Gui) -> Result<()> {
    w.app()?.press("escape")
}
#[when("I confirm with Enter")]
fn enter_confirm(w: &mut Gui) -> Result<()> {
    w.app()?.press("enter")
}
#[then("the close confirmation is dismissed")]
fn close_dismissed(w: &mut Gui) -> Result<()> {
    ensure!(
        !w.app()?.visible("confirm-close")?
            && w.app()?.shutdown_state() == team_up_gpui_spike::shutdown::State::Running,
        "Close was not cancelled"
    );
    Ok(())
}
#[then("the marked interval becomes a paused context session")]
fn marked_access(w: &mut Gui) -> Result<()> {
    let app = w.app()?;
    let id = app.context_id()?;
    let session = app.context_manager()?.get(&id)?;
    ensure!(
        !session.running(chrono::Utc::now().timestamp_millis()),
        "Marked access is still open ended"
    );
    ensure!(
        session
            .intervals
            .last()
            .is_some_and(|(from, to)| to.is_some_and(|to| to > *from)),
        "Marked access lost its interval"
    );
    for label in [
        "Copy context prompt",
        "Resume context session",
        "Delete context session",
    ] {
        ensure!(app.has_label(label)?, "Missing {label}");
    }
    Ok(())
}
#[when("I open timeline actions")]
fn timeline_actions(w: &mut Gui) -> Result<()> {
    w.app()?.open_timeline_actions()
}
#[when("I start a range at that point")]
fn start_range_here(w: &mut Gui) -> Result<()> {
    w.app()?.click("range-at-time")
}
#[given(regex = r"^the system theme is (dark|light)$")]
fn apply_theme(w: &mut Gui, theme: String) -> Result<()> {
    w.app()?.dark_mode(theme == "dark")
}

#[when("an agent reads that session")]
fn authorized_read(w: &mut Gui) -> Result<()> {
    let token = w.session_ref.clone().context("No session reference")?;
    w.app()?.context_manager()?.read(
        &token,
        &Request::default(),
        chrono::Utc::now().timestamp_millis(),
    )?;
    Ok(())
}
#[then("its last-read time appears on the card")]
fn last_used(w: &mut Gui) -> Result<()> {
    let id = w.id.clone().context("No access ID")?;
    w.app()?.wait(|app| {
        Ok(app
            .label(format!("context-{id}"))?
            .is_some_and(|l| l.contains("Last read")))
    })
}
#[given("Worklog reopened with an old context session")]
fn old_session(w: &mut Gui) -> Result<()> {
    w.app = Some(Fixture::with_old_context()?);
    let id = w.app()?.context_id()?;
    w.session_ref = Some(id.clone());
    w.id = Some(id);
    Ok(())
}
#[then("its copy and pause controls remain available")]
fn old_controls(w: &mut Gui) -> Result<()> {
    ensure!(w.app()?.has_label("Copy context prompt")?, "Missing copy");
    ensure!(
        w.app()?.has_label("Pause context session")?,
        "Old context unexpectedly expired"
    );
    Ok(())
}
#[when("I confirm stopping and closing")]
fn confirm_close(w: &mut Gui) -> Result<()> {
    w.app()?.click("confirm-close")
}
#[then("capture drains and the farewell becomes visible")]
fn farewell(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.phase(SensorId::Audio) == Some(Phase::Stopped)
            && app.phase(SensorId::Activity) == Some(Phase::Stopped)
            && app.shutdown_state().is_farewell())
    })
}

#[when("the audio sensor reports a system audio problem")]
fn system_problem(w: &mut Gui) -> Result<()> {
    w.app()?
        .live(team_up_gpui_spike::host::protocol::AudioLive {
            phase: Phase::Running,
            problem: Some("system audio: selected device disconnected".into()),
            ..Default::default()
        })
}
#[then("a system audio error is visible")]
fn visible_system_problem(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.visible("capture-problem")?
            && app.label("capture-problem")?.as_deref() == Some("System audio is unavailable"))
    })
}
#[when("the audio sensor reports recovery")]
fn recovered_system(w: &mut Gui) -> Result<()> {
    w.app()?
        .live(team_up_gpui_spike::host::protocol::AudioLive {
            phase: Phase::Running,
            ..Default::default()
        })
}
#[then("the audio error disappears and capture continues")]
fn clear_system_problem(w: &mut Gui) -> Result<()> {
    w.app()?
        .wait(|app| Ok(!app.visible("capture-problem")? && !app.disabled("record-control")?))
}

#[when("the audio sensor reconnects transcription")]
fn reconnect_transcription(w: &mut Gui) -> Result<()> {
    w.app()?
        .live(team_up_gpui_spike::host::protocol::AudioLive {
            phase: Phase::Recovering,
            problem: Some("microphone: transcription reconnecting".into()),
            ..Default::default()
        })
}
#[then("the capture control and error explain that transcription is reconnecting")]
fn reconnect_explained(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.visible("capture-problem")?
            && app.label("capture-problem")?.as_deref() == Some("Reconnecting transcription")
            && app.label("capture-state-audio")?.as_deref() == Some("Audio file: Reconnecting…"))
    })
}

#[when("I finish Settings with Done")]
fn done_settings(w: &mut Gui) -> Result<()> {
    w.app()?.click("settings-done")
}
#[when("I toggle capture error details")]
fn toggle_capture_details(w: &mut Gui) -> Result<()> {
    w.app()?.click("capture-error-details")
}
#[then(regex = r"^the capture error action says (Show details|Hide details)$")]
fn capture_details_action(w: &mut Gui, label: String) -> Result<()> {
    ensure!(
        w.app()?.label("capture-error-details")?.as_deref() == Some(label.as_str()),
        "Wrong details action"
    );
    Ok(())
}

#[when(regex = r"^I hover minimap legend ([0-3])$")]
fn hover_legend(w: &mut Gui, index: usize) -> Result<()> {
    let app = w.app()?;
    app.hover(("minimap-color", index))?;
    app.context
        .background_executor
        .advance_clock(std::time::Duration::from_millis(600));
    app.draw()
}
#[then(regex = r"^the legend tooltip says (.+)$")]
fn legend_tooltip_label(w: &mut Gui, label: String) -> Result<()> {
    let app = w.app()?;
    ensure!(
        app.visible("minimap-legend-tooltip")?,
        "Legend tooltip missing"
    );
    ensure!(
        app.label("minimap-legend-tooltip")?.as_deref() == Some(label.as_str()),
        "Incorrect legend tooltip"
    );
    ensure!(
        app.selected_range().is_none(),
        "Legend hover marked a time range"
    );
    Ok(())
}
#[when("I move away from the minimap legend")]
fn leave_legend(w: &mut Gui) -> Result<()> {
    let app = w.app()?;
    app.hover("transcript-track")?;
    app.context
        .background_executor
        .advance_clock(std::time::Duration::from_millis(600));
    app.draw()
}
#[then("the legend tooltip is closed")]
fn legend_tooltip_closed(w: &mut Gui) -> Result<()> {
    ensure!(
        !w.app()?.visible("minimap-legend-tooltip")?,
        "Legend tooltip stayed open"
    );
    Ok(())
}

#[when(regex = r"^I switch to the (Talk|Activity) timeline$")]
fn switch_timeline(w: &mut Gui, focus: String) -> Result<()> {
    w.app()?.click(if focus == "Talk" {
        "focus-talk"
    } else {
        "focus-activity"
    })
}
#[then("both timeline minimaps remain visible")]
fn two_minimaps(w: &mut Gui) -> Result<()> {
    ensure!(
        w.app()?.visible("day-minimap")? && w.app()?.visible("activity-minimap")?,
        "Both maps must remain available"
    );
    Ok(())
}
#[then(regex = r"^only the (Talk|Activity) timeline is shown$")]
fn only_timeline(w: &mut Gui, focus: String) -> Result<()> {
    let talking = focus == "Talk";
    ensure!(
        w.app()?.has_label("Conversation transcript")? == talking,
        "Wrong talk timeline visibility"
    );
    ensure!(
        w.app()?.has_label("Computer activity timeline")? != talking,
        "Wrong activity timeline visibility"
    );
    ensure!(
        w.app()?.visible("live-utterance-microphone")? == talking,
        "Speech leaked across timeline focus"
    );
    ensure!(
        w.app()?.has_label("Inspect activity in editor")? != talking,
        "Activity leaked across timeline focus"
    );
    Ok(())
}

#[then("my solo speech bubble is centered on the timeline")]
fn solo_centered(w: &mut Gui) -> Result<()> {
    let axis = w.app()?.timeline_ruler_x()?;
    let (left, width) = w.app()?.live_speech_bounds("microphone")?;
    ensure!(
        (left + width / 2. - axis).abs() < 1.,
        "Solo speech is not centered on the ruler"
    );
    Ok(())
}

#[when(regex = r"^I remember the (Audio|Activity) sensor process$")]
fn remember_sensor(w: &mut Gui, name: String) -> Result<()> {
    let sensor = if name == "Audio" {
        SensorId::Audio
    } else {
        SensorId::Activity
    };
    w.remembered_sensor = Some((
        sensor,
        w.app()?
            .sensor_pid(sensor)
            .context("Sensor has no process")?,
    ));
    Ok(())
}
#[then("that sensor is still running in the same process")]
fn same_sensor_process(w: &mut Gui) -> Result<()> {
    let (sensor, pid) = w.remembered_sensor.context("No remembered sensor")?;
    ensure!(
        w.app()?.phase(sensor) == Some(Phase::Running) && w.app()?.sensor_pid(sensor) == Some(pid),
        "A running sensor was interrupted or restarted"
    );
    Ok(())
}
#[when("I stop Activity")]
fn stop_activity(w: &mut Gui) -> Result<()> {
    w.app()?.click("sensor-activity")
}
#[then("Audio stays running while Activity is Off")]
fn audio_only(w: &mut Gui) -> Result<()> {
    w.app()?.wait(|app| {
        Ok(app.phase(SensorId::Audio) == Some(Phase::Running)
            && app.phase(SensorId::Activity) == Some(Phase::Stopped))
    })
}
#[then("capture controls are visible without a dropdown")]
fn direct_controls(w: &mut Gui) -> Result<()> {
    for id in ["sensor-audio", "sensor-activity", "record-control"] {
        ensure!(w.app()?.visible(id)?, "Missing direct control {id}");
    }
    ensure!(!w.app()?.visible("choose-sensors")?, "Old dropdown remains");
    Ok(())
}

#[when(regex = r#"^I enable capture parts "([^"]+)"$"#)]
fn enable_capture_parts(w: &mut Gui, parts: String) -> Result<()> {
    w.capture_mask = 0;
    for (name, bit, id) in [
        ("Audio", 1, "sensor-audio"),
        ("Transcript", 2, "sensor-transcript"),
        ("Activity", 4, "sensor-activity"),
    ] {
        if parts.split('+').any(|part| part == name) {
            w.app()?.click(id)?;
            w.capture_mask |= bit;
        }
    }
    Ok(())
}
#[then("only those capture parts run")]
fn chosen_capture_parts(w: &mut Gui) -> Result<()> {
    let mask = w.capture_mask;
    w.app()?.wait(|app| {
        let (audio, transcript, _) = app.audio_modes();
        let capture = app.phase(SensorId::Audio) == Some(Phase::Running);
        let activity = app.phase(SensorId::Activity) == Some(Phase::Running);
        Ok(capture == (mask & 3 != 0)
            && activity == (mask & 4 != 0)
            && (mask & 3 == 0
                || (audio == Some(mask & 1 != 0) && transcript == Some(mask & 2 != 0))))
    })
}
#[then("the capture choice is saved for next Start")]
fn saved_capture_parts(w: &mut Gui) -> Result<()> {
    let mask = w.capture_mask;
    let saved = w.app()?.capture_choices();
    ensure!(
        (saved.audio, saved.transcript, saved.activity)
            == (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0),
        "Wrong saved start choice"
    );
    Ok(())
}
#[when("I press the primary Start button")]
fn primary_start(w: &mut Gui) -> Result<()> {
    w.app()?.click("record-control")
}
#[when("I switch Transcript off directly")]
fn transcript_off(w: &mut Gui) -> Result<()> {
    w.capture_mask &= !2;
    w.app()?.click("sensor-transcript")
}

#[when("I create agent context from the sidebar")]
fn agent_from_sidebar(w: &mut Gui) -> Result<()> {
    w.app()?.click("context-from-now")?;
    let id = w.app()?.context_id()?;
    w.session_ref = Some(id.clone());
    w.id = Some(id);
    Ok(())
}
#[when("I create agent context for the selected day")]
fn agent_selected_day(w: &mut Gui) -> Result<()> {
    w.app()?.click("context-time-range")?;
    let id = w.app()?.context_id()?;
    w.session_ref = Some(id.clone());
    w.id = Some(id);
    Ok(())
}
#[then("the copy button confirms where to paste")]
fn agent_copy_feedback(w: &mut Gui) -> Result<()> {
    let id = w.id.clone().context("No context")?;
    ensure!(
        w.app()?.label(format!("copy-context-{id}"))?.as_deref() == Some("Copy context prompt"),
        "Copy action lost its accessible name"
    );
    ensure!(
        w.app()?.copied_context().as_deref() == Some(id.as_str()),
        "Copy button did not enter its confirmation state"
    );
    let text = w.app()?.clipboard().context("No copied prompt")?;
    ensure!(
        text.contains("Use my Krumen recording")
            && text.contains("--limit 50")
            && !text.contains("--api-key"),
        "Prompt is not a small scoped starting command"
    );
    Ok(())
}
#[then("the agent context covers yesterday only")]
fn agent_yesterday(w: &mut Gui) -> Result<()> {
    let id = w.id.clone().context("No context")?;
    let app = w.app()?;
    ensure!(
        !app.visible("context-from-now")?,
        "Past day offers a live context"
    );
    let s = app.context_manager()?.get(&id)?;
    ensure!(s.intervals.len() == 1, "Unexpected intervals");
    let (from, to) = s.intervals[0];
    let to = to.context("Historical day is live")?;
    let day = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Berlin)
        .date_naive()
        - chrono::Duration::days(1);
    let local_day = |t| {
        chrono::DateTime::from_timestamp_millis(t)
            .unwrap()
            .with_timezone(&chrono_tz::Europe::Berlin)
            .date_naive()
    };
    ensure!(
        local_day(from) == day && local_day(to - 1) == day && local_day(to) != day,
        "Context leaks outside yesterday"
    );
    Ok(())
}
