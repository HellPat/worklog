use super::effects::Effects;
use super::{
    Recorder, Span, Store, Utterance, day_extent, effects, fixture, gpui, host, minimap, recording,
};
use chrono::Datelike as _;
use gpui::{AppContext, Bounds, Context, TestAppContext, Window, point, px, size};
use std::{cell::RefCell, rc::Rc};

#[test]
fn desktop_starts_with_an_explicit_usable_window_size() {
    let options = super::desktop_window_options();
    let Some(gpui::WindowBounds::Windowed(bounds)) = options.window_bounds else {
        panic!("The desktop window lost its initial size");
    };
    assert!(
        bounds.size.width >= px(900.),
        "Initial window is too narrow"
    );
    assert!(
        bounds.size.height >= px(700.),
        "Initial window is too short"
    );
}

fn with_controls<R>(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&mut Recorder, &mut Window, &mut Context<Recorder>),
    check: impl FnOnce(&gpui::Entity<Recorder>, &mut gpui::VisualTestContext, &Rc<effects::Canned>) -> R,
) -> R {
    with_saved_controls(cx, |_| {}, prepare, check)
}
fn with_saved_controls<R>(
    cx: &mut TestAppContext,
    initialize: impl FnOnce(&Store),
    prepare: impl FnOnce(&mut Recorder, &mut Window, &mut Context<Recorder>),
    check: impl FnOnce(&gpui::Entity<Recorder>, &mut gpui::VisualTestContext, &Rc<effects::Canned>) -> R,
) -> R {
    cx.update(gpui::init);
    let directory = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let store =
        Store::open(&directory.path().join("controls.sqlite")).unwrap_or_else(|e| panic!("{e}"));
    crate::setup::complete(&store.path().with_extension("setup.json"))
        .unwrap_or_else(|e| panic!("{e}"));
    initialize(&store);
    let samples = fixture(false).unwrap_or_else(|e| panic!("{e}"));
    let span = day_extent(&samples).unwrap_or_else(|e| panic!("{e}"));
    let effects = Rc::new(effects::Canned::default());
    let dependencies = effects.clone();
    let created = Rc::new(RefCell::new(None));
    let observed = created.clone();
    let (_, visual) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            Recorder::new_with_client(
                store,
                samples,
                span,
                vec![],
                vec![],
                Some(host::Client::disconnected()),
                dependencies,
                window,
                cx,
            )
        });
        *observed.borrow_mut() = Some(view.clone());
        gpui::base::Root::new(view, window, cx)
    });
    let view = created
        .borrow_mut()
        .take()
        .unwrap_or_else(|| panic!("Missing control view"));
    visual.update(|window, cx| view.update(cx, |v, cx| prepare(v, window, cx)));
    check(&view, visual, &effects)
}

#[test]
fn native_editor_effect_uses_the_canned_os_boundary_and_reports_launch_failures() {
    let path = std::path::Path::new("/private/tmp/Worklog activity details.json");
    let (result, state) =
        crate::platform_os::with_state(Default::default(), || effects::Native.open_details(path));
    assert!(result.is_ok());
    assert_eq!(state.urls, [path.to_string_lossy().into_owned()]);
    for (state, expected) in [
        (
            crate::platform_os::State {
                opened: false,
                ..Default::default()
            },
            "Could not open default editor",
        ),
        (
            crate::platform_os::State {
                error: Some("Editor unavailable".into()),
                ..Default::default()
            },
            "Editor unavailable",
        ),
    ] {
        let (result, _) =
            crate::platform_os::with_state(state, || effects::Native.open_details(path));
        assert_eq!(
            result
                .err()
                .unwrap_or_else(|| panic!("Editor failure ignored"))
                .to_string(),
            expected
        );
    }
}

#[gpui::test]
fn inspecting_activity_reloads_full_details_and_recovers_editor_and_export_errors(
    cx: &mut TestAppContext,
) {
    with_controls(
        cx,
        |v, _, cx| {
            let event = crate::activity::ActivityPayload {
                event_id: "inspection-test".into(),
                time: chrono::Utc::now().timestamp_millis() - 1000,
                application: "Chrome".into(),
                bundle_id: "com.google.Chrome".into(),
                action: "navigation".into(),
                window: "The current page".into(),
                url: Some("https://example.test/page".into()),
                metadata: serde_json::json!({"AXChildren":[{"value":"complete original OS context"}]}),
                extra: [(
                    "unknown_OS_attribute".into(),
                    serde_json::json!({"retained":true}),
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            };
            v.switch_day(super::day_for(event.time), cx);
            v.store
                .ingest_activity(event)
                .unwrap_or_else(|e| panic!("{e}"));
            v.activities = v
                .store
                .activity_display_for_day(v.selected_day)
                .unwrap_or_else(|e| panic!("{e}"));
            assert!(v.activities[0].event.extra.is_empty());
            v.focus_timeline(super::TimelineFocus::Activity, cx);
            cx.notify();
        },
        |view, visual, effects| {
            let id = view.read_with(&visual.cx, |v, _| v.activities[0].id as usize);
            click_control(visual, ("activity-page", id));
            view.read_with(&visual.cx, |v, _| {
                assert!(v.expanded_app_visits.contains(&(id as i64)))
            });
            click_control(visual, ("activity-page", id));
            view.read_with(&visual.cx, |v, _| {
                assert!(!v.expanded_app_visits.contains(&(id as i64)))
            });
            click_control(visual, ("activity-inspect", id));
            let path = effects.details.borrow()[0].clone();
            let data: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|e| panic!("{e}")))
                    .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(
                data[0]["event"]["metadata"]["AXChildren"][0]["value"],
                "complete original OS context"
            );
            assert_eq!(data[0]["event"]["unknown_OS_attribute"]["retained"], true);
            effects.failure.replace(Some("Editor unavailable".into()));
            click_control(visual, ("activity-inspect", id));
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.activity_error.as_deref(), Some("Editor unavailable"))
            });
            click_control(visual, ("activity-inspect", id));
            view.read_with(&visual.cx, |v, _| assert!(v.activity_error.is_none()));
            let directory = path
                .parent()
                .unwrap_or_else(|| panic!("Export has no directory"));
            std::fs::remove_dir_all(directory).unwrap_or_else(|e| panic!("{e}"));
            std::fs::write(directory, b"blocked").unwrap_or_else(|e| panic!("{e}"));
            let opened = effects.details.borrow().len();
            click_control(visual, ("activity-inspect", id));
            assert_eq!(
                effects.details.borrow().len(),
                opened,
                "A failed export reached the editor"
            );
            view.read_with(&visual.cx, |v, _| assert!(v.activity_error.is_some()));
            std::fs::remove_file(directory).unwrap_or_else(|e| panic!("{e}"));
            click_control(visual, ("activity-inspect", id));
            view.read_with(&visual.cx, |v, _| assert!(v.activity_error.is_none()));
            let opened = effects.details.borrow().len();
            visual.update(|_, cx| {
                view.update(cx, |v, _| {
                    v.store
                        .connection
                        .execute("DELETE FROM activity_events", [])
                        .unwrap_or_else(|e| panic!("{e}"));
                })
            });
            click_control(visual, ("activity-inspect", id));
            assert_eq!(
                effects.details.borrow().len(),
                opened,
                "Missing stored activity opened a stale export"
            );
            view.read_with(&visual.cx, |v, _| assert!(v.activity_error.is_some()));
        },
    );
}

fn click_control(visual: &mut gpui::VisualTestContext, id: impl Into<gpui::ElementId>) {
    use gpui::test::TestWindowExt;
    let id = id.into();
    let (scope, id) = match id {
        gpui::ElementId::NamedInteger(ref name, index) if name.as_ref() == "idle-stop-option" => {
            (Some("idle-stop"), gpui::ElementId::Integer(index))
        }
        gpui::ElementId::NamedInteger(ref name, index) if name.as_ref() == "engine-option" => (
            Some("transcription-engine"),
            gpui::ElementId::Integer(index),
        ),
        gpui::ElementId::NamedInteger(ref name, index)
            if name.as_ref() == "own-activity-option" =>
        {
            (
                Some("worklog-own-activity"),
                gpui::ElementId::Integer(index),
            )
        }
        id => (None, id),
    };
    for _ in 0..8 {
        let moved = visual.update(|window, cx| {
            window.render_frame(cx);
            let target = if let Some(scope) = scope {
                window.within(scope).find(id.clone()).bounds()
            } else {
                window.find(id.clone()).bounds()
            };
            let scroll = window
                .try_find("utility-content")
                .or_else(|| window.try_find("setup-scroll"));
            let Some(scroll) = scroll else { return false };
            let bounds = scroll.bounds();
            let dy = if target.bottom() > bounds.bottom() - px(16.) {
                bounds.bottom() - px(16.) - target.bottom()
            } else if target.top() < bounds.top() + px(16.) {
                bounds.top() + px(16.) - target.top()
            } else {
                return false;
            };
            window.scroll(
                scroll
                    .path()
                    .last()
                    .cloned()
                    .unwrap_or_else(|| panic!("Scroll has no ID")),
                gpui::ScrollDelta::Pixels(point(px(0.), dy)),
                cx,
            );
            true
        });
        if !moved {
            break;
        }
    }
    visual.update(|window, cx| {
        if let Some(scope) = scope {
            window.within(scope).click(id, cx);
        } else {
            window.click(id, cx);
        }
    });
    visual.run_until_parked();
}

#[gpui::test]
fn failed_settings_saves_keep_current_values_and_retries_persist_the_changes(
    cx: &mut TestAppContext,
) {
    with_controls(
        cx,
        |v, _, cx| {
            let blocked = v.store.path().with_file_name("not-a-directory");
            std::fs::write(&blocked, b"blocked").unwrap_or_else(|e| panic!("{e}"));
            v.startup_path = blocked.join("startup.json");
            v.audio_settings_path = blocked.join("audio.json");
            v.activity_settings_path = blocked.join("activity.json");
            v.navigation.open_settings();
            cx.notify();
        },
        |view, visual, _| {
            click_control(visual, "record-on-launch");
            view.read_with(&visual.cx, |v, _| {
                assert!(!v.startup.record_on_launch);
                assert!(v.startup_error.is_some());
            });
            click_control(visual, ("idle-stop-option", 2usize));
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.startup.stop_after_minutes, None)
            });
            click_control(visual, ("engine-option", 1usize));
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.engine, 0);
                assert!(!v.status.is_empty());
            });
            click_control(visual, ("own-activity-option", 2usize));
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.own_activity, crate::activity::OwnActivity::Hidden);
                assert!(v.activity_error.is_some());
            });
            visual.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.startup_path = v.store.path().with_extension("startup.json");
                    v.audio_settings_path = v.store.path().with_extension("audio.json");
                    v.activity_settings_path = v.store.path().with_extension("activity.json");
                    cx.notify();
                })
            });
            click_control(visual, "record-on-launch");
            click_control(visual, ("idle-stop-option", 2usize));
            click_control(visual, ("engine-option", 1usize));
            click_control(visual, ("own-activity-option", 2usize));
            view.read_with(&visual.cx, |v, _| {
                assert!(v.startup.record_on_launch);
                assert_eq!(v.startup.stop_after_minutes, Some(30));
                assert!(v.startup_error.is_none());
                assert_eq!(v.engine, 1);
                assert!(v.status.is_empty());
                assert_eq!(v.own_activity, crate::activity::OwnActivity::Visible);
                assert!(v.activity_error.is_none());
                assert!(crate::startup::Options::load(&v.startup_path).record_on_launch);
                assert_eq!(
                    crate::audio_settings::AudioSettings::load(&v.audio_settings_path).model,
                    crate::local_audio::ModelChoice::Nemotron
                );
                assert_eq!(
                    crate::activity::OwnActivity::load(&v.activity_settings_path),
                    crate::activity::OwnActivity::Visible
                );
            });
        },
    );
}

#[gpui::test]
fn context_prompt_copies_without_a_running_api(cx: &mut TestAppContext) {
    with_controls(
        cx,
        |v, window, cx| {
            v.start_context(
                chrono::Utc::now().timestamp_millis() - 1000,
                None,
                window,
                cx,
            );
        },
        |view, visual, _| {
            let id = view.read_with(&visual.cx, |v, _| v.context_sessions[0].id.clone());
            click_control(visual, format!("copy-context-{id}"));
            let copied = visual
                .read(|cx| cx.read_from_clipboard().and_then(|i| i.text()))
                .expect("Prompt copied");
            assert!(copied.contains(&format!("--session '{id}'")));
            assert!(!copied.contains("--api-key"));
            assert!(!copied.contains("--server"));
            view.read_with(&visual.cx, |v, _| assert!(v.context_error.is_none()));
        },
    );
}

#[gpui::test]
fn setup_write_failure_keeps_the_setup_open_until_the_user_retries(cx: &mut TestAppContext) {
    with_controls(
        cx,
        |v, _, cx| {
            let blocked = v.store.path().with_file_name("setup-blocked");
            std::fs::write(&blocked, b"blocked").unwrap_or_else(|e| panic!("{e}"));
            v.setup_path = blocked.join("setup.json");
            v.navigation.open_setup();
            cx.notify();
        },
        |view, visual, _| {
            click_control(visual, "setup-start");
            view.read_with(&visual.cx, |v, _| {
                assert!(v.navigation.is_setup());
                assert!(!v.status.is_empty());
            });
            visual.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.setup_path = v.store.path().with_extension("setup.json");
                    cx.notify();
                })
            });
            click_control(visual, "setup-settings");
            view.read_with(&visual.cx, |v, _| {
                assert!(v.navigation.is_settings());
                assert!(v.status.is_empty());
                assert!(crate::setup::completed(&v.setup_path));
            });
            click_control(visual, "settings-done");
            view.read_with(&visual.cx, |v, _| assert!(!v.navigation.is_settings()));
        },
    );
}

#[gpui::test]
fn capture_errors_expose_details_settings_and_failed_sensor_selection(cx: &mut TestAppContext) {
    use gpui::test::{TestQueryExt, TestWindowExt};
    with_controls(
        cx,
        |v, _, cx| {
            v.capture_problem = Some(recording::CaptureProblem::from_error(
                "microphone: Selected input disconnected",
            ));
            cx.notify();
        },
        |view, visual, _| {
            click_control(visual, "capture-error-details");
            view.read_with(&visual.cx, |v, _| assert!(v.show_capture_details));
            let hide = visual.update(|window, cx| {
                window.render_frame(cx);
                window.find_by_label("Hide details").bounds().center()
            });
            visual.simulate_click(hide, gpui::Modifiers::default());
            view.read_with(&visual.cx, |v, _| assert!(!v.show_capture_details));
            click_control(visual, "capture-error-settings");
            view.read_with(&visual.cx, |v, _| assert!(v.navigation.is_settings()));
            click_control(visual, "settings-done");
            // A failed independent start must not claim the sensor is running.
            visual.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.recording.statuses.insert(
                        host::protocol::SensorId::Activity,
                        host::protocol::Status {
                            phase: host::protocol::Phase::Running,
                            ..Default::default()
                        },
                    );
                    cx.notify();
                })
            });
            click_control(visual, "sensor-audio");
            view.read_with(&visual.cx, |v, _| {
                assert!(v.status.contains("closed channel"), "{}", v.status);
                assert!(
                    !v.recording.audio_running(),
                    "Failed start was presented as active audio"
                );
            });
        },
    );
}

