//! Headless acceptance boundary: real GPUI view + real local services, fixture devices.
//! No native window, tray, permission prompt, capture device, or playback is opened.
use super::*;
use anyhow::{Context as _, Result, ensure};
use gpui::test::{TestQueryExt, TestWindowExt};
use std::{
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
pub struct Fixture {
    pub context: TestAppContext,
    window: AnyWindowHandle,
    view: Entity<Recorder>,
    directory: tempfile::TempDir,
    db: PathBuf,
    service: Child,
    effects: Rc<effects::Canned>,
}
impl std::fmt::Debug for Fixture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Headless Worklog fixture")
    }
}
impl Fixture {
    pub fn new() -> Result<Self> {
        Self::seeded(None, None)
    }
    pub fn with_old_context() -> Result<Self> {
        Self::seeded(Some(7200), None)
    }
    pub fn with_automatic_recording(allowed: bool) -> Result<Self> {
        Self::seeded(None, Some(allowed))
    }
    fn seeded(context_age_seconds: Option<i64>, automatic_recording: Option<bool>) -> Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("worklog-gui-")
            .tempdir_in("/private/tmp")?;
        let db = directory.path().join("worklog.sqlite");
        drop(Store::open(&db)?);
        setup::complete(&db.with_extension("setup.json"))?;
        if automatic_recording.is_some() {
            startup::Options {
                record_on_launch: true,
                ..Default::default()
            }
            .save(&db.with_extension("startup.json"))?;
        }
        if let Some(age) = context_age_seconds {
            let created = chrono::Utc::now().timestamp_millis() - age * 1000;
            context::Manager::open(&db)?.create(created - 1000, None, created)?;
        }
        let service = Command::new(std::env::current_exe()?)
            .args(["--worklog-process", "orchestrator"])
            .arg(&db)
            .arg(directory.path())
            .env("WORKLOG_SENSOR_TEST", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            if host::protocol::call::<serde_json::Value>(
                &directory.path().join("storage.sock"),
                "initialize",
                serde_json::json!({"protocol":1}),
            )
            .is_ok()
                && host::protocol::call::<serde_json::Value>(
                    &directory.path().join("control.sock"),
                    "initialize",
                    serde_json::json!({"protocol":1}),
                )
                .is_ok()
            {
                break;
            }
            ensure!(Instant::now() < until, "Fixture storage startup timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        let context = TestAppContext::single();
        context.update(gpui::init);
        let store = Store::open_view(&db)?;
        let samples = fixture(false)?;
        let span = day_extent(&samples)?;
        let client = host::Client::at(&db, directory.path().to_owned());
        let effects = Rc::new(effects::Canned::default());
        let (window, view) = context.update(|cx| {
            gpui::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1280.), px(900.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    cx.new(|cx| {
                        Recorder::new_with_client(
                            store,
                            samples,
                            span,
                            vec![],
                            vec![],
                            Some(client),
                            effects.clone(),
                            window,
                            cx,
                        )
                    })
                },
            )
        })?;
        if let Some(allowed) = automatic_recording {
            context.update(|cx| {
                view.update(cx, |v, _| {
                    v.permissions.microphone = if allowed {
                        setup::Access::Granted
                    } else {
                        setup::Access::Denied
                    };
                })
            });
        }
        let mut fixture = Self {
            context,
            window,
            view,
            directory,
            db,
            service,
            effects,
        };
        fixture.draw()?;
        Ok(fixture)
    }
    pub fn draw(&mut self) -> Result<()> {
        self.context.run_until_parked();
        let view = self.view.clone();
        self.context.update_window(self.window, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.tick(cx);
            });
            window.render_frame(cx);
        })?;
        self.context.run_until_parked();
        Ok(())
    }
    pub fn press(&mut self, key: &str) -> Result<()> {
        self.context
            .update_window(self.window, |_, window, cx| window.press(key, cx))?;
        self.draw()
    }
    pub fn hover(&mut self, id: impl Into<ElementId>) -> Result<()> {
        let id = id.into();
        self.context
            .update_window(self.window, |_, window, cx| window.hover(id, cx))?;
        self.draw()
    }
    pub fn publish_activity(&self, event: activity::ActivityPayload) -> Result<()> {
        let _: serde_json::Value = host::protocol::call(
            &self.directory.path().join("storage.sock"),
            "events.publish",
            host::protocol::Durable::Activity(event),
        )?;
        Ok(())
    }
    pub fn activity_count(&self) -> usize {
        self.view
            .read_with(&self.context, |v, _| v.activities.len())
    }
    pub fn seed_calendar_history(&self) -> Result<()> {
        let today = chrono::Utc::now()
            .with_timezone(&chrono_tz::Europe::Berlin)
            .date_naive();
        let store = Store::open(&self.db)?;
        for (day, text) in [
            (
                today - chrono::Duration::days(1),
                "Yesterday's saved conversation",
            ),
            (today, "Today's saved conversation"),
        ] {
            let start = chrono::TimeZone::from_local_datetime(
                &chrono_tz::Europe::Berlin,
                &day.and_hms_opt(0, 0, 1).context("Invalid test day")?,
            )
            .single()
            .context("Ambiguous test day")?
            .with_timezone(&chrono::Utc);
            store.ingest_segment(&model::Segment {
                id: uuid::Uuid::new_v4(),
                source: "microphone".into(),
                start,
                end: start + chrono::Duration::seconds(1),
                text: text.into(),
            })?;
            store.ingest_activity(activity::ActivityPayload {
                event_id: uuid::Uuid::new_v4().to_string(),
                time: start.timestamp_millis(),
                application: "Calendar test app".into(),
                action: "navigation".into(),
                window: text.into(),
                ..Default::default()
            })?;
        }
        Ok(())
    }
    pub fn shows_calendar_history(&mut self) -> Result<bool> {
        self.draw()?;
        Ok(self.view.read_with(&self.context, |v, _| {
            !v.activity_loading
                && v.utterances
                    .iter()
                    .any(|u| u.text == "Yesterday's saved conversation")
                && v.utterances
                    .iter()
                    .all(|u| u.text != "Today's saved conversation")
                && v.activities
                    .iter()
                    .any(|a| a.event.window == "Yesterday's saved conversation")
                && v.activities
                    .iter()
                    .all(|a| a.event.window != "Today's saved conversation")
        }))
    }
    pub fn minimap_width(&mut self) -> Result<f32> {
        self.draw()?;
        self.context
            .update_window(self.window, |_, window, _| {
                window
                    .find("timeline-minimaps")
                    .bounds()
                    .size
                    .width
                    .as_f32()
            })
            .map_err(Into::into)
    }
    pub fn minimap_icons_align(&mut self) -> Result<bool> {
        self.draw()?;
        self.context
            .update_window(self.window, |_, window, _| {
                let talk = window.find("focus-talk").bounds();
                let activity = window.find("focus-activity").bounds();
                let talk_rail = window.find("day-minimap").bounds();
                let activity_rail = window.find("activity-minimap").bounds();
                (talk.center().x - (talk_rail.right() - px(14.)))
                    .as_f32()
                    .abs()
                    <= 2.
                    && (activity.center().x - activity_rail.center().x)
                        .as_f32()
                        .abs()
                        <= 2.
                    && talk.size.height <= px(26.)
                    && activity.size.height <= px(26.)
            })
            .map_err(Into::into)
    }
    pub fn inspect_activity(&mut self) -> Result<()> {
        let id = self
            .view
            .read_with(&self.context, |v, _| {
                v.activities.first().map(|entry| entry.id)
            })
            .context("No activity to inspect")?;
        self.click(("activity-inspect", id as usize))
    }
    pub fn activity_export_path(&self) -> Option<PathBuf> {
        self.effects.details.borrow().last().cloned()
    }
    pub fn permission_state(&mut self, state: &str) -> Result<()> {
        let (mic, system, accessibility) = match state {
            "unknown" => (setup::Access::Unknown, setup::AudioCheck::Idle, None),
            "checking" => (
                setup::Access::NotRequested,
                setup::AudioCheck::Checking,
                Some(false),
            ),
            "denied" => (
                setup::Access::Denied,
                setup::AudioCheck::NoAudio,
                Some(false),
            ),
            "restricted" => (
                setup::Access::Restricted,
                setup::AudioCheck::Failed("Device unavailable".into()),
                Some(false),
            ),
            "granted" => (
                setup::Access::Granted,
                setup::AudioCheck::Verified,
                Some(true),
            ),
            _ => anyhow::bail!("Unknown permission fixture"),
        };
        let view = self.view.clone();
        self.context.update(|cx| {
            view.update(cx, |v, cx| {
                v.permissions.microphone = mic;
                v.permissions.system_audio = system;
                v.permissions.accessibility = accessibility;
                v.navigation.open_setup();
                cx.notify();
            })
        });
        self.draw()
    }
    pub fn disabled(&mut self, id: impl Into<ElementId>) -> Result<bool> {
        self.draw()?;
        let id = id.into();
        Ok(self.context.update_window(self.window, |_, window, _| {
            window.find(id).disabled().unwrap_or(false)
        })?)
    }
    pub fn setup_completed(&self) -> bool {
        setup::completed(&self.db.with_extension("setup.json"))
    }
    pub fn dark_mode(&mut self, dark: bool) -> Result<()> {
        self.context.update_window(self.window, |_, window, cx| {
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                Some(window),
                cx,
            )
        })?;
        self.draw()
    }
    pub fn scroll_to_label(&mut self, label: &str) -> Result<()> {
        for _ in 0..6 {
            self.draw()?;
            let moved = self.context.update_window(self.window, |_, window, cx| {
                let target = window.find_by_label(label).bounds();
                let scroll_id = if window.try_find("utility-content").is_some() {
                    "utility-content"
                } else {
                    "setup-scroll"
                };
                let Some(scroll) = window.try_find(scroll_id) else {
                    return false;
                };
                let bounds = scroll.bounds();
                let dy = if target.bottom() > bounds.bottom() - px(16.) {
                    bounds.bottom() - px(16.) - target.bottom()
                } else if target.top() < bounds.top() + px(16.) {
                    bounds.top() + px(16.) - target.top()
                } else {
                    return false;
                };
                window.scroll(scroll_id, ScrollDelta::Pixels(point(px(0.), dy)), cx);
                true
            })?;
            if !moved {
                return Ok(());
            }
        }
        self.draw()
    }
    pub fn scroll_to_control(&mut self, id: impl Into<ElementId>) -> Result<()> {
        let id = id.into();
        for _ in 0..8 {
            self.draw()?;
            let moved = self.context.update_window(self.window, |_, window, cx| {
                let target = window.find(id.clone()).bounds();
                let scroll_id = if window.try_find("utility-content").is_some() {
                    "utility-content"
                } else {
                    "setup-scroll"
                };
                let bounds = window.find(scroll_id).bounds();
                let dy = if target.bottom() > bounds.bottom() - px(16.) {
                    bounds.bottom() - px(16.) - target.bottom()
                } else if target.top() < bounds.top() + px(16.) {
                    bounds.top() + px(16.) - target.top()
                } else {
                    return false;
                };
                window.scroll(scroll_id, ScrollDelta::Pixels(point(px(0.), dy)), cx);
                true
            })?;
            if !moved {
                return Ok(());
            }
        }
        self.draw()
    }
    pub fn effect_calls(&self) -> Vec<String> {
        self.effects.calls.borrow().clone()
    }
    pub fn fail_next_effect(&mut self) {
        *self.effects.failure.borrow_mut() = Some("Canned system failure".into());
    }
    pub fn silent_audio_probe(&mut self) {
        self.effects.silent.set(true);
    }
    pub fn system_check(&self) -> setup::AudioCheck {
        self.view
            .read_with(&self.context, |v, _| v.permissions.system_audio.clone())
    }
    pub fn device_check(&self) -> device_test::State {
        self.view
            .read_with(&self.context, |v, _| v.device_tests.state.clone())
    }
    pub fn effect_error(&self) -> Option<String> {
        self.view.read_with(&self.context, |v, _| {
            v.activity_error.clone().or(v.startup_error.clone())
        })
    }
    pub fn has_modal_snapshot(&self) -> bool {
        self.view
            .read_with(&self.context, |v, _| v.modal_background.is_some())
    }
    pub fn require_login_approval(&mut self) -> Result<()> {
        self.effects.login.set(2);
        let view = self.view.clone();
        self.context.update(|cx| {
            view.update(cx, |v, cx| {
                v.login_status = 2;
                cx.notify();
            })
        });
        self.draw()
    }
    pub fn chosen_engine(&self) -> local_audio::ModelChoice {
        audio_settings::AudioSettings::load(&self.db.with_extension("audio.json")).model
    }
    pub fn startup_options(&self) -> startup::Options {
        self.view.read_with(&self.context, |v, _| {
            startup::Options::load(&v.startup_path)
        })
    }
    pub fn own_activity_mode(&self) -> activity::OwnActivity {
        self.view.read_with(&self.context, |v, _| {
            activity::OwnActivity::load(&v.activity_settings_path)
        })
    }
    pub fn calendar(&self) -> (chrono::NaiveDate, chrono::NaiveDate) {
        self.view
            .read_with(&self.context, |v, _| (v.calendar_month, v.selected_day))
    }
    pub fn visible_calendar_dates(&mut self) -> Result<Vec<String>> {
        self.draw()?;
        self.context
            .update_window(self.window, |_, window, _| {
                window
                    .find_all_by_role(Role::Button)
                    .into_iter()
                    .filter_map(|node| {
                        node.label()
                            .filter(|label| label.contains("spoken words"))
                            .map(ToString::to_string)
                    })
                    .collect()
            })
            .map_err(Into::into)
    }
    pub fn click_lens_message(&mut self) -> Result<()> {
        self.draw()?;
        let id = self
            .context
            .update_window(self.window, |_, window, _| {
                window
                    .find_all_by_role(Role::Button)
                    .into_iter()
                    .find(|node| {
                        node.label()
                            .is_some_and(|label| label.starts_with("Jump to "))
                    })
                    .and_then(|node| node.path().last().cloned())
            })?
            .context("No message in the minimap lens")?;
        self.hover(id.clone())?;
        ensure!(
            self.visible("minimap-lens")?,
            "Lens closed while entering it"
        );
        self.click(id)
    }
    pub fn timeline_ruler_x(&mut self) -> Result<f32> {
        self.draw()?;
        self.context
            .update_window(self.window, |_, window, _| {
                window.find("transcript-track").bounds().center().x.as_f32()
            })
            .map_err(Into::into)
    }
    pub fn live_speech_bounds(&mut self, source: &str) -> Result<(f32, f32)> {
        self.draw()?;
        let id = SharedString::from(format!("live-utterance-{source}"));
        self.context
            .update_window(self.window, |_, window, _| {
                let b = window.find(id).bounds();
                (b.left().as_f32(), b.size.width.as_f32())
            })
            .map_err(Into::into)
    }
    pub fn selected_range(&self) -> Option<Span> {
        self.view.read_with(&self.context, |v, _| v.selection)
    }
    pub fn active_minimap(&self) -> &'static str {
        self.view
            .read_with(&self.context, |v, _| match v.timeline_focus {
                TimelineFocus::Talk => "day-minimap",
                TimelineFocus::Activity => "activity-minimap",
            })
    }
    pub fn drag_minimap(&mut self) -> Result<()> {
        self.draw()?;
        let minimap = self.active_minimap();
        self.context.update_window(self.window, |_, window, cx| {
            let b = window.find(minimap).bounds();
            window.drag(
                point(b.right() - px(8.), b.top() + b.size.height * 0.25),
                point(b.right() - px(8.), b.top() + b.size.height * 0.65),
                cx,
            );
        })?;
        self.draw()
    }
    pub fn open_timeline_actions(&mut self) -> Result<()> {
        self.hover("transcript-track")?;
        self.click("timeline-plus")
    }
    pub fn drag_timeline(&mut self) -> Result<()> {
        self.draw()?;
        self.context.update_window(self.window, |_, window, cx| {
            let b = window.find("transcript-track").bounds();
            window.drag(
                point(b.left() + px(10.), b.top() + b.size.height * 0.25),
                point(b.left() + px(10.), b.top() + b.size.height * 0.65),
                cx,
            );
        })?;
        self.draw()
    }
    pub fn click(&mut self, id: impl Into<ElementId>) -> Result<()> {
        let id = id.into();
        self.context
            .update_window(self.window, |_, window, cx| window.click(id, cx))?;
        self.draw()
    }
    pub fn click_label(&mut self, label: &str) -> Result<()> {
        self.draw()?;
        let label = label.to_owned();
        self.context.update_window(self.window, |_, window, cx| {
            let target = window.find_by_label(&label);
            let Some(id) = target.path().last().cloned() else {
                anyhow::bail!("Control {label} has no observed ID");
            };
            let group = ["transcription-engine", "worklog-own-activity", "idle-stop"]
                .into_iter()
                .find(|name| target.path().contains(&ElementId::from(*name)));
            if let Some(group) = group {
                window.within(group).click(id, cx);
            } else {
                window.click(id, cx);
            }
            Ok(())
        })??;
        self.draw()
    }
    pub fn shutdown_state(&self) -> shutdown::State {
        self.view.read_with(&self.context, |v, _| v.shutdown)
    }
    pub fn clipboard(&self) -> Option<String> {
        self.context
            .read(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
    }
    pub fn has_label(&mut self, label: &str) -> Result<bool> {
        self.draw()?;
        let label = label.to_owned();
        self.context
            .update_window(self.window, |_, window, _| {
                window
                    .try_find_by_label(&label)
                    .is_some_and(|e| e.visible())
            })
            .map_err(Into::into)
    }
    pub fn label(&mut self, id: impl Into<ElementId>) -> Result<Option<String>> {
        self.draw()?;
        let id = id.into();
        self.context
            .update_window(self.window, |_, window, _| {
                window.find(id).label().map(ToString::to_string)
            })
            .map_err(Into::into)
    }
    pub fn visible(&mut self, id: impl Into<ElementId>) -> Result<bool> {
        self.draw()?;
        let id = id.into();
        self.context
            .update_window(self.window, |_, window, _| {
                window.try_find(id).is_some_and(|e| e.visible())
            })
            .map_err(Into::into)
    }
    pub fn wait(&mut self, mut check: impl FnMut(&mut Self) -> Result<bool>) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            self.draw()?;
            if check(self)? {
                return Ok(());
            }
            ensure!(Instant::now() < until, "Headless UI condition timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pub fn capture_choices(&self) -> startup::CaptureChoices {
        startup::CaptureChoices::load(&self.db.with_extension("capture.json"))
    }
    pub fn audio_modes(&self) -> (Option<bool>, Option<bool>, Option<host::protocol::Phase>) {
        self.view
            .read_with(&self.context, |view, _| view.recording.audio_modes())
    }
    pub fn sensor_pid(&self, sensor: host::protocol::SensorId) -> Option<u32> {
        self.view.read_with(&self.context, |view, _| {
            view.recording.statuses.get(&sensor).and_then(|s| s.pid)
        })
    }
    pub fn phase(&self, sensor: host::protocol::SensorId) -> Option<host::protocol::Phase> {
        self.view.read_with(&self.context, |view, _| {
            view.recording.statuses.get(&sensor).map(|s| s.phase)
        })
    }
    pub fn create_context(&mut self) -> Result<()> {
        let view = self.view.clone();
        self.context.update_window(self.window, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.start_context(
                    chrono::Utc::now().timestamp_millis() - 10_000,
                    None,
                    window,
                    cx,
                )
            })
        })?;
        self.draw()
    }
    pub fn context_id(&self) -> Result<String> {
        self.view
            .read_with(&self.context, |v, _| {
                v.context_sessions.iter().next().map(|s| s.id.clone())
            })
            .context("No visible access session")
    }
    pub fn copied_context(&self) -> Option<String> {
        self.view
            .read_with(&self.context, |v, _| v.copied_context.clone())
    }
    pub fn context_manager(&self) -> Result<context::Manager> {
        context::Manager::open(&self.db)
    }
    pub fn seed_historical_note(&mut self, text: &str) -> Result<()> {
        let view = self.view.clone();
        self.context.update(|cx| {
            view.update(cx, |v, _| {
                v.recording.comment(v.span.from + 1000, text.into())
            })
        })?;
        self.draw()
    }
    pub fn comment_count(&self) -> Result<usize> {
        Ok(Store::open_view(&self.db)?.timeline_entries()?.len())
    }
    pub fn comment_visible(&mut self) -> Result<bool> {
        let entries = Store::open_view(&self.db)?.timeline_entries()?;
        let Some(entry) = entries.last() else {
            return Ok(false);
        };
        self.visible(("timeline-entry", entry.id as usize))
    }
    pub fn final_speech_visible(&mut self) -> Result<bool> {
        let utterances = Store::open_view(&self.db)?.utterances()?;
        let Some(utterance) = utterances.last() else {
            return Ok(false);
        };
        self.visible(("utterance", utterance.id as usize))
    }
    pub fn sidebar_collapsed(&self) -> bool {
        self.view
            .read_with(&self.context, |v, _| v.sidebar_collapsed)
    }
    pub fn live(&self, state: host::protocol::AudioLive) -> Result<()> {
        if self
            .phase(host::protocol::SensorId::Audio)
            .is_some_and(|phase| phase != host::protocol::Phase::Stopped)
        {
            let _: serde_json::Value = host::protocol::call(
                &self.directory.path().join("audio.sock"),
                "sensor.configure",
                serde_json::json!({"fixture_live":state}),
            )?;
            return Ok(());
        }
        let _: serde_json::Value = host::protocol::call(
            &self.directory.path().join("storage.sock"),
            "live.update",
            serde_json::json!({"key":"audio","value":state}),
        )?;
        Ok(())
    }
    pub fn transcript_count(&self) -> usize {
        self.view
            .read_with(&self.context, |v, _| v.utterances.len())
    }
    pub fn drafts(&self) -> Vec<String> {
        self.view.read_with(&self.context, |v, _| {
            v.drafts.iter().map(|d| d.text.clone()).collect()
        })
    }
    pub fn publish(&self, segment: crate::model::Segment) -> Result<()> {
        let _: serde_json::Value = host::protocol::call(
            &self.directory.path().join("storage.sock"),
            "events.publish",
            host::protocol::Durable::Utterance(segment),
        )?;
        Ok(())
    }
    pub fn publish_interruption(&self) -> Result<()> {
        let time = self
            .view
            .read_with(&self.context, |v, _| v.span.from + 60_000);
        for (source, offset, duration, text) in [
            (
                "system audio",
                0,
                24_000,
                "Please keep sharing the feedback. I really like it. The longer passage continues while the other person briefly replies.",
            ),
            ("microphone", 12_000, 1000, "Yep, perfect"),
        ] {
            let start = chrono::DateTime::from_timestamp_millis(time + offset)
                .context("Invalid fixture start")?;
            self.publish(crate::model::Segment {
                id: uuid::Uuid::new_v4(),
                source: source.into(),
                start,
                end: start + chrono::Duration::milliseconds(duration),
                text: text.into(),
            })?;
        }
        Ok(())
    }
    pub fn interruption_is_visible(&mut self) -> Result<bool> {
        self.draw()?;
        let rows = Store::open_view(&self.db)?.utterances()?;
        let Some(long) = rows.iter().find(|row| row.speaker == "Them") else {
            return Ok(false);
        };
        let Some(short) = rows.iter().find(|row| row.text == "Yep, perfect") else {
            return Ok(false);
        };
        self.context
            .update_window(self.window, |_, window, _| {
                let Some(long_node) = window.try_find(("utterance", long.id as usize)) else {
                    return false;
                };
                let Some(short_node) = window.try_find(("utterance", short.id as usize)) else {
                    return false;
                };
                let a = long_node.bounds();
                let b = short_node.bounds();
                b.top() > a.top()
                    && b.top() < a.bottom()
                    && a.right() <= b.left()
                    && window
                        .try_find(SharedString::from(format!(
                            "speech-range-microphone-{}",
                            short.time
                        )))
                        .is_some_and(|node| node.bounds().size.height > px(0.))
            })
            .map_err(Into::into)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let view = self.view.clone();
        self.context
            .update(|cx| view.update(cx, |v, _| v.recording.close()));
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            let closed = self.context.update(|cx| {
                view.update(cx, |v, _| {
                    v.recording.poll();
                    v.recording.closed()
                })
            });
            if closed {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _: Result<serde_json::Value> = host::protocol::call(
            &self.directory.path().join("control.sock"),
            "host.shutdown",
            serde_json::json!({}),
        );
        let until = Instant::now() + Duration::from_secs(5);
        while self.service.try_wait().ok().flatten().is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.service.kill();
        let _ = self.service.wait();
    }
}