#[gpui::test]
fn minimap_alt_navigation_context_comments_and_back_to_live_use_rendered_controls(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, _, cx| {
            let base = chrono::Utc::now().timestamp_millis() - 60_000;
            v.switch_day(super::day_for(base), cx);
            v.utterances = (0..40)
                .map(|index| Utterance {
                    id: index + 1,
                    time: base + index * 500,
                    speaker: "Me".into(),
                    text: format!("Passage {index}. Some spoken words that fill the timeline."),
                })
                .collect();
            cx.notify();
        },
        |view, visual, effects| {
            let frame = |visual: &mut gpui::VisualTestContext| {
                visual.update(|window, cx| {
                    let callbacks = std::mem::take(&mut *effects.frames.borrow_mut());
                    for callback in callbacks {
                        callback(window, cx);
                    }
                    window.render_frame(cx);
                });
                visual.run_until_parked();
            };
            for _ in 0..3 {
                frame(visual);
            }
            let position = visual.update(|window, _| window.find("day-minimap").bounds().center());
            let old_offset = view.read_with(&visual.cx, |v, _| v.scroll.offset().y);
            let modifiers = gpui::Modifiers {
                alt: true,
                ..Default::default()
            };
            visual.simulate_mouse_down(position, gpui::MouseButton::Left, modifiers);
            view.read_with(&visual.cx, |v, _| assert!(v.minimap_scrolling));
            visual.simulate_mouse_move(
                position + point(px(0.), px(8.)),
                Some(gpui::MouseButton::Left),
                modifiers,
            );
            visual.simulate_mouse_up(position, gpui::MouseButton::Left, modifiers);
            visual.update(|_, cx| view.update(cx, |v, cx| v.tick(cx)));
            view.read_with(&visual.cx, |v, _| {
                assert!(!v.minimap_scrolling);
                assert!(v.selection.is_none());
                assert!(!v.scroll_to_live);
                assert_ne!(v.scroll.offset().y, old_offset);
                assert!(!v.at_live_edge);
            });
            visual.simulate_mouse_down(position, gpui::MouseButton::Right, Default::default());
            visual.simulate_mouse_up(position, gpui::MouseButton::Right, Default::default());
            view.read_with(&visual.cx, |v, _| assert!(v.time_menu.is_some()));
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("comment-at-time").is_none());
                assert!(window.try_find("range-at-time").is_some());
                view.update(cx, |v, cx| {
                    v.time_menu = None;
                    cx.notify();
                });
            });
            click_control(visual, "live");
            for _ in 0..2 {
                frame(visual);
            }
            view.read_with(&visual.cx, |v, _| {
                assert!(v.at_live_edge);
                assert!(v.selection.is_none());
                assert!(
                    (v.scroll.offset().y + v.scroll.max_offset().y)
                        .as_f32()
                        .abs()
                        <= 1.
                );
            });
        },
    );
}

#[gpui::test]
fn inserting_a_timeline_row_preserves_the_readers_visible_anchor(cx: &mut TestAppContext) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, _, cx| {
            let base = chrono::Utc::now().timestamp_millis() - 60_000;
            v.switch_day(super::day_for(base), cx);
            v.utterances = (0..60)
                .map(|index| Utterance {
                    id: index + 1,
                    time: base + index * 500,
                    speaker: if index % 2 == 0 { "Me" } else { "Them" }.into(),
                    text: format!("Passage {index}. A complete sentence in the conversation."),
                })
                .collect();
            cx.notify();
        },
        |view, visual, effects| {
            for _ in 0..3 {
                visual.update(|window, cx| {
                    let callbacks = std::mem::take(&mut *effects.frames.borrow_mut());
                    for callback in callbacks {
                        callback(window, cx);
                    }
                    window.render_frame(cx);
                });
                visual.run_until_parked();
            }
            let (time, before_y, before_scroll) = view.read_with(&visual.cx, |v, _| {
                let time = v.utterances[55].time;
                let y = v
                    .row_anchors
                    .borrow()
                    .get(&time)
                    .unwrap_or_else(|| panic!("Missing rendered anchor"))
                    .origin
                    .y;
                (time, y, v.scroll.offset().y)
            });
            visual.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.annotation_anchor = Some((time, before_y));
                    v.scroll_to_live = false;
                    v.utterances.push(Utterance {
                        id: 1000,
                        time: time - 1,
                        speaker: "Them".into(),
                        text: "A late final passage added before the message being read. "
                            .repeat(10),
                    });
                    v.utterances.sort_by_key(|u| u.time);
                    cx.notify();
                })
            });
            for _ in 0..3 {
                visual.update(|window, cx| {
                    let callbacks = std::mem::take(&mut *effects.frames.borrow_mut());
                    for callback in callbacks {
                        callback(window, cx);
                    }
                    window.render_frame(cx);
                });
                visual.run_until_parked();
            }
            view.read_with(&visual.cx, |v, _| {
                let anchors = v.row_anchors.borrow();
                let after = anchors
                    .get(&time)
                    .unwrap_or_else(|| panic!("Lost rendered anchor"))
                    .origin
                    .y;
                assert!(
                    (after - before_y).as_f32().abs() <= 1.,
                    "The anchored passage moved from {before_y:?} to {after:?}"
                );
                assert_ne!(
                    v.scroll.offset().y,
                    before_scroll,
                    "Insertion did not compensate the scroll offset"
                );
                assert!(v.annotation_anchor.is_none());
            });
            // A pending compensation must not move the next day if its old
            // target disappears before the frame callback runs.
            visual.update(|window, cx| {
                view.update(cx, |v, cx| {
                    v.annotation_anchor = Some((time, before_y));
                    v.scroll_to_live = false;
                    cx.notify();
                });
                window.render_frame(cx);
                view.update(cx, |v, cx| {
                    v.switch_day(v.selected_day - chrono::Duration::days(1), cx);
                });
                let before = view.read(cx).scroll.offset();
                let callbacks = std::mem::take(&mut *effects.frames.borrow_mut());
                assert!(!callbacks.is_empty());
                for callback in callbacks {
                    callback(window, cx);
                }
                assert_eq!(view.read(cx).scroll.offset(), before);
                assert!(view.read(cx).annotation_anchor.is_none());
            });
        },
    );
}

// Unit-level view tests keep the host channel deliberately disconnected. The
// Cucumber suite independently exercises successful IPC with real services.
fn probe<R>(
    cx: &mut TestAppContext,
    check: impl FnOnce(&mut Recorder, &mut Window, &mut Context<Recorder>) -> R,
) -> R {
    probe_client(cx, host::Client::disconnected(), check)
}

#[gpui::test]
fn idle_stop_runs_from_the_gui_but_all_day_recording_and_live_speech_keep_capture_active(
    cx: &mut TestAppContext,
) {
    use crate::host::protocol::{AudioLive, Phase};
    for (limit, speech, stops) in [
        (Some(15), false, true),
        (Some(15), true, false),
        (None, false, false),
    ] {
        let (client, stream) = host::Client::canned();
        crate::platform_os::with_state(
            crate::platform_os::State {
                idle_seconds: 960.,
                ..Default::default()
            },
            || {
                probe_client(cx, client, |v, _, cx| {
                    stream
                        .status(Phase::Running, Phase::Stopped)
                        .unwrap_or_else(|e| panic!("{e}"));
                    stream
                        .live(AudioLive {
                            phase: Phase::Running,
                            active: speech,
                            ..Default::default()
                        })
                        .unwrap_or_else(|e| panic!("{e}"));
                    v.poll_recording(cx);
                    v.startup.stop_after_minutes = limit;
                    v.idle_timer =
                        crate::startup::elapsed_timer(std::time::Duration::from_secs(960));
                    v.tick(cx);
                    assert_eq!(v.recording.is_finishing(), stops);
                    assert_eq!(v.recording.is_running(), !stops);
                    if stops {
                        assert_eq!(v.status, "Finishing capture…");
                    }
                });
            },
        );
    }
}

#[gpui::test]
fn native_auto_start_uses_os_permission_status_and_runs_once(cx: &mut TestAppContext) {
    use crate::host::protocol::Phase;
    for allowed in [true, false] {
        let (client, _stream) = host::Client::canned();
        crate::platform_os::with_state(
            crate::platform_os::State {
                microphone: if allowed { 3 } else { 2 },
                ..Default::default()
            },
            || {
                probe_client(cx, client, |v, _, cx| {
                    v.headless = false;
                    v.auto_start_pending = true;
                    v.tick(cx);
                    assert!(!v.auto_start_pending);
                    assert_eq!(v.navigation.is_setup(), !allowed);
                    if allowed {
                        assert!(v.recording.is_starting());
                        assert_eq!(
                            v.recording.statuses[&host::protocol::SensorId::Audio].phase,
                            Phase::Starting
                        );
                    } else {
                        assert!(!v.recording.is_running());
                    }
                });
            },
        );
    }
}

#[gpui::test]
fn native_shutdown_sends_one_close_and_waits_for_host_acknowledgement(cx: &mut TestAppContext) {
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| {
        v.headless = false;
        assert!(!crate::shutdown::exit_allowed());
        v.shutdown.finish();
        v.tick(cx);
        assert_eq!(stream.close_requests(), 1);
        assert!(!crate::shutdown::exit_allowed());
        v.tick(cx);
        assert_eq!(stream.close_requests(), 0);
        stream.closed().unwrap_or_else(|e| panic!("{e}"));
        v.tick(cx);
        assert!(v.recording.closed());
        assert!(crate::shutdown::exit_allowed());
    });
}

#[gpui::test]
fn termination_signal_drives_gui_shutdown_without_a_confirmation_dialog(cx: &mut TestAppContext) {
    const CASE: &str = "WORKLOG_GUI_SIGNAL_CASE";
    if std::env::var_os(CASE).is_none() {
        let test = format!(
            "{}::termination_signal_drives_gui_shutdown_without_a_confirmation_dialog",
            module_path!()
                .split_once("::")
                .unwrap_or_else(|| panic!("Missing test module"))
                .1
        );
        let output =
            std::process::Command::new(std::env::current_exe().unwrap_or_else(|e| panic!("{e}")))
                .args(["--exact", &test, "--nocapture"])
                .env(CASE, "1")
                .env("WORKLOG_MUTE_CUES", "1")
                .output()
                .unwrap_or_else(|e| panic!("{e}"));
        assert!(
            output.status.success(),
            "Signal GUI child: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    crate::shutdown::install_signals().unwrap_or_else(|e| panic!("{e}"));
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| {
        v.headless = false;
        let status = std::process::Command::new("/bin/kill")
            .args(["-TERM", &std::process::id().to_string()])
            .status()
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(status.success());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !crate::shutdown::requested() {
            assert!(
                std::time::Instant::now() < deadline,
                "Termination handler did not observe SIGTERM"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        v.tick(cx);
        assert!(v.shutdown.is_finishing());
        assert!(!v.shutdown_dialog);
        assert!(!crate::shutdown::exit_allowed());
        stream.acknowledge_stop().unwrap_or_else(|e| panic!("{e}"));
        v.tick(cx);
        assert_eq!(stream.close_requests(), 1);
        stream.closed().unwrap_or_else(|e| panic!("{e}"));
        v.tick(cx);
        assert!(crate::shutdown::exit_allowed());
    });
}

#[gpui::test]
fn reopening_saved_timeline_content_keeps_range_anchors_and_the_central_plus_usable(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, _, cx| {
            let base = chrono::Utc::now().timestamp_millis() - 20_000;
            for index in 0..3 {
                v.store
                    .ingest_segment(&crate::model::Segment {
                        id: uuid::Uuid::new_v4(),
                        source: if index == 1 {
                            "system audio"
                        } else {
                            "microphone"
                        }
                        .into(),
                        start: chrono::DateTime::from_timestamp_millis(base + index * 4000)
                            .unwrap_or_else(|| panic!("Invalid test time")),
                        end: chrono::DateTime::from_timestamp_millis(base + index * 4000 + 3000)
                            .unwrap_or_else(|| panic!("Invalid test time")),
                        text: format!("Saved passage {index}"),
                    })
                    .unwrap_or_else(|e| panic!("{e}"));
            }
            v.store
                .save(&crate::Note {
                    span: Span {
                        from: base,
                        to: base + 8000,
                    },
                    label: "Earlier saved range".into(),
                    body: "Keep old data readable".into(),
                })
                .unwrap_or_else(|e| panic!("{e}"));
            v.store
                .add_comment_once("saved-comment", base + 2000, "A saved comment")
                .unwrap_or_else(|e| panic!("{e}"));
            v.recorded_activity = v
                .store
                .recorded_activity()
                .unwrap_or_else(|e| panic!("{e}"));
            v.switch_day(super::day_for(base), cx);
        },
        |view, visual, effects| {
            for _ in 0..3 {
                visual.update(|window, cx| {
                    let callbacks = std::mem::take(&mut *effects.frames.borrow_mut());
                    for callback in callbacks {
                        callback(window, cx);
                    }
                    window.render_frame(cx);
                });
                visual.run_until_parked();
            }
            let track = view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.utterances.len(), 3);
                assert_eq!(v.entries.len(), 1);
                assert_eq!(v.entries[0].body, "A saved comment");
                assert_eq!(v.notes.len(), 1);
                let points = v
                    .row_anchors
                    .borrow()
                    .iter()
                    .map(|(time, bounds)| (*time, bounds.origin.y.as_f32() + 16.))
                    .collect::<Vec<_>>();
                let start = super::timeline_y_at(&points, v.notes[0].span.from)
                    .unwrap_or_else(|| panic!("Missing range start"));
                let end = super::timeline_y_at(&points, v.notes[0].span.to)
                    .unwrap_or_else(|| panic!("Missing range end"));
                assert!(end > start, "Saved range endpoints collapsed on the ruler");
                v.track_bounds.get()
            });
            visual.simulate_mouse_move(track.center(), None, Default::default());
            let plus = visual.update(|window, cx| {
                window.render_frame(cx);
                window.find("timeline-plus").bounds().center()
            });
            visual.simulate_mouse_down(plus, gpui::MouseButton::Left, Default::default());
            view.read_with(&visual.cx, |v, _| {
                assert!(
                    v.drag
                        .as_ref()
                        .is_none_or(|(gesture, _)| !gesture.is_marking()),
                    "Pressing plus marked a range before any movement"
                );
                assert!(v.selection.is_none());
            });
            visual.simulate_mouse_up(plus, gpui::MouseButton::Left, Default::default());
            view.read_with(&visual.cx, |v, _| assert!(v.time_menu.is_some()));
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(
                    v.time_menu.as_ref().map(|(_, position)| position.x),
                    Some(v.track_bounds.get().left()),
                    "The plus click handler was replaced by the track fallback"
                )
            });
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("comment-at-time").is_none());
                assert!(window.try_find("range-at-time").is_some());
            });
        },
    );
}

#[test]
fn desktop_data_is_loaded_off_thread_after_bootstrap_and_preserves_saved_content()
-> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("startup.sqlite");
    let ui_thread = std::thread::current().id();
    let data = super::load_desktop(path.clone(), move |path| {
        assert_ne!(
            std::thread::current().id(),
            ui_thread,
            "Database initialization ran on the UI thread"
        );
        let store = Store::open(path)?;
        store.connection.execute(
            "INSERT INTO utterances(time,speaker,text) VALUES(1000,'Me','Saved words')",
            [],
        )?;
        store.save(&crate::Note {
            span: Span {
                from: 500,
                to: 2000,
            },
            label: "Earlier range".into(),
            body: "Saved context".into(),
        })?;
        Ok(())
    })?;
    assert_eq!(data.store.path(), path);
    assert_eq!(data.utterances.len(), 1);
    assert_eq!(data.utterances[0].text, "Saved words");
    assert_eq!(data.notes.len(), 1);
    assert_eq!(data.notes[0].body, "Saved context");
    assert!(!data.samples.is_empty());
    assert!(data.span.to > data.span.from);
    assert_eq!(data.store.utterances()?.len(), 1);
    Ok(())
}

#[test]
fn desktop_data_loading_propagates_bootstrap_database_and_worker_failures() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("missing.sqlite");
    let error = super::load_desktop(path.clone(), |_| anyhow::bail!("Host unavailable"))
        .err()
        .unwrap_or_else(|| panic!("Bootstrap failure was ignored"));
    assert_eq!(error.to_string(), "Host unavailable");
    assert!(!path.exists());
    assert!(super::load_desktop(path.clone(), |_| Ok(())).is_err());
    for table in ["utterances", "notes"] {
        let path = directory.path().join(format!("missing-{table}.sqlite"));
        let error = super::load_desktop(path, move |path| {
            let store = Store::open(path)?;
            store
                .connection
                .execute_batch(&format!("DROP TABLE {table}"))?;
            Ok(())
        })
        .err()
        .unwrap_or_else(|| panic!("Unreadable saved {table} was ignored"));
        assert!(error.to_string().contains(table), "{error:#}");
    }
    let error = super::load_desktop(path, |_| panic!("Canned bootstrap panic"))
        .err()
        .unwrap_or_else(|| panic!("Worker panic was ignored"));
    assert!(
        error
            .downcast_ref::<tokio::task::JoinError>()
            .is_some_and(|e| e.is_panic())
    );
    Ok(())
}

#[test]
fn desktop_entry_reports_environment_and_host_failures_before_opening_a_window()
-> anyhow::Result<()> {
    const CASE: &str = "WORKLOG_GUI_BOOT_ERROR_CASE";
    if let Ok(case) = std::env::var(CASE) {
        let error = super::run()
            .err()
            .unwrap_or_else(|| panic!("Invalid desktop environment launched successfully"));
        if case == "missing-home" {
            assert_eq!(error.to_string(), "HOME missing");
        }
        if case == "host-path" {
            let home = std::path::PathBuf::from(
                std::env::var_os("HOME").unwrap_or_else(|| panic!("Missing isolated HOME")),
            );
            assert!(home.join("Library/Application Support/worklog").is_dir());
            assert!(
                !home
                    .join("Library/Application Support/worklog/worklog.sqlite")
                    .exists()
            );
        }
        assert!(!error.to_string().is_empty());
        return Ok(());
    }
    let test = format!(
        "{}::desktop_entry_reports_environment_and_host_failures_before_opening_a_window",
        module_path!()
            .split_once("::")
            .unwrap_or_else(|| panic!("Missing test module"))
            .1
    );
    for case in ["missing-home", "home-path", "override-path", "host-path"] {
        let directory = tempfile::tempdir()?;
        let home = directory.path().join("home");
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .args(["--exact", &test, "--nocapture"])
            .env(CASE, case)
            .env("HOME", &home)
            .env_remove("WORKLOG_DB")
            .env_remove("WORKLOG_AUDIO_FIXTURE");
        match case {
            "missing-home" => {
                command.env_remove("HOME");
            }
            "home-path" => {
                std::fs::write(&home, b"Not a directory")?;
            }
            "override-path" => {
                command.env("WORKLOG_DB", directory.path().join("missing/db.sqlite"));
            }
            "host-path" => {
                std::fs::create_dir_all(home.join("Library/Caches"))?;
                std::fs::write(home.join("Library/Caches/worklog"), b"Not a directory")?;
            }
            _ => unreachable!(),
        }
        let output = command.output()?;
        anyhow::ensure!(
            output.status.success(),
            "Desktop case {case}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[gpui::test]
fn desktop_launcher_opens_the_real_root_and_handles_quit_guard_failure(cx: &mut TestAppContext) {
    use gpui::test::TestWindowExt;
    for install_result in [1, 0] {
        let directory = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = directory.path().join("launch.sqlite");
        let store = Store::open(&path).unwrap_or_else(|e| panic!("{e}"));
        crate::setup::complete(&path.with_extension("setup.json"))
            .unwrap_or_else(|e| panic!("{e}"));
        let samples = fixture(false).unwrap_or_else(|e| panic!("{e}"));
        let span = day_extent(&samples).unwrap_or_else(|e| panic!("{e}"));
        let data = super::DesktopData {
            store,
            samples,
            span,
            utterances: vec![],
            notes: vec![],
        };
        let effects = Rc::new(effects::Canned::default());
        crate::shutdown::with_install_result(install_result, || {
            super::launch_desktop(data, effects.clone(), |initialize| cx.update(initialize));
        });
        let windows = cx.read(|cx| cx.windows());
        if install_result != 0 {
            assert!(windows.is_empty(), "A window opened without a quit guard");
            assert!(effects.calls.borrow().is_empty());
        } else {
            assert_eq!(windows.len(), 1);
            assert_eq!(
                &*effects.calls.borrow(),
                &["devices:false", "devices:true", "connect"]
            );
            cx.update_window(windows[0], |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window.find("record-control").label(),
                    Some("Start all sensors")
                );
                window.remove_window();
            })
            .unwrap_or_else(|e| panic!("{e}"));
            cx.run_until_parked();
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(80));
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn desktop_mode_initializes_dependencies_and_timer_projects_host_updates(cx: &mut TestAppContext) {
    use crate::{audio_settings::AudioSettings, host::protocol::Phase};
    use gpui::component::select::SelectEvent;
    use std::time::Duration;
    for unavailable_devices in [false, true] {
        cx.update(gpui::init);
        let directory = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = directory.path().join("desktop.sqlite");
        let store = Store::open(&path).unwrap_or_else(|e| panic!("{e}"));
        crate::setup::complete(&path.with_extension("setup.json"))
            .unwrap_or_else(|e| panic!("{e}"));
        AudioSettings {
            retain_audio: true,
            transcribe: true,
            input: "Disconnected microphone".into(),
            output: "Disconnected output".into(),
            ..Default::default()
        }
        .save(&path.with_extension("audio.json"))
        .unwrap_or_else(|e| panic!("{e}"));
        let (client, stream) = host::Client::canned();
        let effects = Rc::new(effects::Canned::default());
        if unavailable_devices {
            effects
                .failure
                .replace(Some("Device inventory unavailable".into()));
        }
        effects.client.replace(Some(client));
        effects.login.set(1);
        let dependencies = effects.clone();
        let samples = fixture(false).unwrap_or_else(|e| panic!("{e}"));
        let span = day_extent(&samples).unwrap_or_else(|e| panic!("{e}"));
        let created = Rc::new(RefCell::new(None));
        let observed = created.clone();
        let (_, visual) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                Recorder::new_with_client(
                    store,
                    samples,
                    span,
                    vec![],
                    vec![],
                    None,
                    dependencies,
                    window,
                    cx,
                )
            });
            *observed.borrow_mut() = Some(view.clone());
            gpui::base::Root::new(view, window, cx)
        });
        let view = created
            .borrow_mut()
            .take()
            .unwrap_or_else(|| panic!("Missing desktop view"));
        visual.update(|_, cx| {
            view.update(cx, |v, cx| {
                assert!(!v.headless);
                assert!(v.tray.is_some());
                assert_eq!(v.login_status, 1);
                assert_eq!(
                    v.input_device
                        .read(cx)
                        .selected_value()
                        .map(ToString::to_string)
                        .as_deref(),
                    Some("Disconnected microphone")
                );
                assert_eq!(
                    v.output_device
                        .read(cx)
                        .selected_value()
                        .map(ToString::to_string)
                        .as_deref(),
                    Some("Disconnected output")
                );
            })
        });
        assert_eq!(
            &*effects.calls.borrow(),
            &["devices:false", "devices:true", "connect"]
        );
        visual.run_until_parked();
        stream
            .status(Phase::Running, Phase::Running)
            .unwrap_or_else(|e| panic!("{e}"));
        stream
            .live(crate::host::protocol::AudioLive {
                phase: Phase::Running,
                levels: [0.2; 5],
                input: 0.2,
                active: true,
                ..Default::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        visual
            .background_executor
            .advance_clock(Duration::from_millis(80));
        visual.run_until_parked();
        visual.update(|_, cx| {
            view.update(cx, |v, _| {
                assert!(
                    v.recording.is_running(),
                    "The desktop timer did not consume the host state"
                );
                assert_eq!(v.recording.button_state(), recording::ButtonState::OnAir);
            })
        });
        assert!(effects.calls.borrow().iter().any(|s| s == "on-air"));
        effects.login.set(2);
        visual.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.navigation.open_settings();
                v.login_checked = std::time::Instant::now() - Duration::from_secs(2);
                // Invalidating a dropdown still persists the OS default in desktop mode.
                v.output_device.update(cx, |select, cx| {
                    select.set_selected_index(None, window, cx);
                    cx.emit(SelectEvent::Confirm(None));
                });
            })
        });
        visual
            .background_executor
            .advance_clock(Duration::from_millis(80));
        visual.run_until_parked();
        visual.update(|_, cx| {
            view.update(cx, |v, _| {
                assert_eq!(v.login_status, 2);
            })
        });
        assert!(
            effects
                .calls
                .borrow()
                .iter()
                .any(|s| s == "poll-permissions")
        );
        let saved = AudioSettings::load(&path.with_extension("audio.json"));
        assert_eq!(saved.output, crate::audio_settings::SYSTEM_DEFAULT);
        let sent = stream.configurations();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].output, saved.output);
        crate::shutdown::request_quit();
        visual
            .background_executor
            .advance_clock(Duration::from_millis(80));
        visual.run_until_parked();
        view.read_with(&visual.cx, |v, _| {
            assert!(v.shutdown_dialog);
            assert!(
                v.recording.is_running(),
                "Quit confirmation stopped capture before consent"
            );
        });
        click_control(visual, "cancel-close");
        view.read_with(&visual.cx, |v, _| {
            assert!(!v.shutdown_dialog);
            assert!(v.recording.is_running());
        });
        // Removing the root drops its weak owner; the polling task must exit.
        visual.update(|window, _| window.remove_window());
        drop(view);
        visual
            .background_executor
            .advance_clock(Duration::from_millis(80));
        visual.run_until_parked();
    }
}
fn probe_client<R>(
    cx: &mut TestAppContext,
    client: host::Client,
    check: impl FnOnce(&mut Recorder, &mut Window, &mut Context<Recorder>) -> R,
) -> R {
    probe_steps(cx, client, check, |_, _, _| {})
}
fn probe_steps<R>(
    cx: &mut TestAppContext,
    client: host::Client,
    check: impl FnOnce(&mut Recorder, &mut Window, &mut Context<Recorder>) -> R,
    after_events: impl FnOnce(&mut Recorder, &mut Window, &mut Context<Recorder>),
) -> R {
    cx.update(gpui::init);
    let directory = tempfile::tempdir().unwrap_or_else(|e| panic!("Unit directory: {e}"));
    let store = Store::open(&directory.path().join("unit.sqlite"))
        .unwrap_or_else(|e| panic!("Unit database: {e}"));
    crate::setup::complete(&store.path().with_extension("setup.json"))
        .unwrap_or_else(|e| panic!("Unit setup state: {e}"));
    let samples = fixture(false).unwrap_or_else(|e| panic!("Unit samples: {e}"));
    let span = day_extent(&samples).unwrap_or_else(|e| panic!("Unit day: {e}"));
    let created = Rc::new(RefCell::new(None));
    let observed = created.clone();
    let (_, visual) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            Recorder::new_with_client(
                store,
                samples,
                span,
                vec![],
                vec![],
                Some(client),
                Rc::new(effects::Canned::default()),
                window,
                cx,
            )
        });
        *observed.borrow_mut() = Some(view.clone());
        gpui::base::Root::new(view, window, cx)
    });
    let view = created
        .borrow()
        .clone()
        .unwrap_or_else(|| panic!("Missing unit view"));
    let result = visual.update(|window, cx| view.update(cx, |v, cx| check(v, window, cx)));
    visual.update(|window, cx| view.update(cx, |v, cx| after_events(v, window, cx)));
    visual.update(|window, cx| {
        let _ = window.draw(cx);
    });
    result
}

#[gpui::test]
fn changing_devices_during_capture_persists_preferences_and_sends_configuration(
    cx: &mut TestAppContext,
) {
    use crate::host::protocol::Phase;
    use gpui::component::select::SelectEvent;
    let (client, stream) = host::Client::canned();
    probe_steps(
        cx,
        client,
        |v, window, cx| {
            stream
                .status(Phase::Running, Phase::Stopped)
                .unwrap_or_else(|e| panic!("{e}"));
            v.poll_recording(cx);
            v.permissions.system_audio = crate::setup::AudioCheck::Verified;
            for device in [&v.input_device, &v.output_device] {
                device.update(cx, |select, cx| {
                    select.set_selected_index(None, window, cx);
                    cx.emit(SelectEvent::Confirm(None));
                });
            }
        },
        |v, _, _| {
            let saved = crate::audio_settings::AudioSettings::load(&v.audio_settings_path);
            assert_eq!(saved.input, crate::audio_settings::SYSTEM_DEFAULT);
            assert_eq!(saved.output, crate::audio_settings::SYSTEM_DEFAULT);
            let sent = stream.configurations();
            assert_eq!(sent.len(), 2);
            assert!(
                sent.iter()
                    .all(|s| s.input == saved.input && s.output == saved.output)
            );
            assert_eq!(v.permissions.system_audio, crate::setup::AudioCheck::Idle);
            assert_eq!(v.status, "Switching audio device…");
        },
    );
}

#[gpui::test]
fn device_preference_write_failures_are_visible(cx: &mut TestAppContext) {
    use gpui::component::select::SelectEvent;
    probe_steps(
        cx,
        host::Client::disconnected(),
        |v, _, cx| {
            v.audio_settings_path = v.store.path().with_file_name("missing/audio.json");
            v.input_device
                .update(cx, |_, cx| cx.emit(SelectEvent::Confirm(None)));
        },
        |v, _, _| {
            assert!(!v.status.is_empty());
            assert!(!v.audio_settings_path.exists());
        },
    );
}

#[gpui::test]
fn missing_transcript_metadata_surfaces_a_storage_error(cx: &mut TestAppContext) {
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| -> anyhow::Result<()> {
        v.store
            .connection
            .execute_batch("DROP TABLE transcript_audio")?;
        let now = chrono::Utc::now();
        stream.event(crate::host::client::Event::Transcript(
            crate::model::Segment {
                id: uuid::Uuid::new_v4(),
                source: "microphone".into(),
                start: now,
                end: now,
                text: "Stored words".into(),
            },
        ))?;
        v.poll_recording(cx);
        assert!(v.status.contains("transcript_audio"), "{}", v.status);
        assert!(v.utterances.is_empty());
        Ok(())
    })
    .unwrap_or_else(|e| panic!("{e:#}"));
}

#[gpui::test]
fn access_storage_failure_is_reported_by_polling_and_explicit_refresh(cx: &mut TestAppContext) {
    probe(cx, |v, _, cx| -> anyhow::Result<()> {
        v.store
            .connection
            .execute_batch("DROP TABLE context_sessions")?;
        v.context_poll = std::time::Instant::now() - std::time::Duration::from_secs(2);
        v.tick(cx);
        let first = v.context_error.clone();
        assert!(
            first
                .as_deref()
                .is_some_and(|s| s.contains("context_sessions"))
        );
        v.context_poll = std::time::Instant::now() - std::time::Duration::from_secs(2);
        v.tick(cx);
        assert_eq!(v.context_error, first);
        v.context_error = None;
        v.refresh_context(cx);
        assert_eq!(v.context_error, first);
        Ok(())
    })
    .unwrap_or_else(|e| panic!("{e:#}"));
}

#[gpui::test]
fn ticks_expire_the_minimap_preview_and_refresh_the_calendar_day(cx: &mut TestAppContext) {
    probe(cx, |v, _, cx| {
        let today = v.calendar_today;
        v.calendar_today -= chrono::Duration::days(1);
        v.hover_minimap = Some((v.span.from, 50.));
        v.lens_hover.rail(
            false,
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        );
        v.tick(cx);
        assert_eq!(v.calendar_today, today);
        assert!(v.hover_minimap.is_none());
    });
}

#[gpui::test]
fn activity_permission_and_errors_are_projected_without_duplicating_raw_events(
    cx: &mut TestAppContext,
) {
    use crate::{
        activity::{ActivityPayload, Capture, CaptureMessage},
        host::protocol::Phase,
    };
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| -> anyhow::Result<()> {
        stream.status(Phase::Running, Phase::Running)?;
        v.poll_recording(cx);
        let (capture, messages) = Capture::canned_messages();
        v.activity_capture = capture;
        messages.send(CaptureMessage::Status(false))?;
        messages.send(CaptureMessage::Activity(ActivityPayload {
            application: "Chrome".into(),
            ..Default::default()
        }))?;
        messages.send(CaptureMessage::Error("Collector error".into()))?;
        v.poll_activity(cx);
        assert_eq!(v.activity_authorized, Some(false));
        assert_eq!(v.activity_error.as_deref(), Some("Collector error"));
        assert!(
            v.activities.is_empty(),
            "Raw collector payloads bypassed the committed activity stream"
        );
        messages.send(CaptureMessage::Status(false))?;
        v.poll_activity(cx);
        assert_eq!(v.activity_authorized, Some(false));
        messages.send(CaptureMessage::Status(true))?;
        v.poll_activity(cx);
        assert_eq!(v.activity_authorized, Some(true));
        Ok(())
    })
    .unwrap_or_else(|e| panic!("Activity projection: {e:#}"));
}

#[gpui::test]
fn live_events_and_persisted_finals_preserve_identity_and_count_words_once(
    cx: &mut TestAppContext,
) {
    use crate::{
        host::client::Event,
        host::protocol::{AudioLive, Draft, Phase},
    };
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| -> anyhow::Result<()> {
        let now = chrono::Utc::now();
        let segment = crate::model::Segment {
            id: uuid::Uuid::new_v4(),
            source: "microphone".into(),
            start: now - chrono::Duration::seconds(1),
            end: now,
            text: "Actual final words".into(),
        };
        stream.status(Phase::Running, Phase::Stopped)?;
        stream.live(AudioLive {
            phase: Phase::Running,
            drafts: vec![Draft {
                id: segment.id,
                source: segment.source.clone(),
                time: segment.start.timestamp_millis(),
                text: "Actual".into(),
            }],
            ..Default::default()
        })?;
        v.poll_recording(cx);
        assert_eq!(v.drafts.len(), 1);
        v.store.ingest_segment(&segment)?;
        stream.event(Event::Transcript(segment.clone()))?;
        v.poll_recording(cx);
        assert!(v.drafts.is_empty());
        assert_eq!(v.utterances.len(), 1);
        let day = super::day_for(segment.start.timestamp_millis());
        assert_eq!(v.word_counts.get(&day), Some(&3));
        stream.event(Event::Transcript(segment.clone()))?;
        v.poll_recording(cx);
        assert_eq!(v.word_counts.get(&day), Some(&3));
        let mut missing = segment;
        missing.id = uuid::Uuid::new_v4();
        stream.event(Event::Transcript(missing))?;
        v.poll_recording(cx);
        assert_eq!(v.utterances.len(), 1);
        Ok(())
    })
    .unwrap_or_else(|e| panic!("Live GUI contract: {e:#}"));
}

#[gpui::test]
fn service_errors_keep_the_root_cause_until_its_matching_recovery(cx: &mut TestAppContext) {
    use crate::host::client::Event;
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| -> anyhow::Result<()> {
        stream.event(Event::ServiceError(
            "microphone: Device disconnected".into(),
        ))?;
        v.poll_recording(cx);
        let root = v.capture_problem.clone();
        assert!(root.is_some());
        stream.event(Event::ServiceError("sending on a closed channel".into()))?;
        v.poll_recording(cx);
        assert_eq!(
            v.capture_problem.as_ref().map(|p| &p.details),
            root.as_ref().map(|p| &p.details)
        );
        stream.event(Event::AudioProblem {
            previous: Some("different error".into()),
            current: None,
        })?;
        v.poll_recording(cx);
        assert!(v.capture_problem.is_some());
        stream.event(Event::AudioProblem {
            previous: root.map(|p| p.details),
            current: None,
        })?;
        v.poll_recording(cx);
        assert!(v.capture_problem.is_none());
        Ok(())
    })
    .unwrap_or_else(|e| panic!("GUI error contract: {e:#}"));
}

#[gpui::test]
fn durable_comments_and_activity_refresh_without_replaying_duplicates(cx: &mut TestAppContext) {
    use crate::activity::{ActivityEntry, ActivityPayload};
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| -> anyhow::Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        v.store
            .add_comment_once("unit-comment", now, "Remember this")?;
        stream.changed()?;
        v.poll_recording(cx);
        assert_eq!(v.entries.len(), 1);
        let event = ActivityEntry {
            id: 1,
            event: std::sync::Arc::new(ActivityPayload {
                time: now - 1,
                application: "Chrome".into(),
                action: "navigation".into(),
                ..Default::default()
            }),
        };
        stream.activity(event.clone())?;
        stream.activity(event)?;
        v.poll_recording(cx);
        v.poll_activity(cx);
        assert_eq!(v.activities.len(), 1);
        assert_eq!(v.activities[0].event.application, "Chrome");
        Ok(())
    })
    .unwrap_or_else(|e| panic!("Durable GUI contract: {e:#}"));
}

#[gpui::test]
fn late_speech_from_another_day_updates_history_without_replacing_the_current_draft(
    cx: &mut TestAppContext,
) {
    use crate::host::{
        client::Event,
        protocol::{AudioLive, Draft, Phase},
    };
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| -> anyhow::Result<()> {
        let now = chrono::Utc::now();
        let older = now - chrono::Duration::days(2);
        let older_day = super::day_for(older.timestamp_millis());
        let selected = v.selected_day;
        assert_ne!(selected, older_day);
        let selection = Span {
            from: v.span.from,
            to: v.span.from + 1000,
        };
        v.selection = Some(selection);
        v.scroll_to_live = false;
        stream.status(Phase::Running, Phase::Stopped)?;
        stream.live(AudioLive {
            phase: Phase::Running,
            drafts: vec![Draft {
                id: uuid::Uuid::new_v4(),
                source: "microphone".into(),
                time: now.timestamp_millis(),
                text: "Still speaking today".into(),
            }],
            ..Default::default()
        })?;
        v.poll_recording(cx);
        let span = v.span;
        let segment = crate::model::Segment {
            id: uuid::Uuid::new_v4(),
            source: "microphone".into(),
            start: older,
            end: older + chrono::Duration::seconds(1),
            text: "Yesterday saved speech".into(),
        };
        v.store.ingest_segment(&segment)?;
        stream.event(Event::Transcript(segment))?;
        v.poll_recording(cx);
        assert_eq!(v.selected_day, selected);
        assert_eq!(v.span, span);
        assert_eq!(v.selection, Some(selection));
        assert!(!v.scroll_to_live);
        assert!(v.utterances.is_empty());
        assert_eq!(v.word_counts.get(&older_day), Some(&3));
        assert_eq!(v.drafts.len(), 1);
        assert_eq!(v.drafts[0].text, "Still speaking today");
        v.switch_day(older_day, cx);
        assert_eq!(v.utterances.len(), 1);
        assert_eq!(v.utterances[0].text, "Yesterday saved speech");
        Ok(())
    })
    .unwrap_or_else(|e| panic!("Late-day speech contract: {e:#}"));
}

#[gpui::test]
fn filtered_activity_stays_recorded_without_entering_or_scrolling_the_visible_day(
    cx: &mut TestAppContext,
) {
    use crate::activity::{ActivityPayload, OwnActivity};
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| -> anyhow::Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        let past = now - 2 * 86_400_000;
        let past_day = super::day_for(past);
        let selected = v.selected_day;
        assert_ne!(selected, past_day);
        v.own_activity = OwnActivity::Hidden;
        v.scroll_to_live = false;
        for event in [
            ActivityPayload {
                event_id: "hidden-own-activity".into(),
                time: now,
                application: "Worklog".into(),
                bundle_id: "com.hellpat.worklog".into(),
                action: "click".into(),
                ..Default::default()
            },
            ActivityPayload {
                event_id: "another-day-activity".into(),
                time: past,
                application: "Chrome".into(),
                action: "navigation".into(),
                ..Default::default()
            },
        ] {
            let entry = v.store.ingest_activity(event)?.unwrap();
            stream.activity(entry)?;
        }
        v.poll_recording(cx);
        v.poll_activity(cx);
        assert!(v.activities.is_empty());
        assert!(!v.scroll_to_live);
        assert_eq!(v.selected_day, selected);
        let own = v.store.activity_for_day(selected)?;
        assert_eq!(own.len(), 1);
        assert!(own[0].event.is_worklog());
        assert_eq!(v.store.activity_for_day(past_day)?.len(), 1);
        v.own_activity = OwnActivity::Visible;
        v.switch_day(selected, cx);
        assert!(v.activity_loading);
        let entries = v.store.activity_display_for_day(selected)?;
        v.finish_day_activity(v.activity_day_request, selected, Ok(entries), cx);
        assert_eq!(v.activities.len(), 1);
        assert!(v.activities[0].event.is_worklog());
        Ok(())
    })
    .unwrap_or_else(|e| panic!("Filtered activity contract: {e:#}"));
}

#[gpui::test]
fn finishing_close_waits_for_the_farewell_and_consumes_the_host_ack(cx: &mut TestAppContext) {
    use crate::host::protocol::Phase;
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| -> anyhow::Result<()> {
        stream.status(Phase::Stopped, Phase::Stopped)?;
        stream.closed()?;
        v.shutdown.finish();
        v.shutdown_dialog = true;
        v.tick(cx);
        assert!(v.shutdown.is_farewell());
        assert!(v.recording.closed());
        v.shutdown = crate::shutdown::State::Farewell(
            std::time::Instant::now() - std::time::Duration::from_millis(1300),
        );
        v.tick(cx);
        assert!(v.shutdown.is_farewell());
        Ok(())
    })
    .unwrap_or_else(|e| panic!("GUI shutdown contract: {e:#}"));
}

#[gpui::test]
fn disconnected_host_keeps_capture_idle(cx: &mut TestAppContext) {
    probe(cx, |v, _, cx| {
        v.toggle_recording_impl(cx);
        assert!(v.capture_problem.is_some());
        assert_eq!(v.recording.button_state(), recording::ButtonState::Idle);
        assert!(!v.recording.is_starting());
    });
}

#[gpui::test]
fn unavailable_agent_access_reports_an_error_without_losing_selection(cx: &mut TestAppContext) {
    probe(cx, |v, window, cx| {
        let selection = Span {
            from: v.span.from,
            to: v.span.from + 1000,
        };
        v.selection = Some(selection);
        v.context_manager = None;
        v.start_context(selection.from, Some(selection.to), window, cx);
        assert_eq!(
            v.context_error.as_deref(),
            Some("Local access is unavailable")
        );
        assert_eq!(v.selection, Some(selection));
        assert!(v.context_sessions.is_empty());
        v.refresh_context(cx);
        assert!(v.context_sessions.is_empty());
        v.context_poll = std::time::Instant::now() - std::time::Duration::from_secs(2);
        v.tick(cx);
        assert_eq!(v.selection, Some(selection));
        assert!(v.context_sessions.is_empty());
        assert_eq!(
            v.context_error.as_deref(),
            Some("Local access is unavailable")
        );
    });
}

#[gpui::test]
fn timeline_positions_interpolate_and_clamp_to_existing_anchors(cx: &mut TestAppContext) {
    probe(cx, |v, _, cx| {
        assert_eq!(v.y_at_time(1000), None);
        let bounds = |y| Bounds::new(point(px(0.), px(y)), size(px(900.), px(40.)));
        v.row_anchors
            .borrow_mut()
            .extend([(1000, bounds(50.)), (2000, bounds(150.))]);
        for (time, y) in [
            (0, 66.),
            (1000, 66.),
            (1500, 116.),
            (2000, 166.),
            (3000, 166.),
        ] {
            assert_eq!(v.y_at_time(time), Some(y));
        }
        v.hover_minimap = Some((1000, 50.));
        assert_eq!(v.current_annotation_anchor(), Some((1000, px(50.))));
        v.hover_minimap = None;
        assert_eq!(v.current_annotation_anchor(), None);
        v.row_anchors.borrow_mut().clear();
        v.scroll_to_time(9999, cx);
        v.jump_preview(&minimap::Target::Comment(42), 9999, cx);
        assert!(v.hover_minimap.is_none());
        assert!(v.selection.is_none());
    });
}

#[gpui::test]
fn span_context_keeps_neighboring_speech_and_future_days_do_not_replace_today(
    cx: &mut TestAppContext,
) {
    probe(cx, |v, window, cx| {
        let today = v.calendar_today;
        v.switch_day(today, cx);
        v.switch_day(today + chrono::Duration::days(1), cx);
        assert_eq!(v.selected_day, today);
        v.utterances = [1000, 2000, 3000, 4000, 5000]
            .into_iter()
            .map(|time| Utterance {
                id: time,
                time,
                speaker: "Me".into(),
                text: format!("At {time}"),
            })
            .collect();
        v.selection = Some(Span {
            from: 2500,
            to: 3500,
        });
        v.prepare_span(0., window, cx);
        assert_eq!(v.context_range, (1, 4));
        v.selection = Some(Span { from: 0, to: 9000 });
        v.prepare_span(0., window, cx);
        assert_eq!(v.context_range, (0, 5));
        v.selection = None;
        v.prepare_span(0., window, cx);
        assert_eq!(v.context_range, (0, 5));
    });
}

#[test]
fn native_gui_actions_route_through_canned_os_and_device_boundaries() -> anyhow::Result<()> {
    use crate::{audio_settings, device_test, platform_os, setup};
    use std::time::{Duration, Instant};
    let (result, observed) = platform_os::with_state(
        platform_os::State {
            login_status: 2,
            ..Default::default()
        },
        || -> anyhow::Result<()> {
            let native = effects::Native;
            native.request_microphone();
            native.open_privacy("Privacy_Microphone")?;
            assert_eq!(native.login_status(), 2);
            native.set_login(true)?;
            native.set_login(false)?;
            native.open_login_settings();
            for output in [false, true] {
                let mut test = device_test::Tests::default();
                native.test_device(&mut test, output, audio_settings::SYSTEM_DEFAULT.into());
                let until = Instant::now() + Duration::from_secs(2);
                while test.busy() {
                    test.poll();
                    assert!(Instant::now() < until, "Device test failed to complete");
                    std::thread::yield_now();
                }
                assert!(
                    matches!(test.state, device_test::State::Finished(_)),
                    "{:?}",
                    test.state
                );
                assert_eq!(test.output, output);
            }
            let mut permissions = setup::Permissions::default();
            native.check_audio(&mut permissions, audio_settings::SYSTEM_DEFAULT.into());
            let until = Instant::now() + Duration::from_secs(2);
            while permissions.system_audio == setup::AudioCheck::Checking {
                permissions.poll(false);
                assert!(Instant::now() < until, "Audio check failed to complete");
                std::thread::yield_now();
            }
            assert_eq!(permissions.system_audio, setup::AudioCheck::Verified);
            Ok(())
        },
    );
    result?;
    assert_eq!(observed.requests, 1);
    assert_eq!(observed.login_changes, vec![1, 0]);
    assert_eq!(observed.login_settings_opened, 1);
    assert_eq!(
        observed.urls,
        vec!["x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"]
    );
    Ok(())
}

#[gpui::test]
fn an_unsupported_snapshot_keeps_the_close_confirmation_usable(cx: &mut TestAppContext) {
    probe(cx, |v, window, cx| {
        assert!(effects::Native.snapshot(window).is_none());
        v.effects = Rc::new(effects::Native);
        v.request_shutdown(window, cx);
        assert!(v.modal_background.is_none());
        assert!(v.shutdown_dialog);
        assert_eq!(v.shutdown, crate::shutdown::State::Confirming);
    });
}

#[test]
fn native_accessibility_launch_errors_surface_at_the_gui_boundary() -> anyhow::Result<()> {
    const CHILD: &str = "WORKLOG_MISSING_HELPER_HOME_TEST";
    if std::env::var_os(CHILD).is_some() {
        let Err(error) = effects::Native.accessibility(&mut crate::activity::Capture::default())
        else {
            anyhow::bail!("Missing helper home did not fail");
        };
        assert_eq!(error.to_string(), "HOME is unavailable");
        return Ok(());
    }
    // Only this isolated child lacks HOME. The parent environment and the real
    // Accessibility helper are untouched, and no permission request is opened.
    let result = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "gui::edge_contracts::native_accessibility_launch_errors_surface_at_the_gui_boundary",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env_remove("HOME")
        .output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[gpui::test]
fn tray_pixels_and_tooltips_follow_capture_and_voice_without_native_windows(
    cx: &mut TestAppContext,
) {
    use crate::host::protocol::{Phase, SensorId, Status};
    probe(cx, |v, _, _| {
        super::tray_icon::fail_next(1);
        assert!(Recorder::create_tray().is_none());
        super::tray_icon::fail_next(2);
        assert!(Recorder::create_tray().is_none());
        v.tray = Recorder::create_tray();
        v.meter_levels = [0.1, 0.2, 0.3, 0.4, 0.5];
        for (phase, tooltip) in [
            (Phase::Stopped, "Worklog · Not recording"),
            (Phase::Starting, "Worklog · Starting…"),
            (Phase::Running, "Worklog · Recording"),
            (Phase::Recovering, "Worklog · Recording"),
        ] {
            v.recording.statuses.insert(
                SensorId::Audio,
                Status {
                    phase,
                    ..Default::default()
                },
            );
            v.update_tray();
            let tray = v
                .tray
                .as_ref()
                .unwrap_or_else(|| panic!("Missing canned tray"));
            assert_eq!(tray.tooltip.borrow().as_deref(), Some(tooltip));
            assert_eq!(
                tray.icon.borrow().as_ref().map(|icon| icon.pixels.clone()),
                Some(recording::icon_pixels(
                    v.meter_levels,
                    phase == Phase::Running
                ))
            );
        }
        for fault in [1, 3, 4] {
            super::tray_icon::fail_next(fault);
            v.update_tray();
        }
        let tray = v
            .tray
            .as_ref()
            .unwrap_or_else(|| panic!("Missing canned tray"));
        assert_eq!(tray.icon_updates.get(), 5);
    });
}

#[gpui::test]
fn audio_settings_show_probe_progress_results_and_live_input_without_restarting_capture(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, _, cx| {
            v.navigation.open_settings();
            v.permissions.microphone = crate::setup::Access::Granted;
            cx.notify();
        },
        |view, visual, effects| {
            click_control(visual, "test-input");
            assert!(
                effects
                    .calls
                    .borrow()
                    .iter()
                    .any(|s| s == "device:false:System default")
            );
            let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                let finished = visual.update(|_, cx| {
                    view.update(cx, |v, cx| {
                        v.tick(cx);
                        !v.device_tests.busy()
                    })
                });
                if finished {
                    break;
                }
                assert!(
                    std::time::Instant::now() < until,
                    "Canned microphone probe stalled"
                );
                std::thread::yield_now();
            }
            view.read_with(&visual.cx, |v, _| {
            assert!(matches!(&v.device_tests.state, super::device_test::State::Finished(text) if text.contains("Microphone")));
            assert!(v.device_tests.level() > 0.);
        });
            effects.failure.replace(Some("Output disconnected".into()));
            click_control(visual, "test-output");
            loop {
                let finished = visual.update(|_, cx| {
                    view.update(cx, |v, cx| {
                        v.tick(cx);
                        !v.device_tests.busy()
                    })
                });
                if finished {
                    break;
                }
                assert!(
                    std::time::Instant::now() < until,
                    "Canned output probe stalled"
                );
                std::thread::yield_now();
            }
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(
                    v.device_tests.state,
                    super::device_test::State::Failed("Output disconnected".into())
                );
            });
            visual.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.recording.statuses.insert(
                        host::protocol::SensorId::Audio,
                        host::protocol::Status {
                            phase: host::protocol::Phase::Running,
                            ..Default::default()
                        },
                    );
                    cx.notify();
                })
            });
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("test-input").label(), Some("Live input"));
            });
            let before = effects.calls.borrow().len();
            click_control(visual, "test-input");
            assert_eq!(
                effects.calls.borrow().len(),
                before,
                "Live input launched another probe"
            );
        },
    );
}

#[gpui::test]
fn conversation_palette_remains_readable_in_both_system_appearances(cx: &mut TestAppContext) {
    probe(cx, |v, window, cx| {
        for (mode, mine, theirs) in [
            (super::ThemeMode::Dark, 0x284769, 0x2a2d33),
            (super::ThemeMode::Light, 0xdceaf7, 0xf0f2f4),
        ] {
            super::Theme::change(mode, Some(window), cx);
            assert_eq!(Recorder::speech_background(true, cx), mine);
            assert_eq!(Recorder::speech_background(false, cx), theirs);
            let panel = super::appearance_color(0xffffff, cx);
            for foreground in [
                0x27272a, 0x71717a, 0xadc5dd, 0xb9cfe2, 0x586c82, 0x6b8faf, 0x548ed0,
            ] {
                let color = super::appearance_color(foreground, cx);
                assert!(
                    (color.l - panel.l).abs() > 0.15,
                    "Text and icons disappeared against the panel"
                );
            }
            for background in [
                0xf0f2f4, 0xf8fafb, 0xf8f9fa, 0xf7f8f8, 0xe7e9ec, 0xe7e7eb, 0xeeeef0, 0xd4d4d8,
                0xdde1e5, 0xedf4fb, 0xedf2f6,
            ] {
                let color = super::appearance_color(background, cx);
                assert!(
                    (color.l - panel.l).abs() < 0.2,
                    "Panel color does not follow system appearance"
                );
            }
            let at = chrono::Utc::now().timestamp_millis();
            for (speaker, mine) in [("Me", true), ("Them", false)] {
                let _ = v.bubble_metadata(speaker, at, Some(at + 1000), false, mine, cx);
            }
        }
    });
}

#[gpui::test]
fn historical_utterance_comments_remain_visible_in_both_appearances(cx: &mut TestAppContext) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, window, cx| {
            let at = v.span.from + 1000;
            v.utterances = vec![Utterance {
                id: 42,
                time: at,
                speaker: "Me".into(),
                text: "A retained passage".into(),
            }];
            v.replies.insert(
                42,
                vec!["A retained comment".into(), "A second comment".into()],
            );
            v.utterance_ends.insert(42, at + 2000);
            super::Theme::change(super::ThemeMode::Dark, Some(window), cx);
            cx.notify();
        },
        |view, visual, _| {
            let comments_height = visual.update(|window, cx| {
                window.render_frame(cx);
                window.find(("utterance", 42usize)).bounds().size.height
            });
            visual.update(|window, cx| {
                view.update(cx, |_, cx| {
                    super::Theme::change(super::ThemeMode::Light, Some(window), cx);
                    cx.notify();
                });
                window.render_frame(cx);
                assert_eq!(
                    window.find(("utterance", 42usize)).bounds().size.height,
                    comments_height
                );
                view.update(cx, |v, cx| {
                    v.replies.clear();
                    cx.notify();
                });
                window.render_frame(cx);
                assert!(
                    window.find(("utterance", 42usize)).bounds().size.height < comments_height,
                    "Retained comments were not included in the rendered utterance"
                );
            });
        },
    );
}

#[gpui::test]
fn first_launch_loads_saved_word_counts_and_onboarding_returns_to_the_selected_day(
    cx: &mut TestAppContext,
) {
    use gpui::test::{TestQueryExt, TestWindowExt};
    with_saved_controls(
        cx,
        |store| {
            std::fs::remove_file(store.path().with_extension("setup.json"))
                .unwrap_or_else(|e| panic!("{e}"));
            let today = chrono::Utc::now()
                .with_timezone(&chrono_tz::Europe::Berlin)
                .date_naive();
            for (days, words) in [(0, 9), (1, 5), (2, 2)] {
                use chrono::TimeZone;
                let day = today - chrono::Duration::days(days);
                let start = chrono_tz::Europe::Berlin
                    .from_local_datetime(
                        &day.and_hms_opt(8, 0, 0)
                            .unwrap_or_else(|| panic!("No local date")),
                    )
                    .single()
                    .unwrap_or_else(|| panic!("Ambiguous test time"))
                    .with_timezone(&chrono::Utc);
                store
                    .ingest_segment(&crate::model::Segment {
                        id: uuid::Uuid::new_v4(),
                        source: "microphone".into(),
                        start,
                        end: start + chrono::Duration::seconds(2),
                        text: vec!["word"; words].join(" "),
                    })
                    .unwrap_or_else(|e| panic!("{e}"));
            }
        },
        |v, _, _| {
            assert!(v.navigation.is_setup());
            assert_eq!(v.word_counts.values().sum::<usize>(), 16);
            assert_eq!(v.selected_day, v.calendar_today);
        },
        |view, visual, _| {
            click_control(visual, "setup-settings");
            view.read_with(&visual.cx, |v, _| assert!(v.navigation.is_settings()));
            click_control(visual, "settings-done");
            let (today, counts) =
                view.read_with(&visual.cx, |v, _| (v.calendar_today, v.word_counts.clone()));
            visual.update(|window, cx| {
                window.render_frame(cx);
                for (day, words) in counts {
                    // The beginning of a month can put one of these days outside
                    // the current calendar. Only visible dates are checked here.
                    if day.month() == today.month() {
                        assert!(
                            window
                                .find_by_label(&format!("{day} · {words} spoken words"))
                                .bounds()
                                .size
                                .width
                                > px(0.)
                        );
                    }
                }
                assert!(window.try_find("page-settings").is_none());
            });
        },
    );
}

#[gpui::test]
fn sensor_buttons_expose_starting_recovery_failure_and_device_switching(cx: &mut TestAppContext) {
    use crate::host::protocol::{AudioLive, Phase, SensorId, Status};
    use gpui::test::{TestQueryExt, TestWindowExt};
    with_controls(
        cx,
        |_, _, cx| {
            cx.notify();
        },
        |view, visual, _| {
            for (phase, caption, button) in [
                (Phase::Starting, "Starting…", "Stop audio sensor"),
                (Phase::Recovering, "Reconnecting…", "Stop audio sensor"),
                (Phase::Failed, "Error", "Retry audio sensor"),
            ] {
                visual.update(|_, cx| {
                    view.update(cx, |v, cx| {
                        v.recording.statuses.insert(
                            SensorId::Audio,
                            Status {
                                phase,
                                ..Default::default()
                            },
                        );
                        cx.notify();
                    })
                });
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    assert!(
                        window
                            .find_by_label(&format!("Audio file: {caption}"))
                            .bounds()
                            .size
                            .width
                            > px(0.)
                    );
                    assert_eq!(window.find("sensor-audio").label(), Some(button));
                });
            }
            let (mut client, stream) = host::Client::canned();
            stream
                .status(Phase::Running, Phase::Stopped)
                .unwrap_or_else(|e| panic!("{e}"));
            stream
                .live(AudioLive {
                    phase: Phase::Running,
                    switching_input: true,
                    ..Default::default()
                })
                .unwrap_or_else(|e| panic!("{e}"));
            client.poll();
            visual.update(|window, cx| {
                view.update(cx, |v, cx| {
                    super::Theme::change(super::ThemeMode::Dark, Some(window), cx);
                    v.recording = client;
                    cx.notify();
                })
            });
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window.find("capture-state-audio").label(),
                    Some("Audio file: Switching…")
                );
            });
        },
    );
}

#[gpui::test]
fn dark_context_cards_display_live_paused_and_finished_sessions(cx: &mut TestAppContext) {
    use gpui::test::{TestQueryExt, TestWindowExt};
    with_controls(
        cx,
        |v, window, cx| {
            let now = chrono::Utc::now().timestamp_millis();
            for _ in 0..3 {
                v.start_context(now - 1000, None, window, cx);
            }
            let manager = v
                .context_manager
                .as_ref()
                .unwrap_or_else(|| panic!("Missing manager"));
            manager
                .stop(&v.context_sessions[1].id, now)
                .unwrap_or_else(|e| panic!("{e}"));
            v.refresh_context(cx);
            v.context_manager
                .as_ref()
                .unwrap()
                .finish(&v.context_sessions[2].id, now)
                .unwrap();
            v.refresh_context(cx);
            super::Theme::change(super::ThemeMode::Dark, Some(window), cx);
            cx.notify();
        },
        |_, visual, _| {
            visual.update(|window, cx| {
                window.render_frame(cx);
                for status in ["Live", "Paused", "Finished"] {
                    assert!(
                        window
                            .find_by_label(&format!("Context session {status}"))
                            .bounds()
                            .size
                            .width
                            > px(0.)
                    );
                }
            });
        },
    );
}

#[test]
fn desktop_entry_bootstraps_saved_data_and_calls_the_application_boundary() -> anyhow::Result<()> {
    const CASE: &str = "WORKLOG_DESKTOP_ENTRY_CASE";
    if std::env::var_os(CASE).is_some() {
        let home = std::path::PathBuf::from(
            std::env::var_os("HOME").unwrap_or_else(|| panic!("No private HOME")),
        );
        let db = std::env::var_os("WORKLOG_DB")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| home.join("Library/Application Support/worklog/worklog.sqlite"));
        std::fs::create_dir_all(db.parent().unwrap_or_else(|| panic!("No database parent")))?;
        let store = Store::open(&db)?;
        store.add_comment_once(
            "saved-entry",
            chrono::Utc::now().timestamp_millis(),
            "Retained note",
        )?;
        let dir = host::runtime_dir(&db)?;
        if std::env::var(CASE).as_deref() == Ok("blocked-runtime") {
            std::fs::create_dir_all(dir.parent().unwrap_or_else(|| panic!("No runtime parent")))?;
            std::fs::write(&dir, b"blocked runtime directory")?;
            let error = crate::shutdown::with_install_result(1, super::run).unwrap_err();
            assert!(error.to_string().contains("File exists"), "{error:#}");
            assert!(super::application_runtime::calls().is_empty());
            assert_eq!(store.timeline_entries()?.len(), 1);
            return Ok(());
        }
        let _control =
            host::client::Endpoint::serve(&dir.join("control.sock"), |method, params| {
                assert_eq!(method, "initialize");
                assert_eq!(params["protocol"], 1);
                Ok(serde_json::json!(true))
            })?;
        let bootstrap = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = bootstrap.clone();
        let reject_bootstrap = std::env::var(CASE).as_deref() == Ok("bootstrap-failure");
        let _storage =
            host::client::Endpoint::serve(&dir.join("storage.sock"), move |method, params| {
                if method == "storage.bootstrap" {
                    observed
                        .lock()
                        .unwrap_or_else(|e| panic!("{e}"))
                        .push(params);
                    if reject_bootstrap {
                        anyhow::bail!("Canned bootstrap failure");
                    }
                } else {
                    assert_eq!(method, "initialize");
                }
                Ok(serde_json::json!(true))
            })?;
        // The real initialization callback handles quit-guard failure before
        // constructing a native recorder. The application loop is TestPlatform.
        let result = crate::shutdown::with_install_result(1, super::run);
        if reject_bootstrap {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("Canned bootstrap failure")
            );
            assert!(super::application_runtime::calls().is_empty());
            assert_eq!(store.timeline_entries()?.len(), 1);
            return Ok(());
        }
        result?;
        assert_eq!(
            super::application_runtime::calls(),
            ["application", "assets", "run"]
        );
        assert!(crate::shutdown::exit_allowed());
        let requests = bootstrap.lock().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]["fixture"],
            std::env::var("TEAM_UP_SPIKE_TRANSCRIPT")
                .ok()
                .filter(|s| !s.is_empty())
                .map_or(serde_json::Value::Null, serde_json::Value::String)
        );
        assert_eq!(store.timeline_entries()?.len(), 1);
        return Ok(());
    }
    let exact = format!(
        "{}::desktop_entry_bootstraps_saved_data_and_calls_the_application_boundary",
        module_path!()
            .split_once("::")
            .unwrap_or_else(|| panic!("No module"))
            .1
    );
    for case in [
        "default",
        "override",
        "fixture",
        "empty-fixture",
        "bootstrap-failure",
        "blocked-runtime",
    ] {
        let directory = tempfile::Builder::new()
            .prefix("wl-entry-")
            .tempdir_in("/private/tmp")?;
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .args(["--exact", &exact, "--nocapture"])
            .env(CASE, case)
            .env("HOME", directory.path())
            .env_remove("WORKLOG_DB")
            .env_remove("WORKLOG_AUDIO_FIXTURE")
            .env_remove("TEAM_UP_SPIKE_TRANSCRIPT");
        if case == "override" {
            command.env("WORKLOG_DB", directory.path().join("chosen.sqlite"));
        }
        if case == "fixture" {
            command.env(
                "TEAM_UP_SPIKE_TRANSCRIPT",
                "/private/tmp/canned-transcript.json",
            );
        }
        if case == "empty-fixture" {
            command.env("TEAM_UP_SPIKE_TRANSCRIPT", "");
        }
        let output = command.output()?;
        anyhow::ensure!(
            output.status.success(),
            "Entry case {case}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[gpui::test]
fn the_native_window_close_callback_defers_to_confirmation_and_keep_open_cancels_it(
    cx: &mut TestAppContext,
) {
    with_controls(
        cx,
        |_, _, _| {},
        |view, visual, effects| {
            assert!(
                !visual.simulate_close(),
                "The native close request bypassed confirmation"
            );
            view.read_with(&visual.cx, |v, _| assert!(v.shutdown_dialog));
            let snapshots = effects
                .calls
                .borrow()
                .iter()
                .filter(|s| s.as_str() == "snapshot")
                .count();
            assert!(!visual.simulate_close());
            assert_eq!(
                effects
                    .calls
                    .borrow()
                    .iter()
                    .filter(|s| s.as_str() == "snapshot")
                    .count(),
                snapshots,
                "Repeated close recaptured the modal"
            );
            click_control(visual, "cancel-close");
            view.read_with(&visual.cx, |v, _| {
                assert!(!v.shutdown_dialog);
                assert!(!v.shutdown.is_finishing());
            });
        },
    );
}

#[gpui::test]
fn minimap_hover_moves_the_lens_and_clicking_a_real_preview_jumps_to_its_message(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, window, cx| {
            let base = chrono::Utc::now().timestamp_millis() - 60_000;
            v.switch_day(super::day_for(base), cx);
            v.utterances = vec![
                Utterance {
                    id: 1,
                    time: base,
                    speaker: "Me".into(),
                    text: "My passage".into(),
                },
                Utterance {
                    id: 2,
                    time: base + 1000,
                    speaker: "Them".into(),
                    text: "Their passage".into(),
                },
            ];
            v.activities = vec![crate::activity::ActivityEntry {
                id: 3,
                event: std::sync::Arc::new(crate::activity::ActivityPayload {
                    event_id: "preview-app".into(),
                    time: base + 2000,
                    application: "Chrome".into(),
                    action: "application".into(),
                    ..Default::default()
                }),
            }];
            super::Theme::change(super::ThemeMode::Dark, Some(window), cx);
            cx.notify();
        },
        |view, visual, effects| {
            for _ in 0..3 {
                visual.update(|window, cx| {
                    for callback in std::mem::take(&mut *effects.frames.borrow_mut()) {
                        callback(window, cx);
                    }
                    window.render_frame(cx);
                });
                visual.run_until_parked();
            }
            let rail = visual.update(|window, _| window.find("day-minimap").bounds().center());
            visual.simulate_mouse_move(rail, None, Default::default());
            let first = view.read_with(&visual.cx, |v, _| {
                v.hover_minimap
                    .unwrap_or_else(|| panic!("No minimap hover"))
            });
            visual.simulate_mouse_move(rail + point(px(0.), px(8.)), None, Default::default());
            view.read_with(&visual.cx, |v, _| assert_ne!(v.hover_minimap, Some(first)));
            let target = visual.update(|window, cx| {
                window.render_frame(cx);
                window.find("preview-Message(2)").bounds().center()
            });
            visual.simulate_mouse_move(target, None, Default::default());
            visual.update(|_, cx| view.update(cx, |v, cx| v.tick(cx)));
            view.read_with(&visual.cx, |v, _| {
                assert!(
                    v.hover_minimap.is_some(),
                    "Moving onto the preview closed the lens"
                )
            });
            visual.simulate_click(target, Default::default());
            view.read_with(&visual.cx, |v, _| {
                assert!(v.hover_minimap.is_none());
                assert!(!v.scroll_to_live);
                assert!(v.selection.is_none());
            });
        },
    );
}

#[gpui::test]
fn changing_an_idle_device_clears_stale_status_and_persists_the_default(cx: &mut TestAppContext) {
    use gpui::component::select::SelectEvent;
    probe_steps(
        cx,
        host::Client::disconnected(),
        |v, window, cx| {
            v.status = "Old device status".into();
            v.input_device.update(cx, |select, cx| {
                select.set_selected_index(None, window, cx);
                cx.emit(SelectEvent::Confirm(None));
            });
        },
        |v, _, _| {
            assert!(v.status.is_empty());
            assert_eq!(
                crate::audio_settings::AudioSettings::load(&v.audio_settings_path).input,
                crate::audio_settings::SYSTEM_DEFAULT
            );
            assert!(!v.recording.is_running());
        },
    );
}

#[gpui::test]
fn starting_capture_from_a_past_day_returns_to_today_but_shutdown_cannot_restart_it(
    cx: &mut TestAppContext,
) {
    let (client, _stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| {
        let today = v.calendar_today;
        v.switch_day(today - chrono::Duration::days(1), cx);
        v.selection = Some(Span {
            from: v.span.from,
            to: v.span.from + 1000,
        });
        v.toggle_recording_impl(cx);
        assert_eq!(v.selected_day, today);
        assert!(v.selection.is_none());
        assert_eq!(v.recording.button_state(), recording::ButtonState::Starting);
        v.shutdown.finish();
        v.status = "Draining capture".into();
        v.toggle_recording_impl(cx);
        assert_eq!(v.status, "Draining capture");
        assert_eq!(v.recording.button_state(), recording::ButtonState::Starting);
    });
}

#[gpui::test]
fn host_readiness_and_finished_status_remove_only_obsolete_capture_progress(
    cx: &mut TestAppContext,
) {
    use host::protocol::{AudioLive, Phase, SensorId, Status};
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| {
        v.status = "Switching audio device…".into();
        stream
            .status(Phase::Running, Phase::Stopped)
            .unwrap_or_else(|e| panic!("{e}"));
        stream
            .live(AudioLive {
                phase: Phase::Running,
                ..Default::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        v.poll_recording(cx);
        assert!(v.status.is_empty());
        for progress in ["Finishing transcript…", "Starting local transcription…"] {
            v.recording.statuses.insert(
                SensorId::Audio,
                Status {
                    phase: Phase::Starting,
                    ..Default::default()
                },
            );
            v.status = progress.into();
            stream
                .status(Phase::Stopped, Phase::Stopped)
                .unwrap_or_else(|e| panic!("{e}"));
            v.poll_recording(cx);
            assert!(v.status.is_empty(), "Finished sensor retained {progress}");
        }
    });
}

#[gpui::test]
fn uncommitted_collector_events_do_not_duplicate_the_authoritative_host_feed(
    cx: &mut TestAppContext,
) {
    let (client, stream) = host::Client::canned();
    probe_client(cx, client, |v, _, cx| {
        let event = crate::activity::ActivityPayload {
            event_id: "one-committed-event".into(),
            time: chrono::Utc::now().timestamp_millis(),
            application: "Chrome".into(),
            action: "navigation".into(),
            ..Default::default()
        };
        let entry = v
            .store
            .ingest_activity(event.clone())
            .unwrap_or_else(|e| panic!("{e}"))
            .unwrap_or_else(|| panic!("Not inserted"));
        let (capture, raw) = crate::activity::Capture::canned_messages();
        v.activity_capture = capture;
        raw.send(crate::activity::CaptureMessage::Activity(event))
            .unwrap_or_else(|e| panic!("{e}"));
        stream.activity(entry).unwrap_or_else(|e| panic!("{e}"));
        v.poll_recording(cx);
        v.poll_activity(cx);
        assert_eq!(v.activities.len(), 1);
        assert_eq!(v.activities[0].event.event_id, "one-committed-event");
    });
}

#[gpui::test]
fn checking_an_already_granted_microphone_does_not_request_permission_again(
    cx: &mut TestAppContext,
) {
    with_controls(
        cx,
        |v, _, cx| {
            v.permissions.microphone = crate::setup::Access::Granted;
            v.navigation.open_settings();
            cx.notify();
        },
        |view, visual, effects| {
            click_control(visual, ("permission-action", 0usize));
            assert!(
                !effects
                    .calls
                    .borrow()
                    .iter()
                    .any(|call| call == "microphone")
            );
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.permissions.microphone, crate::setup::Access::Granted)
            });
        },
    );
}

#[gpui::test]
fn clicking_outside_timeline_actions_dismisses_the_menu_without_marking_a_range(
    cx: &mut TestAppContext,
) {
    with_controls(
        cx,
        |v, _, cx| {
            v.time_menu = Some((v.span.from, point(px(600.), px(300.))));
            cx.notify();
        },
        |view, visual, _| {
            visual.simulate_click(point(px(500.), px(10.)), Default::default());
            view.read_with(&visual.cx, |v, _| {
                assert!(v.time_menu.is_none());
                assert!(v.selection.is_none());
            });
        },
    );
}

#[gpui::test]
fn quiet_gaps_handle_missing_future_and_saturated_timestamps(cx: &mut TestAppContext) {
    probe(cx, |v, _, cx| {
        let mut previous = None;
        let _ = v.gap_before(gpui::div(), &mut previous, 600_000, cx);
        assert_eq!(previous, Some(600_000));
        let _ = v.gap_before(gpui::div(), &mut previous, 599_999, cx);
        assert_eq!(previous, Some(600_000));
        let _ = v.gap_before(gpui::div(), &mut previous, i64::MAX, cx);
        assert_eq!(previous, Some(i64::MAX));
    });
}

#[gpui::test]
fn legacy_blank_annotations_are_filtered_before_rendering_but_labels_remain_comments(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    let ids = Rc::new(RefCell::new([0; 3]));
    let created = ids.clone();
    let time = fixture(false).unwrap()[0].time;
    with_saved_controls(
        cx,
        move |store| {
            let blank = store.add_timeline_entry(time, "", true).unwrap();
            let labelled = store.add_timeline_entry(time + 1000, "", true).unwrap();
            store
                .update_breakpoint_label(labelled, "Kept legacy label")
                .unwrap();
            let comment = store
                .add_timeline_entry(time + 2000, "Visible note", false)
                .unwrap();
            *created.borrow_mut() = [blank, labelled, comment];
        },
        |v, _, cx| {
            v.switch_day(super::day_for(time), cx);
        },
        |view, visual, _| {
            let [blank, labelled, comment] = *ids.borrow();
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.entries.len(), 2);
                assert_eq!(v.entries[0].body, "Kept legacy label");
                assert_eq!(v.entries[1].body, "Visible note");
                assert!(v.entries.iter().all(|entry| !entry.breakpoint));
                assert_eq!(v.store.timeline_entries().unwrap().len(), 3);
            });
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert!(
                    window
                        .try_find(("timeline-entry", blank as usize))
                        .is_none()
                );
                assert!(
                    window
                        .try_find(("timeline-entry", labelled as usize))
                        .is_some()
                );
                assert!(
                    window
                        .try_find(("timeline-entry", comment as usize))
                        .is_some()
                );
            });
        },
    );
}

#[gpui::test]
fn legacy_saved_ranges_without_messages_keep_an_empty_transcript_without_phantom_anchors(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    let time = fixture(false).unwrap()[0].time;
    with_saved_controls(
        cx,
        |store| {
            store
                .save(&crate::Note {
                    span: Span {
                        from: time,
                        to: time + 60_000,
                    },
                    label: "Legacy saved range".into(),
                    body: "Preserved context".into(),
                })
                .unwrap()
        },
        |v, _, cx| v.switch_day(super::day_for(time), cx),
        |view, visual, _| {
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert!(window.find("empty-transcript").visible());
            });
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.notes.len(), 1);
                assert_eq!(v.notes[0].body, "Preserved context");
                assert!(v.utterances.is_empty());
                assert!(v.entries.is_empty());
                assert!(v.activities.is_empty());
                assert!(v.row_anchors.borrow().is_empty());
                assert_eq!(v.store.notes().unwrap(), v.notes);
            });
        },
    );
}

#[gpui::test]
fn a_failed_native_window_creation_allows_exit_without_starting_recorder_dependencies(
    cx: &mut TestAppContext,
) {
    assert!(!crate::shutdown::exit_allowed());
    let directory = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let store = Store::open(&directory.path().join("window-failure.sqlite"))
        .unwrap_or_else(|e| panic!("{e}"));
    let samples = fixture(false).unwrap_or_else(|e| panic!("{e}"));
    let span = day_extent(&samples).unwrap_or_else(|e| panic!("{e}"));
    let effects = Rc::new(effects::Canned::default());
    effects
        .window_error
        .replace(Some("Canned window creation failure".into()));
    let data = super::DesktopData {
        store,
        samples,
        span,
        utterances: vec![],
        notes: vec![],
    };
    crate::shutdown::with_install_result(0, || {
        super::launch_desktop(data, effects.clone(), |initialize| cx.update(initialize))
    });
    assert!(cx.read(|app| app.windows()).is_empty());
    assert!(effects.window_error.borrow().is_none());
    assert!(
        effects.calls.borrow().is_empty(),
        "Window failure constructed recorder/device dependencies"
    );
    assert!(
        crate::shutdown::exit_allowed(),
        "A failed launch left the native quit guard blocking exit"
    );
}

#[test]
fn native_device_inventory_effect_keeps_the_default_and_sorted_unique_device_names()
-> anyhow::Result<()> {
    for output in [false, true] {
        let names = effects::Native.devices(output)?;
        assert_eq!(
            names.first().map(String::as_str),
            Some(crate::audio_settings::SYSTEM_DEFAULT)
        );
        assert!(names[1..].windows(2).all(|pair| pair[0] < pair[1]));
    }
    Ok(())
}

#[test]
fn native_permission_polling_leaves_hidden_idle_permissions_unchanged() {
    let mut permissions = crate::setup::Permissions::default();
    permissions.microphone = crate::setup::Access::Granted;
    assert!(!effects::Native.poll_permissions(&mut permissions, false));
    assert_eq!(permissions.microphone, crate::setup::Access::Granted);
    assert_eq!(permissions.system_audio, crate::setup::AudioCheck::Idle);
}

#[test]
fn native_connection_errors_are_async_and_on_air_effect_obeys_muted_fixture_mode()
-> anyhow::Result<()> {
    const CHILD: &str = "WORKLOG_NATIVE_EFFECT_PORTS";
    if std::env::var_os(CHILD).is_some() {
        let directory = tempfile::tempdir()?;
        effects::Native.on_air();
        let database = directory.path().join("absent.sqlite");
        let blocked_runtime = std::env::var(CHILD).as_deref() == Ok("blocked-runtime");
        if blocked_runtime {
            let runtime = host::runtime_dir(&database)?;
            std::fs::create_dir_all(
                runtime
                    .parent()
                    .unwrap_or_else(|| panic!("No runtime parent")),
            )?;
            std::fs::write(runtime, b"blocked runtime directory")?;
        }
        let mut client = effects::Native.connect(&database);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Some(error) = client.poll().into_iter().find_map(|event| match event {
                host::client::Event::ServiceError(error) => Some(error),
                _ => None,
            }) {
                assert!(
                    error.contains(if blocked_runtime {
                        "File exists"
                    } else {
                        "HOME missing"
                    }),
                    "{error}"
                );
                break;
            }
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "Native effect did not forward connection failure"
            );
            std::thread::yield_now();
        }
        assert!(!directory.path().join("absent.sqlite").exists());
        return Ok(());
    }
    let exact = format!(
        "{}::native_connection_errors_are_async_and_on_air_effect_obeys_muted_fixture_mode",
        module_path!()
            .split_once("::")
            .unwrap_or_else(|| panic!("No test module"))
            .1
    );
    for case in ["missing-home", "blocked-runtime"] {
        let home = tempfile::tempdir()?;
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .args(["--exact", &exact, "--nocapture"])
            .env(CHILD, case)
            .env("WORKLOG_MUTE_CUES", "1")
            .env("WORKLOG_AUDIO_FIXTURE", "canned");
        if case == "missing-home" {
            command.env_remove("HOME");
        } else {
            command.env("HOME", home.path());
        }
        let output = command.output()?;
        anyhow::ensure!(
            output.status.success(),
            "{case}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[gpui::test]
fn switching_to_a_saved_fixture_day_replaces_the_extent_and_poll_tracks_scrolling(
    cx: &mut TestAppContext,
) {
    probe(cx, |v, _, cx| {
        let day = super::day_for(v.all_samples[0].time);
        let expected: Vec<_> = v
            .all_samples
            .iter()
            .filter(|s| super::day_for(s.time) == day)
            .cloned()
            .collect();
        let expected_span = day_extent(&expected).unwrap_or_else(|e| panic!("{e}"));
        v.span = Span { from: 0, to: 1 };
        v.switch_day(day, cx);
        assert!(v.span.from <= expected_span.from && v.span.to >= expected_span.to);
        assert_eq!(v.samples.len(), expected.len());
        v.last_scroll_offset = point(px(0.), px(42.));
        v.tick(cx);
        assert_eq!(v.last_scroll_offset, v.scroll.offset());
        assert_ne!(v.last_scroll_offset.y, px(42.));
    });
}

#[gpui::test]
fn benchmark_source_opens_the_published_catalog_without_leaving_settings(cx: &mut TestAppContext) {
    with_controls(
        cx,
        |v, _, cx| {
            v.navigation.open_settings();
            cx.notify();
        },
        |view, visual, _| {
            assert!(visual.cx.opened_url().is_none());
            click_control(visual, "asr-benchmark-source");
            let catalog =
                crate::benchmarks::catalog().unwrap_or_else(|| panic!("Missing published catalog"));
            assert_eq!(
                visual.cx.opened_url().as_deref(),
                Some(catalog.source.as_str())
            );
            view.read_with(&visual.cx, |v, _| assert!(v.navigation.is_settings()));
        },
    );
}

#[gpui::test]
fn running_activity_without_accessibility_keeps_the_app_switch_explanation_visible(
    cx: &mut TestAppContext,
) {
    use gpui::test::{TestQueryExt, TestWindowExt};
    with_controls(
        cx,
        |v, _, cx| {
            v.activity_authorized = Some(false);
            v.recording.statuses.insert(
                host::protocol::SensorId::Activity,
                host::protocol::Status {
                    phase: host::protocol::Phase::Running,
                    ..Default::default()
                },
            );
            cx.notify();
        },
        |view, visual, _| {
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert!(
                    window
                        .find_by_label("Limited computer activity access")
                        .bounds()
                        .size
                        .width
                        > px(0.)
                );
            });
            // The native collector keeps app-switch events flowing when Accessibility
            // is denied, while exposing its reduced capabilities as Failed.
            visual.update(|window, cx| {
                view.update(cx, |v, cx| {
                    v.recording
                        .statuses
                        .get_mut(&host::protocol::SensorId::Activity)
                        .unwrap_or_else(|| panic!("Missing activity status"))
                        .phase = host::protocol::Phase::Failed;
                    cx.notify();
                });
                window.render_frame(cx);
                assert!(
                    window
                        .find_by_label("Limited computer activity access")
                        .bounds()
                        .size
                        .width
                        > px(0.)
                );
            });
            for (activity, audio, authorized) in [
                (
                    host::protocol::Phase::Stopped,
                    host::protocol::Phase::Running,
                    Some(false),
                ),
                (
                    host::protocol::Phase::Running,
                    host::protocol::Phase::Stopped,
                    Some(true),
                ),
            ] {
                visual.update(|window, cx| {
                    view.update(cx, |v, cx| {
                        v.recording
                            .statuses
                            .get_mut(&host::protocol::SensorId::Activity)
                            .unwrap_or_else(|| panic!("Missing activity status"))
                            .phase = activity;
                        v.recording.statuses.insert(
                            host::protocol::SensorId::Audio,
                            host::protocol::Status {
                                phase: audio,
                                ..Default::default()
                            },
                        );
                        v.activity_authorized = authorized;
                        cx.notify();
                    });
                    window.render_frame(cx);
                    assert!(window.try_find("activity-accessibility-hint").is_none());
                });
            }
        },
    );
}

#[gpui::test]
fn selected_speech_is_outlined_while_only_streaming_speech_is_dimmed(cx: &mut TestAppContext) {
    use gpui::Styled;
    probe(cx, |v, window, cx| {
        for theme in [super::ThemeMode::Light, super::ThemeMode::Dark] {
            super::Theme::change(theme, Some(window), cx);
            for speaker in ["Me", "Them"] {
                for utterance_id in [None, Some(42)] {
                    for marked in [false, true] {
                        let utterance = super::TranscriptBubble {
                            utterance_id,
                            source: if speaker == "Me" {
                                "microphone"
                            } else {
                                "system"
                            }
                            .into(),
                            time: v.span.from,
                            speaker: speaker.into(),
                            text: "Readable selected speech".into(),
                        };
                        let mut bubble = v.speech_bubble(&utterance, marked, cx);
                        let style = bubble.style();
                        let expected = if marked {
                            gpui::rgb(0x8dbdeb).into()
                        } else {
                            gpui::transparent_black()
                        };
                        assert_eq!(style.border_color, Some(expected));
                        assert_eq!(style.opacity, utterance_id.is_none().then_some(0.65));
                    }
                }
            }
        }
    });
}

#[gpui::test]
fn historical_midnight_gap_does_not_expand_the_displayed_day_into_an_invalid_extent(
    cx: &mut TestAppContext,
) {
    use chrono::TimeZone;
    probe(cx, |v, _, _| {
        let day = chrono::NaiveDate::from_ymd_opt(1893, 4, 1)
            .unwrap_or_else(|| panic!("Invalid historical calendar date"));
        let midnight = day
            .and_hms_opt(0, 0, 0)
            .unwrap_or_else(|| panic!("Invalid midnight"));
        assert!(
            chrono_tz::Europe::Berlin
                .from_local_datetime(&midnight)
                .single()
                .is_none()
        );
        v.selected_day = day;
        v.span = Span {
            from: 1000,
            to: 2000,
        };
        v.recorded_activity = vec![(Span { from: 0, to: 3000 }, 1)];
        v.include_recorded_extent();
        assert_eq!(
            v.span,
            Span {
                from: 1000,
                to: 2000
            }
        );
    });
}

#[gpui::test]
fn minimap_legend_tooltips_show_each_speaker_and_close_without_changing_selection(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |_, _, _| {},
        |view, visual, _| {
            for (index, label) in ["Me", "Them", "Computer activity"].into_iter().enumerate() {
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    let dot = window.find(("minimap-color", index));
                    assert_eq!(dot.label(), Some(format!("{label} legend").as_str()));
                    window.hover(("minimap-color", index), cx);
                });
                visual.run_until_parked();
                visual
                    .cx
                    .background_executor
                    .advance_clock(std::time::Duration::from_millis(600));
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    let tooltip = window.find("minimap-legend-tooltip");
                    assert_eq!(tooltip.label(), Some(label));
                    assert!(tooltip.visible());
                });
                visual.simulate_mouse_move(point(px(600.), px(20.)), None, Default::default());
                visual
                    .cx
                    .background_executor
                    .advance_clock(std::time::Duration::from_millis(600));
                visual.run_until_parked();
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    assert!(window.try_find("minimap-legend-tooltip").is_none());
                });
                view.read_with(&visual.cx, |v, _| assert!(v.selection.is_none()));
            }
        },
    );
}

#[gpui::test]
fn talk_and_activity_focus_keep_two_maps_but_show_one_timeline(cx: &mut TestAppContext) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, _, cx| {
            let time = v.span.from;
            v.utterances = vec![Utterance {
                id: 701,
                time,
                speaker: "Me".into(),
                text: "A spoken sentence".into(),
            }];
            v.activities = vec![crate::activity::ActivityEntry {
                id: 702,
                event: std::sync::Arc::new(crate::activity::ActivityPayload {
                    event_id: "focus-activity".into(),
                    time: time + 1000,
                    application: "Chrome".into(),
                    action: "navigation".into(),
                    window: "A page".into(),
                    ..Default::default()
                }),
            }];
            v.entries = vec![super::TimelineEntry {
                id: 703,
                time: time + 2000,
                utterance_id: None,
                body: "Shared note".into(),
                breakpoint: false,
                label: String::new(),
            }];
            cx.notify();
        },
        |view, visual, _| {
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("day-minimap").is_some());
                assert!(window.try_find("activity-minimap").is_some());
                assert!(window.try_find(("utterance", 701usize)).is_some());
                assert!(window.try_find(("activity-row", 702usize)).is_none());
                assert!(window.try_find(("timeline-entry", 703usize)).is_some());
            });
            let day = view.read_with(&visual.cx, |v, _| v.selected_day);
            click_control(visual, "focus-activity");
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert!(window.try_find(("utterance", 701usize)).is_none());
                assert!(window.try_find(("activity-row", 702usize)).is_some());
                assert!(window.try_find(("timeline-entry", 703usize)).is_some());
            });
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.timeline_focus, super::TimelineFocus::Activity);
                assert_eq!(v.selected_day, day);
                assert_eq!(v.utterances.len(), 1);
                assert_eq!(v.activities.len(), 1);
            });
            click_control(visual, "focus-talk");
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert!(window.try_find(("utterance", 701usize)).is_some());
                assert!(window.try_find(("activity-row", 702usize)).is_none());
            });
        },
    );
}

#[gpui::test]
fn each_minimap_previews_its_own_channel_and_inactive_preview_switches_focus(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, _, cx| {
            let time = v.span.from;
            v.utterances = vec![Utterance {
                id: 801,
                time,
                speaker: "Me".into(),
                text: "Speech only".into(),
            }];
            v.activities = vec![crate::activity::ActivityEntry {
                id: 802,
                event: std::sync::Arc::new(crate::activity::ActivityPayload {
                    event_id: "lens-activity".into(),
                    time: time + 1000,
                    application: "Chrome".into(),
                    action: "navigation".into(),
                    window: "Activity only".into(),
                    ..Default::default()
                }),
            }];
            v.entries.clear();
            cx.notify();
        },
        |view, visual, effects| {
            for (rail, expected, absent) in [
                (
                    "day-minimap",
                    "preview-Message(801)",
                    "preview-Activity(802)",
                ),
                (
                    "activity-minimap",
                    "preview-Activity(802)",
                    "preview-Message(801)",
                ),
            ] {
                let location = visual.update(|window, cx| {
                    window.render_frame(cx);
                    window.find(rail).bounds().center()
                });
                visual.simulate_mouse_move(location, None, Default::default());
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    assert!(window.try_find(expected).is_some(), "Missing {expected}");
                    assert!(window.try_find(absent).is_none(), "Leaked {absent}");
                });
            }
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.timeline_focus, super::TimelineFocus::Talk)
            });
            let target =
                visual.update(|window, _| window.find("preview-Activity(802)").bounds().center());
            visual.simulate_mouse_move(target, None, Default::default());
            visual.simulate_click(target, Default::default());
            for _ in 0..3 {
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    for callback in std::mem::take(&mut *effects.frames.borrow_mut()) {
                        callback(window, cx);
                    }
                });
                visual.run_until_parked();
            }
            view.read_with(&visual.cx, |v, _| {
                assert_eq!(v.timeline_focus, super::TimelineFocus::Activity);
                assert!(v.pending_preview_jump.is_none());
                assert!(v.hover_minimap.is_none());
                assert!(!v.scroll_to_live);
            });
        },
    );
}

#[gpui::test]
fn focus_switch_preserves_independent_scroll_and_clears_stale_gestures(cx: &mut TestAppContext) {
    probe(cx, |v, _, cx| {
        v.at_live_edge = false;
        v.scroll.set_offset(point(px(0.), px(-20.)));
        let selection = Span {
            from: v.span.from,
            to: v.span.from + 1000,
        };
        v.selection = Some(selection);
        v.hover_minimap = Some((v.span.from, 100.));
        v.hover_insert = Some((v.span.from, 100.));
        v.time_menu = Some((v.span.from, point(px(100.), px(100.))));
        v.focus_timeline(super::TimelineFocus::Activity, cx);
        assert_eq!(v.other_scroll.offset().y, px(-20.));
        assert_eq!(v.scroll.offset().y, px(0.));
        assert!(v.hover_minimap.is_none() && v.hover_insert.is_none() && v.time_menu.is_none());
        assert_eq!(v.selection, Some(selection));
        assert!(!v.scroll_to_live);
        v.scroll.set_offset(point(px(0.), px(-60.)));
        v.focus_timeline(super::TimelineFocus::Talk, cx);
        assert_eq!(v.scroll.offset().y, px(-20.));
        assert_eq!(v.other_scroll.offset().y, px(-60.));
        v.focus_timeline(super::TimelineFocus::Talk, cx);
        assert_eq!(v.scroll.offset().y, px(-20.));
        v.switch_day(v.selected_day - chrono::Duration::days(1), cx);
        assert_eq!(v.other_scroll.offset().y, px(0.));
        assert!(v.pending_preview_jump.is_none());
    });
}

#[gpui::test]
fn solo_bubbles_center_on_the_ruler_and_split_when_a_second_person_replies(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, _, cx| {
            v.utterances = vec![Utterance {
                id: 901,
                time: v.span.from,
                speaker: "Me".into(),
                text: "A solo thought".into(),
            }];
            v.drafts.clear();
            cx.notify();
        },
        |view, visual, _| {
            let assert_solo = |visual: &mut gpui::VisualTestContext| {
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    let me = window.find(("utterance", 901usize)).bounds();
                    assert!(
                        (me.center().x - window.find("transcript-track").bounds().center().x).abs()
                            < px(1.),
                        "Solo bubble missed the timeline center"
                    );
                    assert!(
                        me.size.width > px(300.),
                        "Solo bubble became too narrow for readable text"
                    );
                });
            };
            assert_solo(visual);
            visual.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.drafts = vec![crate::LiveUtterance {
                        source: "system audio".into(),
                        time: v.span.from + 1000,
                        text: "Listening…".into(),
                    }];
                    cx.notify();
                })
            });
            assert_solo(visual);
            visual.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.drafts[0].text = "A second person replies".into();
                    cx.notify();
                })
            });
            visual.update(|window, cx| {
                window.render_frame(cx);
                let axis = window.find("transcript-track").bounds().center().x;
                let me = window.find(("utterance", 901usize)).bounds();
                let them = window.find("live-utterance-system audio").bounds();
                assert!(me.left() > axis && them.right() < axis);
                assert!((me.size.width - them.size.width).abs() < px(1.));
            });
        },
    );
}

#[gpui::test]
fn chat_layout_keeps_rails_at_the_edge_and_controls_at_the_bottom(cx: &mut TestAppContext) {
    use gpui::test::TestWindowExt;
    with_controls(
        cx,
        |v, _, cx| {
            v.utterances = vec![Utterance {
                id: 980,
                time: v.span.from,
                speaker: "Me".into(),
                text: "A clear chat bubble".into(),
            }];
            v.utterance_ends.insert(980, v.span.from + 1000);
            cx.notify();
        },
        |view, visual, _| {
            let time = view.read_with(&visual.cx, |v, _| v.span.from);
            visual.update(|window, cx| {
                window.render_frame(cx);
                let rail = window.find("activity-minimap").bounds();
                let root = window.find("recorder").bounds();
                assert!((root.right() - rail.right()).abs() <= px(10.));
                let talk = window.find("day-minimap").bounds();
                let hour = window.find(("minimap-hour", time as usize)).bounds();
                assert!(hour.left() >= talk.left() && hour.right() <= talk.left() + px(36.));
                assert!(
                    talk.right() < rail.left(),
                    "The shared time scale must precede both minimaps"
                );
                let bubble = window.find(("utterance", 980usize)).bounds();
                let avatar = window.find(("speaker-avatar", time as usize)).bounds();
                assert!(avatar.left() >= bubble.left() && avatar.right() <= bubble.right());
                assert!(avatar.top() >= bubble.top() && avatar.bottom() <= bubble.bottom());
                assert_eq!(
                    window.find(("speech-time", time as usize)).label(),
                    Some("Speech time 00:00:00–00:00:01")
                );
                assert!(window.try_find("send-note").is_none());
                assert!(window.try_find("comment-at-time").is_none());
                let primary = window.find("record-control").bounds();
                for id in ["sensor-audio", "sensor-transcript", "sensor-activity"] {
                    let pill = window.find(id).bounds();
                    assert!(pill.top() >= primary.bottom());
                    assert!(pill.size.height <= px(30.));
                }
                assert!(window.try_find("capture-next-start").is_none());
            });
        },
    );
}
#[gpui::test]
fn account_photo_arrives_without_blocking_the_view(cx: &mut TestAppContext) {
    probe(cx, |v, _, cx| {
        let (tx, rx) = std::sync::mpsc::channel();
        v.account_photo_rx = Some(rx);
        v.tick(cx);
        assert!(v.account_photo.is_none());
        tx.send(Some(image::RgbaImage::new(2, 2))).unwrap();
        v.tick(cx);
        assert!(v.account_photo.is_some());
        assert!(v.account_photo_rx.is_none());
    });
}

#[gpui::test]
fn reopening_restores_capture_choice_without_starting_it(cx: &mut TestAppContext) {
    use gpui::test::TestWindowExt;
    with_saved_controls(
        cx,
        |store| {
            crate::startup::CaptureChoices {
                audio: false,
                transcript: true,
                activity: false,
            }
            .save(&store.path().with_extension("capture.json"))
            .unwrap();
        },
        |v, _, _| {
            assert_eq!(v.capture_modes, [false, true]);
            assert_eq!(v.recording.selected, [true, false]);
            assert!(!v.recording.is_running());
        },
        |_, visual, _| {
            visual.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window.find("record-control").label(),
                    Some("Start selected sensors")
                );
                assert!(window.try_find("capture-next-start").is_none());
                assert!(window.try_find("sensor-transcript").is_some());
            });
        },
    );
}

#[gpui::test]
fn replaced_transcript_removes_old_cached_bubbles_and_updates_the_calendar(
    cx: &mut TestAppContext,
) {
    let (mut client, stream) = host::Client::canned();
    stream
        .event(host::client::Event::TranscriptDeleted(888))
        .unwrap();
    // The message already existed when the GUI opened.
    client.poll(); // Keep the client adapter warmed up, then deliver the actual delete.
    stream
        .event(host::client::Event::TranscriptDeleted(888))
        .unwrap();
    probe(cx, |v, _, cx| {
        let time = v.span.from;
        v.utterances = vec![Utterance {
            id: 888,
            time,
            speaker: "Me".into(),
            text: "Old live words".into(),
        }];
        v.word_counts.insert(super::day_for(time), 3);
        v.utterance_ends.insert(888, time + 1000);
        v.recording = client;
        v.poll_recording(cx);
        assert!(v.utterances.is_empty());
        assert!(!v.utterance_ends.contains_key(&888));
        assert_eq!(v.word_counts[&super::day_for(time)], 0);
    });
}

#[gpui::test]
fn switching_days_rejects_late_activity_and_keeps_new_live_events(cx: &mut TestAppContext) {
    probe(cx, |v, _, cx| {
        let old_day = v.selected_day;
        let old_request = v.activity_day_request;
        let day = old_day - chrono::Duration::days(1);
        v.switch_day(day, cx);
        assert_eq!(v.selected_day, day);
        assert!(v.activity_loading);
        v.finish_day_activity(old_request, old_day, Err(anyhow::anyhow!("stale load")), cx);
        assert!(v.activity_loading);
        assert!(!v.status.contains("stale load"));
        let entry = crate::activity::ActivityEntry {
            id: 9876,
            event: std::sync::Arc::new(crate::activity::ActivityPayload {
                event_id: "day-load-live".into(),
                time: v.span.from + 1000,
                application: "Chrome".into(),
                action: "navigation".into(),
                ..Default::default()
            }),
        };
        v.activities.push(entry.clone());
        v.finish_day_activity(v.activity_day_request, day, Ok(vec![entry]), cx);
        assert!(!v.activity_loading);
        assert_eq!(v.activities.len(), 1);
        v.finish_day_activity(
            v.activity_day_request,
            day,
            Err(anyhow::anyhow!("disk error")),
            cx,
        );
        assert!(v.status.contains("disk error"));
    });
}

#[gpui::test]
fn a_short_interruption_sits_beside_the_long_speech_with_two_speaker_marks(
    cx: &mut TestAppContext,
) {
    use gpui::test::TestWindowExt;
    for dark in [false, true] {
        with_controls(
            cx,
            |v, window, cx| {
                gpui::component::Theme::change(
                    if dark {
                        gpui::component::ThemeMode::Dark
                    } else {
                        gpui::component::ThemeMode::Light
                    },
                    Some(window),
                    cx,
                );
                let time = v.span.from + 60_000;
                v.utterances = vec![
                Utterance { id: 1901, time, speaker: "Them".into(), text: "Please keep sharing the feedback. This longer passage continues while the other person briefly replies, then finishes the sentence.".repeat(3) },
                Utterance { id: 1902, time: time + 12_000, speaker: "Me".into(), text: "Yep, perfect".into() },
                Utterance { id: 1903, time: time + 25_000, speaker: "Them".into(), text: "Then let's be in touch. Thank you.".into() },
            ];
                v.utterance_ends = [
                    (1901, time + 24_000),
                    (1902, time + 13_000),
                    (1903, time + 28_000),
                ]
                .into();
                v.drafts.clear();
                cx.notify();
            },
            |view, visual, _| {
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    let long = window.find(("utterance", 1901usize)).bounds();
                    let short = window.find(("utterance", 1902usize)).bounds();
                    let after = window.find(("utterance", 1903usize)).bounds();
                    assert!(
                        short.top() > long.top(),
                        "Interruption starts too early: {long:?} {short:?}"
                    );
                    assert!(
                        short.top() < long.bottom(),
                        "Interruption was placed after the long speech: {long:?} {short:?}"
                    );
                    assert!(long.right() <= short.left());
                    assert!(after.top() >= long.bottom().max(short.bottom()));
                    let time = view.read(cx).utterances[1].time;
                    let marker = window.find(gpui::SharedString::from(format!(
                        "speech-range-microphone-{time}"
                    )));
                    assert!(marker.bounds().size.height > px(0.));
                    assert!(
                        window
                            .try_find(("speech-overlap-range", time as usize))
                            .is_none()
                    );
                });
            },
        );
    }
}

#[gpui::test]
fn overlap_rows_fit_the_text_instead_of_stretching_every_interval(cx: &mut TestAppContext) {
    use gpui::test::TestWindowExt;
    let mut normal_height = px(0.);
    for overlapping in [false, true] {
        with_controls(
            cx,
            |v, _, cx| {
                let time = v.span.from + 60_000;
                v.utterances = vec![
                Utterance { id: 2901, time, speaker: "Them".into(), text: "Still find something, please share it. Let's be in touch. Thank you, bye bye.".into() },
                Utterance { id: 2902, time: time + if overlapping { 2000 } else { 10_000 }, speaker: "Me".into(), text: "Yeah, thanks a lot. Have a great day and see you later. Bye bye.".into() },
            ];
                v.utterance_ends = [
                    (2901, time + 9000),
                    (2902, time + if overlapping { 8000 } else { 16_000 }),
                ]
                .into();
                v.drafts.clear();
                cx.notify();
            },
            |view, visual, _| {
                visual.update(|window, cx| {
                    window.render_frame(cx);
                    if overlapping {
                        let time = view.read(cx).utterances[0].time;
                        let group = window.find(("speech-overlap", time as usize)).bounds();
                        assert!(
                            group.size.height <= normal_height + px(24.),
                            "Overlapping bubbles gained empty space: {:?} vs {:?}",
                            group.size.height,
                            normal_height
                        );
                    } else {
                        normal_height = window.find(("utterance", 2901usize)).bounds().size.height
                            + window.find(("utterance", 2902usize)).bounds().size.height;
                    }
                });
            },
        );
    }
}

#[gpui::test]
fn context_card_controls_fit_the_sidebar_in_both_themes(cx: &mut TestAppContext) {
    use gpui::test::{TestQueryExt, TestWindowExt};
    with_controls(
        cx,
        |v, window, cx| {
            v.start_context(
                chrono::Utc::now().timestamp_millis() - 1000,
                None,
                window,
                cx,
            )
        },
        |view, visual, _| {
            let id = view.read_with(&visual.cx, |v, _| v.context_sessions[0].id.clone());
            for theme in [super::ThemeMode::Light, super::ThemeMode::Dark] {
                visual.update(|window, cx| {
                    super::Theme::change(theme, Some(window), cx);
                    window.render_frame(cx);
                    let card = window.find(format!("context-{id}")).bounds();
                    for key in [
                        format!("copy-context-{id}"),
                        format!("context-toggle-{id}"),
                        format!("context-finish-{id}"),
                        format!("context-delete-{id}"),
                    ] {
                        let bounds = window.find(key).bounds();
                        assert!(bounds.size.width > px(0.));
                        assert!(
                            bounds.left() >= card.left() && bounds.right() <= card.right(),
                            "Context control overflowed the sidebar"
                        );
                    }
                    assert!(
                        window
                            .find_by_label("Copy context prompt")
                            .bounds()
                            .size
                            .height
                            > px(0.)
                    );
                });
            }
        },
    );
}
