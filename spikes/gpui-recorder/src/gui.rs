#![deny(clippy::unwrap_used, clippy::expect_used)]
extern crate gpui_kit as gpui;
use crate::*;
use chrono::Datelike as _;
use gpui::base::TestSupportExt;
use gpui::component::{
    button::*,
    plot::{IntoPlot, Plot},
    radio::{Radio, RadioGroup},
    select::{Select, SelectEvent, SelectState},
    switch::Switch,
    tooltip::Tooltip,
    *,
};
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_kit_assets::IconName as AppIcon;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
};
#[path = "slices/activity/ui.rs"]
mod activity_ui;
#[path = "slices/audio/ui.rs"]
mod audio_ui;
#[path = "gui_effects.rs"]
mod effects;
#[cfg(not(test))]
use gpui::application as desktop_application;
#[cfg(test)]
#[path = "../tests/support/canned_application.rs"]
mod application_runtime;
#[cfg(test)]
use application_runtime::application as desktop_application;
#[cfg(test)]
#[path = "../tests/support/canned_tray.rs"]
mod tray_icon;

// Muted blue, warm yellow, and lime palette shared by bars and labels.
const ME_COLOR: u32 = 0x8dbdeb;
const THEM_COLOR: u32 = 0xf2df73;
const BOTH_COLOR: u32 = 0xb5d46b;

fn copyable(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    time: i64,
    part: u64,
    focus: FocusHandle,
) -> Div {
    div()
        .min_w_0()
        .capture_any_mouse_down(move |event, window, cx| {
            if event.button == MouseButton::Left {
                focus.focus(window, cx);
            }
        })
        .child(
            gpui::base::SelectableText::new(id, text)
                .document_order((time.max(0) as u64).saturating_mul(64).saturating_add(part)),
        )
}

// Keep previously authored breakpoint labels as comments without exposing the
// retired feature or showing internal range endpoints as empty timeline rows.
fn comment_entry(mut entry: TimelineEntry) -> Option<TimelineEntry> {
    if entry.breakpoint {
        entry.body = [entry.label.trim(), entry.body.trim()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        entry.breakpoint = false;
    }
    (!entry.body.trim().is_empty()).then_some(entry)
}

fn utterance_time_range(from: i64, to: Option<i64>, streaming: bool) -> String {
    let clock = |time| {
        chrono::DateTime::from_timestamp_millis(time)
            .unwrap_or_default()
            .with_timezone(&chrono_tz::Europe::Berlin)
            .format("%H:%M:%S")
            .to_string()
    };
    format!(
        "{}–{}",
        clock(from),
        to.map(clock).unwrap_or_else(|| if streaming {
            "live".into()
        } else {
            "end unknown".into()
        })
    )
}

fn utterance_time_label(from: i64, to: Option<i64>, streaming: bool) -> String {
    let clock = local(from, false);
    if streaming {
        return format!("{clock} · live");
    }
    let Some(to) = to else {
        return clock;
    };
    let seconds = to.saturating_sub(from).max(0).saturating_add(999) / 1000;
    let duration = if seconds < 60 {
        format!("{seconds} sec")
    } else if seconds % 60 == 0 {
        format!("{} min", seconds / 60)
    } else {
        format!("{} min {} sec", seconds / 60, seconds % 60)
    };
    format!("{clock} · {duration}")
}

fn day_for(time: i64) -> chrono::NaiveDate {
    chrono::DateTime::from_timestamp_millis(time)
        .unwrap_or_default()
        .with_timezone(&chrono_tz::Europe::Berlin)
        .date_naive()
}
fn appearance_color(light: u32, cx: &App) -> Hsla {
    let value = if cx.theme().is_dark() {
        match light {
            0xffffff => 0x181a1e,
            0x27272a => 0xe8ebef,
            0x71717a => 0xa3aab5,
            0xf0f2f4 => 0x282c33,
            0xf8fafb | 0xf8f9fa | 0xf7f8f8 => 0x21242a,
            0xe7e9ec | 0xe7e7eb | 0xeeeef0 | 0xd4d4d8 | 0xdde1e5 => 0x363c46,
            0xedf4fb | 0xedf2f6 => 0x24364a,
            0xadc5dd | 0xb9cfe2 => 0x527397,
            0x586c82 => 0xa8c4e2,
            0x6b8faf => 0x96bfe6,
            0x548ed0 => 0x78ade9,
            _ => light,
        }
    } else {
        light
    };
    rgb(value).into()
}

fn speech_mark_color(color: u32, cx: &App) -> Hsla {
    match color {
        ME_COLOR => rgb(Recorder::speech_background(true, cx)).into(),
        THEM_COLOR => rgb(Recorder::speech_background(false, cx)).into(),
        _ => appearance_color(color, cx),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TimelineFocus {
    #[default]
    Talk,
    Activity,
}
impl TimelineFocus {
    fn label(self) -> &'static str {
        match self {
            Self::Talk => "Talk",
            Self::Activity => "Activity",
        }
    }
}

#[derive(IntoPlot)]
struct MiniMap {
    samples: Vec<Sample>,
    recorded: Vec<(Span, u8)>,
    span: Span,
    notes: Vec<Note>,
    entries: Vec<TimelineEntry>,
    utterances: Vec<Utterance>,
    selection: Option<Span>,
    viewport: Option<Span>,
    activity_times: Vec<i64>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}
impl Plot for MiniMap {
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        self.bounds.set(bounds);
        for (mark, color) in self.marks(bounds.size.width.as_f32(), bounds.size.height.as_f32()) {
            window.paint_quad(fill(
                Bounds::new(bounds.origin + mark.origin, mark.size),
                speech_mark_color(color, cx),
            ));
        }
    }
}
impl MiniMap {
    fn marks(&self, width: f32, height: f32) -> Vec<(Bounds<Pixels>, u32)> {
        let activity = if self.recorded.is_empty() {
            activity_runs(&self.samples)
        } else {
            self.recorded.clone()
        };
        // A sparse rail, with one short mark per screen row. Empty time stays
        // neutral; distinct turns in the same row do not invent an overlap.
        let rows = (height / 8.).floor().max(1.) as usize;
        let mut marks = Vec::with_capacity(rows);
        let duration = (self.span.to - self.span.from).max(1);
        for index in 0..rows {
            let from = self.span.from + (duration as f64 * index as f64 / rows as f64) as i64;
            let to = self.span.from + (duration as f64 * (index + 1) as f64 / rows as f64) as i64;
            let contains = |time: i64| time >= from && time < to;
            let intersects = |span: Span| span.from < to && span.to > from;
            let mut coverage = [0_i64; 4];
            for (span, state) in &activity {
                if intersects(*span) {
                    coverage[usize::from((*state).min(3))] += span.to.min(to) - span.from.max(from);
                }
            }
            let speaker = if coverage[3] > 0 {
                3
            } else if coverage[1] > 0 || coverage[2] > 0 {
                if coverage[1] >= coverage[2] { 1 } else { 2 }
            } else {
                self.utterances
                    .iter()
                    .find(|u| contains(u.time))
                    .map(|u| {
                        if u.speaker.eq_ignore_ascii_case("Me") {
                            1
                        } else {
                            2
                        }
                    })
                    .unwrap_or(0)
            };
            let note = self
                .entries
                .iter()
                .any(|entry| !entry.breakpoint && contains(entry.time))
                || self
                    .notes
                    .iter()
                    .any(|note| contains(note.span.from) || contains(note.span.to));
            let color = if note {
                0x9b79c6
            } else {
                match speaker {
                    1 => ME_COLOR,
                    2 => THEM_COLOR,
                    3 => ME_COLOR,
                    _ if self.activity_times.iter().any(|time| contains(*time)) => 0x62b3a1,
                    _ => 0xd4d4d8,
                }
            };
            let selected = self.selection.is_some_and(intersects);
            let visible = self.viewport.is_some_and(intersects);
            let tick_width: f32 = if selected {
                22.
            } else if visible {
                18.
            } else {
                12.
            };
            let tick_width = tick_width.min(width);
            let color = if visible && color == 0xd4d4d8 {
                0x71717a
            } else {
                color
            };
            if speaker == 3 && !note {
                let half = (tick_width - 2.) / 2.;
                for (offset, color) in [(0., ME_COLOR), (half + 2., THEM_COLOR)] {
                    marks.push((
                        Bounds::new(
                            point(
                                px((width - tick_width) / 2. + offset),
                                px((index as f32 + 0.5) * height / rows as f32),
                            ),
                            size(px(half), px(2.)),
                        ),
                        color,
                    ));
                }
            } else {
                marks.push((
                    Bounds::new(
                        point(
                            px((width - tick_width) / 2.),
                            px((index as f32 + 0.5) * height / rows as f32),
                        ),
                        size(px(tick_width), px(2.)),
                    ),
                    color,
                ));
            }
        }
        marks
    }
}
struct Recorder {
    text_focus: FocusHandle,
    store: Store,
    context_manager: Option<context::Manager>,
    context_sessions: Vec<context::Session>,
    context_error: Option<String>,
    copied_context: Option<String>,
    context_poll: std::time::Instant,
    samples: Vec<Sample>,
    span: Span,
    utterances: Vec<Utterance>,
    utterance_ends: BTreeMap<i64, i64>,
    notes: Vec<Note>,
    sidebar_collapsed: bool,
    headless: bool,
    effects: Rc<dyn effects::Effects>,
    editing_note: Option<Note>,
    recording: host::Client,
    capture_choices: startup::CaptureChoices,
    capture_modes: [bool; 2],
    shutdown: shutdown::State,
    shutdown_dialog: bool,
    meter_levels: [f32; 5],
    modal_background: Option<std::sync::Arc<RenderImage>>,
    account_photo: Option<std::sync::Arc<RenderImage>>,
    account_photo_rx: Option<std::sync::mpsc::Receiver<Option<image::RgbaImage>>>,
    tray: Option<tray_icon::TrayIcon>,
    navigation: navigation::Navigation,
    all_samples: Vec<Sample>,
    selected_day: chrono::NaiveDate,
    calendar_today: chrono::NaiveDate,
    calendar_month: chrono::NaiveDate,
    activity_day_request: u64,
    activity_loading: bool,
    recorded_activity: Vec<(Span, u8)>,
    scroll_to_live: bool,
    at_live_edge: bool,
    entries: Vec<TimelineEntry>,
    annotation_anchor: Option<(i64, Pixels)>,
    drafts: Vec<LiveUtterance>,
    engine: usize,
    input_device: Entity<SelectState<Vec<SharedString>>>,
    output_device: Entity<SelectState<Vec<SharedString>>>,
    audio_settings_path: PathBuf,
    setup_path: PathBuf,
    startup_path: PathBuf,
    startup: startup::Options,
    startup_error: Option<String>,
    auto_start_pending: bool,
    idle_timer: startup::IdleTimer,
    login_status: i32,
    login_checked: std::time::Instant,
    permissions: setup::Permissions,
    device_tests: device_test::Tests,
    selection: Option<Span>,
    drag: Option<(RangeGesture, bool)>,
    context_range: (usize, usize),
    status: String,
    capture_problem: Option<recording::CaptureProblem>,
    activity_capture: activity::Capture,
    word_counts: BTreeMap<chrono::NaiveDate, usize>,
    replies: BTreeMap<i64, Vec<String>>,
    own_activity: activity::OwnActivity,
    activity_settings_path: PathBuf,
    activities: Vec<activity::ActivityEntry>,
    expanded_app_visits: std::collections::BTreeSet<i64>,
    activity_authorized: Option<bool>,
    activity_error: Option<String>,
    show_capture_details: bool,
    chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    activity_chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    timeline_focus: TimelineFocus,
    hover_focus: TimelineFocus,
    pending_preview_jump: Option<(minimap::Target, i64)>,
    other_scroll: ScrollHandle,
    track_bounds: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    row_anchors: Rc<RefCell<BTreeMap<i64, Bounds<Pixels>>>>,
    last_scroll_offset: Point<Pixels>,
    hover_insert: Option<(i64, f32)>,
    time_menu: Option<(i64, Point<Pixels>)>,
    range_start: Option<i64>,
    pending_connection: Option<(i64, i64)>,
    minimap_scrolling: bool,
    hover_minimap: Option<(i64, f32)>,
    lens_hover: minimap::Hover,
    preview_anchors: Rc<RefCell<BTreeMap<minimap::Target, Bounds<Pixels>>>>,
}
impl Recorder {
    fn selectable(
        &self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        time: i64,
        part: u64,
    ) -> Div {
        copyable(id, text, time, part, self.text_focus.clone())
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        store: Store,
        samples: Vec<Sample>,
        span: Span,
        utterances: Vec<Utterance>,
        notes: Vec<Note>,
        effects: Rc<dyn effects::Effects>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_client(
            store, samples, span, utterances, notes, None, effects, window, cx,
        )
    }
    fn new_with_client(
        store: Store,
        samples: Vec<Sample>,
        span: Span,
        utterances: Vec<Utterance>,
        notes: Vec<Note>,
        fixture_client: Option<host::Client>,
        effects: Rc<dyn effects::Effects>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let headless = fixture_client.is_some();

        Theme::sync_system_appearance(Some(window), cx);
        cx.observe_window_appearance(window, |_, window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
            cx.notify();
        })
        .detach();
        let recorder = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = recorder.update(cx, |this, cx| this.request_shutdown(window, cx));
            false
        });
        if !headless {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(80))
                        .await;
                    if shutdown::take_quit_request() {
                        let _ = this
                            .update_in(cx, |this, window, cx| this.request_shutdown(window, cx));
                    }
                    if this
                        .update(cx, |this, cx| {
                            this.tick(cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        let audio_settings_path = store.path().with_extension("audio.json");
        let preferences = audio_settings::AudioSettings::load(&audio_settings_path);
        let make_select = |output, selected: &str, window: &mut Window, cx: &mut Context<Self>| {
            let mut names = if headless {
                vec![audio_settings::SYSTEM_DEFAULT.into()]
            } else {
                effects
                    .devices(output)
                    .unwrap_or_else(|_| vec![audio_settings::SYSTEM_DEFAULT.into()])
            };
            // Preserve disconnected choices without silently choosing another device.
            if !names.iter().any(|name| name == selected) {
                names.push(selected.to_owned());
            }
            let index = names.iter().position(|name| name == selected).unwrap_or(0);
            cx.new(|cx| {
                SelectState::new(
                    names
                        .into_iter()
                        .map(SharedString::from)
                        .collect::<Vec<_>>(),
                    Some(IndexPath::new(index)),
                    window,
                    cx,
                )
            })
        };
        let input_device = make_select(false, &preferences.input, window, cx);
        let output_device = make_select(true, &preferences.output, window, cx);
        for (device, output) in [(&input_device, false), (&output_device, true)] {
            cx.subscribe(
                device,
                move |this, _, _: &SelectEvent<Vec<SharedString>>, cx| {
                    let preferences = audio_settings::AudioSettings {
                        retain_audio: this.capture_modes[0],
                        transcribe: this.capture_modes[1],
                        model: local_audio::ModelChoice::ALL[this.engine],
                        input: this
                            .input_device
                            .read(cx)
                            .selected_value()
                            .map(ToString::to_string)
                            .unwrap_or_else(|| audio_settings::SYSTEM_DEFAULT.into()),
                        output: this
                            .output_device
                            .read(cx)
                            .selected_value()
                            .map(ToString::to_string)
                            .unwrap_or_else(|| audio_settings::SYSTEM_DEFAULT.into()),
                    };
                    this.device_tests.cancel();
                    if output {
                        this.permissions.invalidate_output();
                    }
                    let switched = this.recording.set_devices(&preferences);
                    this.status = preferences
                        .save(&this.audio_settings_path)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| {
                            if switched {
                                "Switching audio device…".into()
                            } else {
                                String::new()
                            }
                        });
                    cx.notify();
                },
            )
            .detach();
        }
        let recorded_activity = store.recorded_activity().unwrap_or_default();
        let today = chrono::Utc::now()
            .with_timezone(&chrono_tz::Europe::Berlin)
            .date_naive();
        let initial_day = today;
        let setup_path = store.path().with_extension("setup.json");
        let startup_path = store.path().with_extension("startup.json");
        let activity_settings_path = store.path().with_extension("activity.json");
        let own_activity = activity::OwnActivity::load(&activity_settings_path);
        let startup = startup::Options::load(&startup_path);
        let auto_start_pending =
            startup.record_on_launch && std::env::var_os("WORKLOG_AUDIO_FIXTURE").is_none();
        let context_manager = context::Manager::open(store.path());
        let context_error = context_manager.as_ref().err().map(ToString::to_string);
        let context_manager = context_manager.ok();
        let context_sessions = context_manager
            .as_ref()
            .and_then(|m| m.list().ok())
            .unwrap_or_default();
        let mut recording = fixture_client.unwrap_or_else(|| effects.connect(store.path()));
        let capture_choices =
            startup::CaptureChoices::load(&store.path().with_extension("capture.json"));
        recording.selected = [
            capture_choices.audio || capture_choices.transcript,
            capture_choices.activity,
        ];
        let mut word_counts = BTreeMap::<chrono::NaiveDate, usize>::new();
        for u in store.utterances().unwrap_or_default() {
            *word_counts.entry(day_for(u.time)).or_default() += u.text.split_whitespace().count();
        }
        let replies = store.all_replies().unwrap_or_default();
        let mut recorder = Self {
            headless,
            effects: effects.clone(),
            capture_choices,
            capture_modes: [capture_choices.audio, capture_choices.transcript],
            account_photo: None,
            account_photo_rx: effects.account_photo(),
            word_counts,
            replies,
            text_focus: cx.focus_handle(),
            store,
            context_manager,
            context_sessions,
            context_error,
            copied_context: None,
            context_poll: std::time::Instant::now(),
            samples: samples.clone(),
            span,
            utterances,
            utterance_ends: BTreeMap::new(),
            notes,
            scroll: ScrollHandle::new(),
            row_anchors: Rc::new(RefCell::new(BTreeMap::new())),
            last_scroll_offset: Point::default(),
            hover_insert: None,
            time_menu: None,
            range_start: None,
            pending_connection: None,
            minimap_scrolling: false,
            hover_minimap: None,
            lens_hover: Default::default(),
            preview_anchors: Default::default(),
            sidebar_collapsed: false,
            editing_note: None,
            recording,
            shutdown: Default::default(),
            shutdown_dialog: false,
            meter_levels: [0.; 5],
            modal_background: None,
            tray: if headless { None } else { Self::create_tray() },
            navigation: Default::default(),
            all_samples: samples.clone(),
            selected_day: day_for(span.from),
            calendar_today: chrono::Utc::now()
                .with_timezone(&chrono_tz::Europe::Berlin)
                .date_naive(),
            engine: local_audio::ModelChoice::ALL
                .iter()
                .position(|model| *model == preferences.model)
                .unwrap_or(0),
            calendar_month: day_for(span.from).with_day(1).unwrap_or(day_for(span.from)),
            activity_day_request: 0,
            activity_loading: false,
            recorded_activity,
            scroll_to_live: true,
            at_live_edge: true,
            entries: Vec::new(),
            drafts: Vec::new(),
            annotation_anchor: None,
            input_device,
            output_device,
            setup_path,
            startup_path,
            startup,
            startup_error: None,
            auto_start_pending,
            idle_timer: startup::IdleTimer::default(),
            login_status: if headless { 0 } else { effects.login_status() },
            login_checked: std::time::Instant::now(),
            permissions: setup::Permissions::default(),
            device_tests: device_test::Tests::default(),
            audio_settings_path,
            selection: None,
            drag: None,
            context_range: (0, 0),
            status: String::new(),
            capture_problem: None,
            activity_capture: activity::Capture::default(),
            own_activity,
            activity_settings_path,
            activities: Vec::new(),
            expanded_app_visits: Default::default(),
            activity_authorized: None,
            activity_error: None,
            show_capture_details: false,
            chart_bounds: Rc::new(Cell::new(Bounds::default())),
            activity_chart_bounds: Rc::new(Cell::new(Bounds::default())),
            timeline_focus: TimelineFocus::Talk,
            hover_focus: TimelineFocus::Talk,
            pending_preview_jump: None,
            other_scroll: ScrollHandle::new(),
            track_bounds: Rc::new(Cell::new(Bounds::default())),
        };
        recorder.switch_day(initial_day, cx);
        if !setup::completed(&recorder.setup_path)
            && std::env::var_os("WORKLOG_AUDIO_FIXTURE").is_none()
        {
            recorder.navigation.open_setup();
        }
        recorder
    }
    fn tick(&mut self, cx: &mut Context<Self>) {
        if let Some(rx) = &self.account_photo_rx {
            match rx.try_recv() {
                Ok(photo) => {
                    self.account_photo = photo.map(|mut photo| {
                        for pixel in photo.pixels_mut() {
                            pixel.0.swap(0, 2);
                        }
                        std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(photo)]))
                    });
                    self.account_photo_rx = None;
                    cx.notify();
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.account_photo_rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }

        if !self.headless && shutdown::requested() {
            self.begin_shutdown(cx);
        }
        if self.shutdown.is_finishing() {
            self.poll_recording(cx);
            self.poll_activity(cx);
            if !self.recording.is_running()
                && !self.recording.is_finishing()
                && self.activity_capture.is_finished()
            {
                let now = std::time::Instant::now();
                if self.shutdown_dialog {
                    if self.shutdown.farewell(now) {
                        cx.notify();
                        cx.refresh_windows();
                    }
                    if !self.shutdown.farewell_done(now) {
                        return;
                    }
                }
                if !self.recording.closed() {
                    self.recording.close();
                    return;
                }
                if !self.headless {
                    shutdown::allow_exit();
                    cx.quit();
                }
            }
            return;
        }
        if self.hover_minimap.is_some() && self.lens_hover.expired(std::time::Instant::now()) {
            self.hover_minimap = None;
            self.lens_hover = Default::default();
            cx.notify();
        }
        let today = chrono::Utc::now()
            .with_timezone(&chrono_tz::Europe::Berlin)
            .date_naive();
        if self.calendar_today != today {
            self.calendar_today = today;
            cx.notify();
        }
        let at_bottom = (self.scroll.max_offset().y + self.scroll.offset().y).as_f32() <= 2.;
        if self.at_live_edge != at_bottom {
            self.at_live_edge = at_bottom;
            cx.notify();
        }
        if self.context_poll.elapsed() >= std::time::Duration::from_secs(1) {
            self.context_poll = std::time::Instant::now();
            if let Some(manager) = &self.context_manager {
                match manager.list() {
                    Ok(sessions) => {
                        if sessions != self.context_sessions {
                            self.context_sessions = sessions;
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        let error = Some(error.to_string());
                        if error != self.context_error {
                            self.context_error = error;
                            cx.notify();
                        }
                    }
                }
            }
        }
        self.poll_recording(cx);
        self.poll_activity(cx);
        if self.device_tests.poll()
            || (self.navigation.is_settings() && self.recording.is_running())
        {
            cx.notify();
        }
        if !self.headless
            && self.navigation.is_settings()
            && self.login_checked.elapsed() >= std::time::Duration::from_secs(1)
        {
            let status = self.effects.login_status();
            self.login_checked = std::time::Instant::now();
            if status != self.login_status {
                self.login_status = status;
                cx.notify();
            }
        }
        if self.auto_start_pending
            && !self.navigation.is_settings()
            && !self.navigation.is_setup()
            && setup::completed(&self.setup_path)
        {
            self.auto_start_pending = false;
            if (if self.headless {
                self.permissions.microphone
            } else {
                setup::microphone_status()
            }) == setup::Access::Granted
            {
                self.toggle_recording_impl(cx);
            } else {
                self.navigation.open_setup();
                cx.notify();
            }
        }
        if self.recording.is_running()
            && !self.recording.is_starting()
            && self.idle_timer.poll(
                self.startup.stop_after_minutes,
                self.recording.audio_active(),
            )
        {
            self.toggle_recording_impl(cx);
        }
        if self.effects.poll_permissions(
            &mut self.permissions,
            !self.headless && (self.navigation.is_setup() || self.navigation.is_settings()),
        ) {
            cx.notify();
        }
        if self.last_scroll_offset != self.scroll.offset() {
            self.last_scroll_offset = self.scroll.offset();
            cx.notify();
        }
        let live_span = day_time_span(
            self.selected_day,
            chrono::Utc::now().timestamp_millis().div_euclid(1000) * 1000,
        );
        if live_span != self.span {
            self.span = live_span;
            cx.notify();
        }
        let levels = self.recording.levels().map(|v| (v * 40.).round() / 40.);
        if levels != self.meter_levels {
            self.meter_levels = levels;
            self.update_tray();
            cx.notify();
        }
    }
    fn switch_day(&mut self, day: chrono::NaiveDate, cx: &mut Context<Self>) {
        use chrono::TimeZone;
        if day
            > chrono::Utc::now()
                .with_timezone(&chrono_tz::Europe::Berlin)
                .date_naive()
        {
            return;
        }
        self.selected_day = day;
        self.other_scroll = ScrollHandle::new();
        self.pending_preview_jump = None;
        self.hover_minimap = None;
        self.lens_hover = Default::default();
        self.annotation_anchor = None;
        self.calendar_month = day.with_day(1).unwrap_or(day);
        self.utterance_ends = self.store.utterance_ends().unwrap_or_default();
        self.utterances = self
            .store
            .utterances()
            .unwrap_or_default()
            .into_iter()
            .filter(|u| day_for(u.time) == day)
            .collect();
        self.samples = self
            .all_samples
            .iter()
            .filter(|s| day_for(s.time) == day)
            .cloned()
            .collect();
        self.notes = self
            .store
            .notes()
            .unwrap_or_default()
            .into_iter()
            .filter(|n| day_for(n.span.from) == day)
            .collect();
        if let Ok(span) = day_extent(&self.samples) {
            self.span = span;
        } else if let Some(date) = day
            .and_hms_opt(8, 0, 0)
            .and_then(|d| chrono_tz::Europe::Berlin.from_local_datetime(&d).single())
        {
            self.span = Span {
                from: date.timestamp_millis(),
                to: date.timestamp_millis() + 8 * 3_600_000,
            };
        }
        self.entries = self
            .store
            .timeline_entries()
            .unwrap_or_default()
            .into_iter()
            .filter_map(comment_entry)
            .filter(|entry| day_for(entry.time) == day)
            .collect();
        self.scroll_to_live = true;
        self.at_live_edge = true;
        self.include_recorded_extent();
        for entry in &self.entries {
            self.span.from = self
                .span
                .from
                .min(entry.time.div_euclid(3_600_000) * 3_600_000);
            self.span.to = self
                .span
                .to
                .max((entry.time.div_euclid(3_600_000) + 1) * 3_600_000);
        }
        self.span = day_time_span(
            self.selected_day,
            chrono::Utc::now().timestamp_millis().div_euclid(1000) * 1000,
        );
        // Historical activity can contain a full day of accessibility payloads.
        // Change the date/transcript immediately; decode activity off the UI thread.
        self.activities.clear();
        self.activity_day_request += 1;
        self.activity_loading = true;
        let request = self.activity_day_request;
        let database = self.store.path().to_owned();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { Store::open_view(&database)?.activity_display_for_day(day) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_day_activity(request, day, result, cx)
            });
        })
        .detach();
        self.row_anchors.borrow_mut().clear();
        self.time_menu = None;
        self.hover_insert = None;
        self.pending_connection = None;
        self.range_start = None;
        self.selection = None;
        self.editing_note = None;
        self.navigation.show_day();
        cx.notify();
    }
    fn finish_day_activity(
        &mut self,
        request: u64,
        day: chrono::NaiveDate,
        result: Result<Vec<activity::ActivityEntry>>,
        cx: &mut Context<Self>,
    ) {
        if request != self.activity_day_request || day != self.selected_day {
            return;
        }
        self.activity_loading = false;
        match result {
            Ok(entries) => {
                self.activities.extend(
                    entries
                        .into_iter()
                        .filter(|entry| self.own_activity.shows(&entry.event)),
                );
                self.activities
                    .sort_by_key(|entry| (entry.event.time, entry.id));
                self.activities.dedup_by_key(|entry| entry.id);
                if self.timeline_focus == TimelineFocus::Activity && self.at_live_edge {
                    self.scroll_to_live = true;
                }
            }
            Err(error) => self.status = format!("Could not load activity for {day}: {error}"),
        }
        cx.notify();
    }
    fn include_recorded_extent(&mut self) {
        use chrono::TimeZone;
        let midnight = |day: chrono::NaiveDate| {
            day.and_hms_opt(0, 0, 0)
                .and_then(|time| {
                    chrono_tz::Europe::Berlin
                        .from_local_datetime(&time)
                        .single()
                })
                .map(|time| time.timestamp_millis())
        };
        let Some((start, end)) = midnight(self.selected_day)
            .zip(midnight(self.selected_day + chrono::Duration::days(1)))
        else {
            return;
        };
        for (span, _) in &self.recorded_activity {
            if span.to > start && span.from < end {
                let left = span.from.max(start).div_euclid(3_600_000) * 3_600_000;
                let right = (span.to.min(end) + 3_600_000 - 1).div_euclid(3_600_000) * 3_600_000;
                self.span.from = self.span.from.min(left.max(start));
                self.span.to = self.span.to.max(right.min(end));
            }
        }
    }
    fn refresh_context(&mut self, cx: &mut Context<Self>) {
        self.copied_context = None;
        if let Some(manager) = &self.context_manager {
            match manager.list() {
                Ok(sessions) => self.context_sessions = sessions,
                Err(error) => self.context_error = Some(error.to_string()),
            }
            cx.notify();
        }
    }
    fn start_context(
        &mut self,
        from: i64,
        to: Option<i64>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = (|| -> anyhow::Result<context::Session> {
            let now = chrono::Utc::now().timestamp_millis();
            self.context_manager
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Local access is unavailable"))?
                .create(from, to.map(|to| to.min(now + 1)), now)
        })();
        match result {
            Ok(session) => {
                self.sidebar_collapsed = false;
                self.selection = None;
                self.context_error = None;
                self.refresh_context(cx);
                self.copy_context_prompt(&session.id, cx);
            }
            Err(error) => self.context_error = Some(error.to_string()),
        }
        cx.notify();
    }
    fn copy_context_prompt(&mut self, id: &str, cx: &mut Context<Self>) {
        let result = self
            .context_manager
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Context unavailable"))
            .and_then(|manager| manager.prompt(id));
        match result {
            Ok(prompt) => {
                self.context_error = None;
                self.copied_context = Some(id.to_owned());
                cx.write_to_clipboard(ClipboardItem::new_string(prompt));
            }
            Err(error) => self.context_error = Some(error.to_string()),
        }
        cx.notify();
    }
    fn context_sidebar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let midnight = |day: chrono::NaiveDate| {
            day.and_hms_opt(0, 0, 0)
                .and_then(|time| time.and_local_timezone(chrono_tz::Europe::Berlin).single())
                .map(|time| time.timestamp_millis())
        };
        let now = chrono::Utc::now().timestamp_millis();
        let mut list = div()
            .id("context-sessions")
            .role(Role::Group)
            .aria_label("Context sessions")
            .v_flex()
            .gap_3()
            .mt_2()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        Icon::new(AppIcon::MessageCircle)
                            .size(px(15.))
                            .text_color(rgb(0xb1a1d5)),
                    )
                    .child("For Codex / Claude"),
            );
        list = list.child(
            div()
                .text_xs()
                .text_color(appearance_color(0x71717a, cx))
                .child("Mark a meeting, copy it, paste into your agent chat."),
        );
        let scope = if let Some(span) = self.selection {
            format!(
                "Selected: {}–{}",
                local(span.from, true),
                local(span.to, true)
            )
        } else {
            format!(
                "{} · {}",
                self.selected_day.format("%-d %b"),
                if self.selected_day == self.calendar_today {
                    "midnight to now"
                } else {
                    "whole day"
                }
            )
        };
        list = list.child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(scope),
        );
        let mut create = div().v_flex().gap_2().child(
            Button::new("context-time-range")
                .small()
                .primary()
                .w_full()
                .icon(AppIcon::Copy)
                .label("Copy for agent")
                .accessibility_label("Create agent context for selected time")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(span) = this.selection {
                        this.start_context(span.from, Some(span.to), window, cx);
                    } else if let Some(from) = midnight(this.selected_day) {
                        let now = chrono::Utc::now().timestamp_millis();
                        let to = midnight(this.selected_day + chrono::Duration::days(1))
                            .unwrap_or(now)
                            .min(now + 1);
                        this.start_context(from, Some(to), window, cx);
                    }
                })),
        );
        if self.selected_day == self.calendar_today {
            create = create.child(
                Button::new("context-from-now")
                    .small()
                    .ghost()
                    .w_full()
                    .label("Or start from now")
                    .accessibility_label("Create agent context from now")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.start_context(chrono::Utc::now().timestamp_millis(), None, window, cx);
                    })),
            );
        }
        list = list.child(create);
        if let Some(error) = &self.context_error {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(rgb(0xe66b72))
                    .child(error.clone()),
            );
        }
        if self.context_sessions.is_empty() {
            return list.child(
                div()
                    .text_xs()
                    .text_color(appearance_color(0x71717a, cx))
                    .child("No selection? Copy the selected day. From now includes new events. Nothing is sent until you paste it into your agent chat."),
            );
        }
        let clock = |time| local(time, true);
        for session in &self.context_sessions {
            let id = session.id.clone();
            let running = session.running(now);
            let finished = session.finished_at.is_some();
            let color = if running {
                0x83c5aa
            } else if finished {
                0xa3aab5
            } else {
                0xe5c684
            };
            let mut card = div()
                .id(SharedString::from(format!("context-{id}")))
                .test_support()
                .role(Role::Group)
                .aria_label(format!(
                    "Context session {}{}",
                    session.status(now),
                    session
                        .last_used_at
                        .map(|t| format!(" · Last read {}", local(t, true)))
                        .unwrap_or_default()
                ))
                .w_full()
                .min_w_0()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(appearance_color(0xd4d4d8, cx))
                .bg(appearance_color(0xffffff, cx))
                .v_flex()
                .gap_3()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(session.name.clone()),
                        )
                        .child(
                            div()
                                .px_2()
                                .py(px(3.))
                                .rounded_full()
                                .bg(rgba((color << 8) | 0x20))
                                .text_color(rgb(color))
                                .text_xs()
                                .child(session.status(now)),
                        ),
                );
            for (from, to) in &session.intervals {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(appearance_color(0x71717a, cx))
                        .child(format!(
                            "{} → {}",
                            clock(*from),
                            to.map(clock).unwrap_or_else(|| "Live".into())
                        )),
                );
            }
            let mut scopes = div().h_flex().gap_3();
            for (activity, label, checked) in [
                (false, "Transcript", session.transcript),
                (true, "Activity", session.activity),
            ] {
                scopes = scopes.child(
                    gpui::component::checkbox::Checkbox::new(SharedString::from(format!(
                        "context-scope-{id}-{activity}"
                    )))
                    .label(label)
                    .checked(checked)
                    .accessibility_label(format!("Include {label}"))
                    .on_click(cx.listener({
                        let id = id.clone();
                        let transcript = session.transcript;
                        let allowed_activity = session.activity;
                        move |this, value: &bool, _, cx| {
                            this.context_error = this
                                .context_manager
                                .as_ref()
                                .and_then(|m| {
                                    m.permissions(
                                        &id,
                                        if activity { transcript } else { *value },
                                        if activity { *value } else { allowed_activity },
                                    )
                                    .err()
                                })
                                .map(|e| e.to_string());
                            this.refresh_context(cx);
                        }
                    })),
                );
            }
            card = card.child(scopes).child(
                Button::new(SharedString::from(format!("copy-context-{id}")))
                    .w_full()
                    .h(px(34.))
                    .small()
                    .primary()
                    .icon(AppIcon::Copy)
                    .label(if self.copied_context.as_deref() == Some(id.as_str()) {
                        "Copied — paste in chat"
                    } else {
                        "Copy for Codex / Claude"
                    })
                    .accessibility_label("Copy context prompt")
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| {
                            this.copy_context_prompt(&id, cx);
                        }
                    })),
            );
            let mut actions = div().h_flex().items_center().gap_2();
            if !finished {
                actions = actions
                    .child(
                        Button::new(SharedString::from(format!("context-toggle-{id}")))
                            .flex_1()
                            .h(px(32.))
                            .small()
                            .outline()
                            .icon(if running {
                                AppIcon::Pause
                            } else {
                                AppIcon::Play
                            })
                            .label(if running { "Pause" } else { "Resume" })
                            .accessibility_label(if running {
                                "Pause context session"
                            } else {
                                "Resume context session"
                            })
                            .on_click(cx.listener({
                                let id = id.clone();
                                move |this, _, _, cx| {
                                    this.context_error = this
                                        .context_manager
                                        .as_ref()
                                        .and_then(|m| {
                                            let now = chrono::Utc::now().timestamp_millis();
                                            if running {
                                                m.stop(&id, now).err()
                                            } else {
                                                m.restart(&id, now).err()
                                            }
                                        })
                                        .map(|e| e.to_string());
                                    this.refresh_context(cx);
                                }
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("context-finish-{id}")))
                            .flex_1()
                            .h(px(32.))
                            .small()
                            .outline()
                            .label("Finish")
                            .accessibility_label("Finish context session")
                            .on_click(cx.listener({
                                let id = id.clone();
                                move |this, _, _, cx| {
                                    this.context_error = this
                                        .context_manager
                                        .as_ref()
                                        .and_then(|m| {
                                            m.finish(&id, chrono::Utc::now().timestamp_millis())
                                                .err()
                                        })
                                        .map(|e| e.to_string());
                                    this.refresh_context(cx);
                                }
                            })),
                    );
            }
            let delete = Button::new(SharedString::from(format!("context-delete-{id}")))
                .h(px(32.))
                .small()
                .ghost()
                .icon(AppIcon::Trash)
                .accessibility_label("Delete context session")
                .on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        this.context_error = this
                            .context_manager
                            .as_ref()
                            .and_then(|m| {
                                m.delete(&id, chrono::Utc::now().timestamp_millis()).err()
                            })
                            .map(|e| e.to_string());
                        this.refresh_context(cx);
                    }
                }));
            let last_read = div()
                .text_size(px(10.))
                .text_color(appearance_color(0x71717a, cx))
                .child(
                    session
                        .last_used_at
                        .map(|t| format!("Last read {}", clock(t)))
                        .unwrap_or_else(|| "Not read yet".into()),
                );
            card = card.child(actions).child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(last_read)
                    .child(delete),
            );
            list = list.child(card);
        }
        list
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        use chrono::Datelike;
        if self.sidebar_collapsed {
            return div()
                .w(px(48.))
                .h_full()
                .p_2()
                .bg(appearance_color(0xf8fafb, cx))
                .child(
                    Button::new("expand-sidebar")
                        .ghost()
                        .icon(
                            Icon::new(AppIcon::PanelLeftOpen)
                                .text_color(appearance_color(0x71717a, cx)),
                        )
                        .accessibility_label("Show sidebar")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar_collapsed = false;
                            cx.notify();
                        })),
                );
        }
        let month_start = self.calendar_month;
        let next_month = (month_start + chrono::Duration::days(32))
            .with_day(1)
            .unwrap_or(month_start);
        let end = next_month - chrono::Duration::days(1);
        let start = month_start
            - chrono::Duration::days(month_start.weekday().num_days_from_monday() as i64);
        let counts = &self.word_counts;
        let peak = counts.values().copied().max().unwrap_or(1).max(1) as f64;
        let mut grid = div().v_flex().gap(px(3.));
        let mut headings = div().h_flex().gap(px(3.));
        for name in ["M", "T", "W", "T", "F", "S", "S"] {
            headings = headings.child(
                div()
                    .w(px(24.))
                    .text_center()
                    .text_xs()
                    .text_color(appearance_color(0x71717a, cx))
                    .child(name),
            );
        }
        grid = grid.child(headings);
        let weeks = (end - start).num_days() / 7 + 1;
        for week in 0..weeks {
            let mut column = div().h_flex().gap(px(3.));
            for weekday in 0..7 {
                let day = start + chrono::Duration::days(week * 7 + weekday);
                if day < month_start || day > end {
                    column = column.child(div().size(px(24.)));
                    continue;
                }
                let words = counts.get(&day).copied().unwrap_or(0);
                let value = words as f64 / peak;
                let color = if words == 0 {
                    if cx.theme().is_dark() {
                        if weekday >= 5 { 0x3b3b4a } else { 0x292e35 }
                    } else {
                        if weekday >= 5 { 0xdcdde8 } else { 0xe8edf1 }
                    }
                } else if value < 0.34 {
                    0x365c4a
                } else if value < 0.67 {
                    0x659d67
                } else {
                    0xb5d46b
                };
                column = column.child(
                    Button::new(("activity-day", (week * 7 + weekday) as usize))
                        .size(px(24.))
                        .p_0()
                        .min_w(px(24.))
                        .max_w(px(24.))
                        .cursor_pointer()
                        .rounded_sm()
                        .shadow_none()
                        .bg(rgb(color))
                        .border_1()
                        .border_color(if day == self.selected_day {
                            rgb(BOTH_COLOR)
                        } else {
                            rgb(color)
                        })
                        .accessibility_label(format!("{} · {} spoken words", day, words))
                        .tooltip(day.format("%A, %-d %B %Y").to_string())
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if words > 0 {
                                    rgb(0x243323).into()
                                } else {
                                    appearance_color(0x71717a, cx)
                                })
                                .child(format!("{}.", day.day())),
                        )
                        .disabled(day > self.calendar_today)
                        .opacity(if day > self.calendar_today { 0.28 } else { 1. })
                        .on_click(cx.listener(move |this, _, _, cx| this.switch_day(day, cx))),
                );
            }
            grid = grid.child(column);
        }
        let mut sidebar = div()
            .v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Activity"),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("previous-month")
                            .ghost()
                            .size(px(24.))
                            .icon(IconName::ChevronLeft)
                            .accessibility_label("Previous month")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let previous = month_start - chrono::Duration::days(1);
                                this.calendar_month = previous.with_day(1).unwrap_or(previous);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .child(month_start.format("%B %Y").to_string()),
                    )
                    .child(
                        Button::new("next-month")
                            .ghost()
                            .size(px(24.))
                            .icon(IconName::ChevronRight)
                            .accessibility_label("Next month")
                            .disabled(
                                month_start
                                    >= self
                                        .calendar_today
                                        .with_day(1)
                                        .unwrap_or(self.calendar_today),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let next = (month_start + chrono::Duration::days(32))
                                    .with_day(1)
                                    .unwrap_or(month_start);
                                if next <= this.calendar_today {
                                    this.calendar_month = next;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(grid)
            .child(
                div()
                    .mt_3()
                    .text_sm()
                    .child(self.selected_day.format("%a, %-d %B").to_string()),
            );
        sidebar = sidebar.child(self.context_sidebar(cx));
        let rail = div()
            .w(px(224.))
            .flex_shrink_0()
            .h_full()
            .p_4()
            .border_r_1()
            .border_color(appearance_color(0xe7e9ec, cx))
            .bg(appearance_color(0xf8fafb, cx))
            .v_flex()
            .gap_3()
            .child(
                Button::new("collapse-sidebar")
                    .ghost()
                    .small()
                    .icon(
                        Icon::new(AppIcon::PanelLeftClose)
                            .text_color(appearance_color(0x71717a, cx)),
                    )
                    .accessibility_label("Hide sidebar")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_collapsed = true;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("left-navigation")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(sidebar),
            );
        rail.when(!self.status.is_empty(), |rail| {
            rail.child(
                div()
                    .id("status")
                    .role(Role::Status)
                    .aria_label(self.status.clone())
                    .text_xs()
                    .text_color(appearance_color(0xe66b72, cx))
                    .child(self.status.clone()),
            )
        })
        .child(self.footer(cx))
    }
    fn empty_transcript(&self, title: &str, cx: &App) -> Stateful<Div> {
        div()
            .id("empty-transcript")
            .role(Role::Status)
            .aria_label(title.to_owned())
            .w_full()
            .min_h(px(170.))
            .p_6()
            .v_flex()
            .items_center()
            .justify_center()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(appearance_color(0xe7e9ec, cx))
            .bg(appearance_color(0xf8fafb, cx))
            .child(
                Icon::new(AppIcon::MessageCircle)
                    .size(px(28.))
                    .text_color(appearance_color(0x71717a, cx)),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
    }
    fn frame(&self, body: impl IntoElement, cx: &mut Context<Self>) -> Div {
        div()
            .track_focus(&self.text_focus)
            .relative()
            .size_full()
            .child(
                div()
                    .size_full()
                    .h_flex()
                    .child(self.sidebar(cx))
                    .child(div().flex_1().min_w_0().h_full().child(body)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.time_menu.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .when_some(
                self.hover_minimap.filter(|_| {
                    self.time_menu.is_none()
                        && !self.navigation.is_settings()
                        && !self.navigation.is_setup()
                }),
                |frame, (time, y)| frame.child(self.minimap_lens(time, y, cx)),
            )
            .when_some(
                self.time_menu.filter(|_| !self.navigation.is_settings()),
                |frame, (time, position)| frame.child(self.annotation_menu(time, position, cx)),
            )
            .when_some(self.modal_background.clone(), |frame, background| {
                frame.child(
                    img(background)
                        .object_fit(ObjectFit::Cover)
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
            })
    }
    fn capture_modal_backdrop(&mut self, window: &mut Window) {
        self.modal_background = self.effects.snapshot(window).map(|image| {
            let small = image::imageops::resize(
                &image,
                (image.width() / 3).max(1),
                (image.height() / 3).max(1),
                image::imageops::FilterType::Triangle,
            );
            let mut blurred = image::imageops::blur(&small, 4.);
            // GPUI's cached images use BGRA; the renderer snapshot is RGBA.
            for pixel in blurred.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(blurred)]))
        });
    }
    fn request_shutdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shutdown.request() {
            return;
        }
        self.shutdown_dialog = true;
        let previous_backdrop = self.modal_background.clone();
        if previous_backdrop.is_none() {
            self.capture_modal_backdrop(window);
        }
        let owner = cx.entity().downgrade();
        window.open_dialog(cx,move|dialog,_,cx| {
            let (finishing, farewell, recording)=owner.update(cx,|this,_|(this.shutdown.is_finishing(),this.shutdown.is_farewell(),this.recording.is_running() || this.recording.is_finishing())).unwrap_or((true,false,false));
            let cancel=owner.clone();
            let confirm=owner.clone();
            let keyboard_confirm=owner.clone();
            let close=owner.clone();
            let backdrop=previous_backdrop.clone();
            let cancel_backdrop=previous_backdrop.clone();
            let footer=div().h_flex().justify_end().items_center().gap_3()
                .when(finishing && !farewell,|row|row.child(gpui::component::spinner::Spinner::new().small())
                    .child("Finishing transcript and saving…"))
                .when(!finishing,|row|row
                    .child(Button::new("cancel-close").outline().label("Keep open")
                        .on_click(move|_,window,cx| {
                            let cancelled=cancel.update(cx,|this,cx| {
                                if this.shutdown.is_finishing() {return false;}
                                this.shutdown.cancel();
                                this.shutdown_dialog=false;
                                this.modal_background=cancel_backdrop.clone();
                                cx.notify();
                                true
                            }).unwrap_or(false);
                            if cancelled {window.close_dialog(cx);}
                        }))
                    .child(Button::new("confirm-close").primary().label(if recording {"Stop and close"}else{"Close Worklog"})
                        .on_click(move|_,window,cx| {
                            let _=confirm.update(cx,|this,cx|this.begin_shutdown(cx));
                            window.refresh();
                        })));
            dialog.title(if farewell {"Live long and prosper"}else if finishing {"Closing Worklog"}else if recording {"Stop recording and close?"}else{"Close Worklog?"})
                .rounded_2xl().centered().entrance(gpui::component::dialog::DialogEntrance::None)
                .w(px(384.)).overlay(true).overlay_closable(!finishing).close_button(!finishing).keyboard(!finishing)
                .on_ok(move|_,window,cx| {
                    let _=keyboard_confirm.update(cx,|this,cx|this.begin_shutdown(cx));
                    window.refresh();
                    false
                })
                .on_cancel(move|_,_,_|!finishing)
                .on_close(move|_,_,cx| {
                    let _=close.update(cx,|this,cx| {
                        this.shutdown.cancel();
                        if !this.shutdown.is_finishing() {this.shutdown_dialog=false;}
                        this.modal_background=backdrop.clone();
                        cx.notify();
                    });
                })
                .child(div().when(farewell,|body|body.w_full().h(px(96.)).flex().items_center().justify_center()
                    .child(div().id("vulcan-farewell").role(Role::Status).aria_label("Live long and prosper 🖖").text_size(px(56.)).child("🖖")))
                    .when(!farewell,|body|body.text_sm().line_height(relative(1.5)).child(if finishing {
                    "Stopping capture and saving the remaining transcript. Worklog will close automatically when it’s finished."
                }else if recording {
                    "Worklog will stop recording and finish saving the transcript before closing."
                }else {
                    "Your saved transcript and activity will be available when you return."
                })))
                .footer(footer)
        });
        cx.notify();
    }
    fn time_at(&self, p: Point<Pixels>, track: bool) -> i64 {
        if track {
            let bounds = self.track_bounds.get();
            let anchors = self
                .row_anchors
                .borrow()
                .iter()
                .map(|(time, b)| (*time, b.origin.y.as_f32() + 16.))
                .collect::<Vec<_>>();
            time_at_timeline_y(
                &anchors,
                p.y.as_f32(),
                bounds.top().as_f32(),
                bounds.bottom().as_f32(),
                self.span,
            )
        } else {
            self.minimap_time_at(p, self.timeline_focus)
        }
    }
    fn minimap_bounds(&self, focus: TimelineFocus) -> Rc<Cell<Bounds<Pixels>>> {
        match focus {
            TimelineFocus::Talk => self.chart_bounds.clone(),
            TimelineFocus::Activity => self.activity_chart_bounds.clone(),
        }
    }
    fn minimap_time_at(&self, p: Point<Pixels>, focus: TimelineFocus) -> i64 {
        let bounds = self.minimap_bounds(focus).get();
        self.span
            .at(((p.y - bounds.origin.y) / bounds.size.height.max(px(1.))) as f64)
    }
    fn focus_timeline(&mut self, focus: TimelineFocus, cx: &mut Context<Self>) {
        if self.timeline_focus == focus {
            return;
        }
        self.timeline_focus = focus;
        self.hover_focus = focus;
        std::mem::swap(&mut self.scroll, &mut self.other_scroll);
        self.last_scroll_offset = self.scroll.offset();
        self.row_anchors.borrow_mut().clear();
        self.preview_anchors.borrow_mut().clear();
        self.hover_minimap = None;
        self.hover_insert = None;
        self.lens_hover = Default::default();
        self.time_menu = None;
        self.drag = None;
        self.pending_preview_jump = None;
        self.minimap_scrolling = false;
        self.scroll_to_live = self.at_live_edge;
        cx.notify();
    }
    fn timeline_focus_control(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("timeline-focus")
            .role(Role::Group)
            .aria_label("Timeline focus")
            .h_flex()
            .ml(px(36.))
            .w(px(60.))
            .gap(px(4.))
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(appearance_color(0xd4d4d8, cx))
            .children(
                [TimelineFocus::Talk, TimelineFocus::Activity]
                    .into_iter()
                    .enumerate()
                    .map(|(index, focus)| {
                        Button::new(if focus == TimelineFocus::Talk {
                            "focus-talk"
                        } else {
                            "focus-activity"
                        })
                        .ghost()
                        .small()
                        .p_0()
                        .min_w_0()
                        .h(px(24.))
                        .rounded_none()
                        .flex_1()
                        .when(index == 1, |button| {
                            button
                                .border_l_1()
                                .border_color(appearance_color(0xd4d4d8, cx))
                        })
                        .selected(self.timeline_focus == focus)
                        .toggled(self.timeline_focus == focus)
                        .icon(
                            Icon::new(if focus == TimelineFocus::Talk {
                                AppIcon::MessageCircle
                            } else {
                                AppIcon::MousePointer
                            })
                            .size(px(16.)),
                        )
                        .tooltip(focus.label())
                        .accessibility_label(format!("Show {} timeline", focus.label()))
                        .on_click(cx.listener(move |this, _, _, cx| this.focus_timeline(focus, cx)))
                    }),
            )
    }
    fn row_anchor(&self, time: i64) -> AnyElement {
        let anchors = self.row_anchors.clone();
        canvas(
            move |bounds, _, _| {
                anchors.borrow_mut().insert(time, bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
    fn gap_before(&self, mut rows: Div, previous: &mut Option<i64>, time: i64, cx: &App) -> Div {
        if let Some(label) = previous.and_then(|from| minimap::quiet_gap_label(from, time)) {
            rows = rows.child(
                div()
                    .id(("timeline-gap", time as usize))
                    .relative()
                    .w_full()
                    .h(px(36.))
                    .role(Role::Note)
                    .aria_label(label.clone())
                    .child(self.row_anchor(time))
                    .h_flex()
                    .justify_center()
                    .items_center()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(appearance_color(0xffffff, cx))
                            .text_xs()
                            .text_color(appearance_color(0x71717a, cx))
                            .child(label),
                    )
                    .test_support(),
            );
        }
        *previous = Some(previous.map_or(time, |before| before.max(time)));
        rows
    }
    fn y_at_time(&self, time: i64) -> Option<f32> {
        let anchors = self.row_anchors.borrow();
        let first = anchors
            .range(..=time)
            .next_back()
            .or_else(|| anchors.first_key_value())?;
        let second = anchors
            .range(time..)
            .next()
            .or_else(|| anchors.last_key_value())?;
        let fraction = if first.0 == second.0 {
            0.
        } else {
            (time - *first.0) as f32 / (*second.0 - *first.0) as f32
        };
        Some(
            first.1.origin.y.as_f32()
                + 16.
                + (second.1.origin.y - first.1.origin.y).as_f32() * fraction.clamp(0., 1.),
        )
    }
    fn preview_anchor(&self, target: minimap::Target) -> AnyElement {
        let anchors = self.preview_anchors.clone();
        canvas(
            move |bounds, _, _| {
                anchors.borrow_mut().insert(target.clone(), bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
    fn jump_preview(&mut self, target: &minimap::Target, time: i64, cx: &mut Context<Self>) {
        if self.timeline_focus != self.hover_focus {
            self.focus_timeline(self.hover_focus, cx);
            self.scroll_to_live = false;
            self.pending_preview_jump = Some((target.clone(), time));
            return;
        }
        let bounds = self.preview_anchors.borrow().get(target).copied();
        self.hover_minimap = None;
        self.lens_hover = Default::default();
        self.selection = None;
        self.scroll_to_live = false;
        if let Some(bounds) = bounds {
            let offset =
                self.scroll.offset().y + self.scroll.bounds().top() + px(24.) - bounds.top();
            self.scroll.set_offset(point(
                px(0.),
                offset.clamp(-self.scroll.max_offset().y, px(0.)),
            ));
        } else {
            self.scroll_to_time(time, cx);
        }
        cx.notify();
    }
    fn scroll_to_time(&mut self, time: i64, cx: &mut Context<Self>) {
        if let Some(y) = self.y_at_time(time) {
            let target = self.scroll.offset().y + self.scroll.bounds().top() + px(24.) - px(y);
            self.scroll.set_offset(point(
                px(0.),
                target.clamp(-self.scroll.max_offset().y, px(0.)),
            ));
            self.scroll_to_live = false;
            cx.notify();
        }
    }
    fn annotation_menu(
        &self,
        time: i64,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let menu = div()
            .id("timeline-actions")
            .role(Role::Group)
            .aria_label(format!("Actions at {}", local(time, false)))
            .absolute()
            .left(px((position.x.as_f32() + 14.)
                .min(self.chart_bounds.get().origin.x.as_f32() - 222.)
                .max(8.)))
            .top(px(position
                .y
                .as_f32()
                .min(self.scroll.bounds().bottom().as_f32() - 192.)
                .max(8.)))
            .w(px(216.))
            .p_2()
            .rounded_xl()
            .shadow_lg()
            .border_1()
            .border_color(appearance_color(0xe7e9ec, cx))
            .bg(appearance_color(0xf8fafb, cx))
            .v_flex()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(appearance_color(0x71717a, cx))
                    .child(local(time, true)),
            )
            .child(
                Button::new("range-at-time")
                    .ghost()
                    .h(px(32.))
                    .w_full()
                    .justify_start()
                    .accessibility_label("Start context here")
                    .child(div().w_full().text_left().child("Start context here"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.time_menu = None;
                        this.start_context(time, None, window, cx);
                    })),
            );
        menu
    }
    fn prepare_span(&mut self, _y: f32, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.selection {
            let first = self.utterances.partition_point(|u| u.time < s.from);
            let last = self.utterances.partition_point(|u| u.time <= s.to);
            self.context_range = (
                first.saturating_sub(1),
                (last + 1).min(self.utterances.len()),
            );
            cx.notify();
        }
    }
    fn minimap_lens(&self, time: i64, y: f32, cx: &mut Context<Self>) -> Div {
        let mut items: Vec<_> = self
            .utterances
            .iter()
            .filter(|_| self.hover_focus == TimelineFocus::Talk)
            .map(|u| minimap::Preview {
                target: minimap::Target::Message(u.id),
                time: u.time,
                label: u.speaker.clone(),
                text: u.text.clone(),
                kind: if u.speaker.eq_ignore_ascii_case("Me") {
                    minimap::Kind::Me
                } else {
                    minimap::Kind::Them
                },
                streaming: false,
            })
            .collect();
        items.extend(
            self.drafts
                .iter()
                .filter(|_| self.hover_focus == TimelineFocus::Talk)
                .map(|u| minimap::Preview {
                    target: minimap::Target::Draft(u.source.clone()),
                    time: u.time,
                    label: if u.source == "microphone" {
                        "Me"
                    } else {
                        "Them"
                    }
                    .into(),
                    text: u.text.clone(),
                    kind: if u.source == "microphone" {
                        minimap::Kind::Me
                    } else {
                        minimap::Kind::Them
                    },
                    streaming: true,
                }),
        );
        items.extend(
            activity::page_groups(&self.activities)
                .iter()
                .filter(|_| self.hover_focus == TimelineFocus::Activity)
                .filter_map(|group| {
                    let first = group.entries.first()?;
                    let e = &first.event;
                    Some(minimap::Preview {
                        target: minimap::Target::Activity(first.id),
                        time: e.time,
                        label: e.application.clone(),
                        kind: minimap::Kind::Activity,
                        streaming: false,
                        text: if e.window.is_empty() {
                            e.summary()
                        } else {
                            e.window.clone()
                        },
                    })
                }),
        );
        items.extend(self.entries.iter().map(|e| minimap::Preview {
            target: minimap::Target::Comment(e.id),
            time: e.time,
            label: "Comment".into(),
            text: e.body.clone(),
            kind: minimap::Kind::Comment,
            streaming: false,
        }));
        let items = minimap::nearby(items, time);
        let rail = self.chart_bounds.get();
        let width = 320_f32.min((rail.left().as_f32() - 24.).max(120.));
        let height = 16. + items.len().max(1) as f32 * 78.;
        let top = (y - height / 2.).clamp(
            12.,
            (self.scroll.bounds().bottom().as_f32() - height).max(12.),
        );
        let mut card = div()
            .id("minimap-lens")
            .test_support()
            .role(Role::Group)
            .aria_label(format!("Timeline preview at {}", local(time, false)))
            .on_hover(cx.listener(|this, over: &bool, _, _| {
                this.lens_hover.preview(*over, std::time::Instant::now())
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .absolute()
            .left(rail.left() - px(width + 12.))
            .top(px(top))
            .w(px(width))
            .max_h(px(height))
            .overflow_hidden()
            .p_2()
            .rounded_2xl()
            .shadow_lg()
            .border_1()
            .border_color(appearance_color(0xdde1e5, cx))
            .bg(appearance_color(0xffffff, cx))
            .v_flex()
            .gap_2();
        if items.is_empty() {
            card = card.child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(appearance_color(0x71717a, cx))
                    .child("No activity on this day"),
            );
        }
        for item in items {
            let target = item.target.clone();
            let time = item.time;
            let label = format!("Jump to {} at {}", item.label, local(time, true));
            card = card.child(
                div()
                    .id(SharedString::from(format!("preview-{:?}", target)))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(label)
                    .cursor_pointer()
                    .w_full()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.jump_preview(&target, time, cx)),
                    )
                    .child(Self::preview_bubble(item, cx)),
            );
        }
        div().absolute().top_0().left_0().size_full().child(card)
    }
    fn preview_bubble(item: minimap::Preview, cx: &App) -> Div {
        use minimap::Kind;
        let mine = item.kind == Kind::Me;
        let activity = item.kind == Kind::Activity;
        let comment = item.kind == Kind::Comment;
        let speech = matches!(item.kind, Kind::Me | Kind::Them);
        let background = match item.kind {
            Kind::Me | Kind::Them => Self::speech_background(mine, cx),
            Kind::Activity => {
                if cx.theme().is_dark() {
                    0x26343b
                } else {
                    0xeaf0f3
                }
            }
            Kind::Comment => {
                if cx.theme().is_dark() {
                    0x3b2b51
                } else {
                    0xeee4f8
                }
            }
        };
        let text = item.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut bubble = div()
            .w(relative(0.88))
            .min_w_0()
            .px_3()
            .py_2()
            .rounded_2xl()
            .bg(rgb(background))
            .v_flex()
            .gap_1()
            .text_color(appearance_color(0x27272a, cx))
            .text_xs()
            .when(speech && mine, |bubble| bubble.rounded_bl_sm())
            .when(speech && !mine, |bubble| bubble.rounded_br_sm())
            .when(activity, |bubble| bubble.rounded_lg())
            .when(item.streaming, |bubble| bubble.opacity(0.65))
            .when(comment, |bubble| {
                bubble.text_color(rgb(if cx.theme().is_dark() {
                    0xe6d6f5
                } else {
                    0x50396e
                }))
            });
        if activity {
            bubble = bubble.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .child(Icon::new(AppIcon::MousePointer).size(px(11.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(item.label.clone()),
                    ),
            );
        }
        bubble = bubble
            .child(
                div()
                    .line_clamp(if activity { 1 } else { 2 })
                    .line_height(relative(1.4))
                    .when(activity, |text| {
                        text.ml_1().pl_2().border_l_1().border_color(rgb(0x71c4b6))
                    })
                    .child(text),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_right()
                    .opacity(0.75)
                    .child(if speech {
                        format!("{}  {}", item.label, local(item.time, false))
                    } else {
                        local(item.time, false)
                    }),
            );
        div()
            .w_full()
            .min_w_0()
            .h_flex()
            .when(mine || activity, |row| row.justify_end())
            .when(comment, |row| row.justify_center())
            .child(bubble)
    }

    fn timeline(&self, focus: TimelineFocus, cx: &mut Context<Self>) -> Stateful<Div> {
        let bounds = self.scroll.bounds();
        let viewport = if bounds.size.height > px(0.) {
            Span::new(
                self.time_at(point(bounds.left(), bounds.top()), true),
                self.time_at(point(bounds.left(), bounds.bottom()), true),
            )
            .ok()
        } else {
            None
        };
        div()
            .id(if focus == TimelineFocus::Talk {
                "day-minimap"
            } else {
                "activity-minimap"
            })
            .role(Role::Group)
            .aria_label(format!("{} minimap", focus.label()))
            .w(px(if focus == TimelineFocus::Talk {
                64.
            } else {
                28.
            }))
            .h_full()
            .min_h_0()
            .cursor_crosshair()
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                if this.drag.is_some() || this.minimap_scrolling {
                    return;
                }
                if *hovered {
                    this.hover_focus = focus;
                }
                this.lens_hover.rail(*hovered, std::time::Instant::now());
                if *hovered {
                    let position = window.mouse_position();
                    this.hover_minimap =
                        Some((this.minimap_time_at(position, focus), position.y.as_f32()));
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.drag.is_some() || this.minimap_scrolling {
                    return;
                }
                let hover = Some((
                    this.minimap_time_at(event.position, focus),
                    event.position.y.as_f32(),
                ));
                this.hover_focus = focus;
                this.lens_hover.rail(true, std::time::Instant::now());
                if this.hover_minimap != hover {
                    this.hover_minimap = hover;
                    cx.notify();
                }
            }))
            .h_flex()
            .when(focus == TimelineFocus::Talk, |rail| {
                rail.child(
                    div().w(px(36.)).h_full().relative().children(
                        std::iter::once(self.span.from)
                            .chain(hours(self.span))
                            .filter(|time| *time < self.span.to)
                            .map(|time| {
                                let fraction = (time - self.span.from) as f32
                                    / (self.span.to - self.span.from).max(1) as f32;
                                div()
                                    .id(("minimap-hour", time as usize))
                                    .test_support()
                                    .role(Role::Note)
                                    .aria_label(format!("Minimap hour {}", local(time, false)))
                                    .absolute()
                                    .top(relative(fraction))
                                    .left_0()
                                    .text_size(px(9.))
                                    .text_color(appearance_color(0x71717a, cx))
                                    .child(local(time, false))
                            }),
                    ),
                )
            })
            .child(
                div().w(px(28.)).h_full().child(MiniMap {
                    samples: if focus == TimelineFocus::Talk {
                        self.samples.clone()
                    } else {
                        vec![]
                    },
                    recorded: self
                        .recorded_activity
                        .iter()
                        .filter(|_| focus == TimelineFocus::Talk)
                        .filter(|(span, _)| span.to > self.span.from && span.from < self.span.to)
                        .cloned()
                        .collect(),
                    span: self.span,
                    notes: self.notes.clone(),
                    entries: self.entries.clone(),
                    utterances: if focus == TimelineFocus::Talk {
                        self.utterances.clone()
                    } else {
                        vec![]
                    },
                    selection: self.selection,
                    viewport: if focus == self.timeline_focus {
                        viewport
                    } else {
                        None
                    },
                    activity_times: self
                        .activities
                        .iter()
                        .filter(|_| focus == TimelineFocus::Activity)
                        .map(|entry| entry.event.time)
                        .collect(),
                    bounds: self.minimap_bounds(focus),
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let time = this.minimap_time_at(e.position, focus);
                    this.focus_timeline(focus, cx);
                    this.time_menu = None;
                    if e.modifiers.alt {
                        this.minimap_scrolling = true;
                        this.scroll_to_time(time, cx);
                    } else {
                        this.drag = Some((RangeGesture::new(time, e.position.y.as_f32()), false));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let time = this.minimap_time_at(e.position, focus);
                    this.focus_timeline(focus, cx);
                    this.time_menu = Some((time, e.position));
                    cx.notify();
                }),
            )
    }
    fn page_navigation(&self, cx: &mut Context<Self>) -> Div {
        div().h_flex().justify_between().child(
            Button::new("page-back")
                .ghost()
                .icon(IconName::ArrowLeft)
                .label("Back")
                .accessibility_label("Back")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.permissions.cancel_check();
                    this.device_tests.cancel();
                    this.navigation.back();
                    cx.notify();
                })),
        )
    }
    fn toggle_recording_impl(&mut self, cx: &mut Context<Self>) {
        if self.shutdown.is_finishing() {
            return;
        }
        let starting = !self.recording.is_running() && !self.recording.is_finishing();
        if starting {
            self.permissions.cancel_check();
            self.device_tests.cancel();
            self.idle_timer.reset();
        }
        let devices = audio_settings::AudioSettings {
            retain_audio: self.capture_modes[0],
            transcribe: self.capture_modes[1],
            model: local_audio::ModelChoice::ALL[self.engine],
            input: self
                .input_device
                .read(cx)
                .selected_value()
                .map(ToString::to_string)
                .unwrap_or_else(|| audio_settings::SYSTEM_DEFAULT.into()),
            output: self
                .output_device
                .read(cx)
                .selected_value()
                .map(ToString::to_string)
                .unwrap_or_else(|| audio_settings::SYSTEM_DEFAULT.into()),
        };
        let model = local_audio::ModelChoice::ALL[self.engine];
        let directory = self.store.path().with_file_name("audio");
        match self.recording.toggle(&devices, model, &directory) {
            Ok(()) => {
                if starting {
                    self.capture_problem = None;
                    self.show_capture_details = false;
                    self.activity_error = None;
                    if self.selected_day != self.calendar_today {
                        self.switch_day(self.calendar_today, cx);
                    }
                    self.selection = None;
                    self.scroll_to_live = true;
                    self.status = if self.recording.selected[0] {
                        "Starting local transcription…"
                    } else {
                        "Starting computer activity…"
                    }
                    .into();
                } else {
                    self.status = "Finishing capture…".into();
                }
            }
            Err(error) => {
                self.capture_problem =
                    Some(recording::CaptureProblem::from_error(&format!("{error:#}")));
                self.status.clear();
            }
        }
        self.meter_levels = [0.; 5];
        self.update_tray();
        cx.notify();
    }
    fn can_follow_live(&self) -> bool {
        self.selection.is_none()
            && self.at_live_edge
            && self.time_menu.is_none()
            && self.hover_minimap.is_none()
            && self.drag.is_none()
    }
    fn current_annotation_anchor(&self) -> Option<(i64, Pixels)> {
        let (time, _) = self.hover_minimap?;
        self.row_anchors
            .borrow()
            .get(&time)
            .map(|bounds| (time, bounds.origin.y))
    }
    fn begin_shutdown(&mut self, cx: &mut Context<Self>) {
        if !self.shutdown.finish() {
            return;
        }
        self.auto_start_pending = false;
        self.permissions.cancel_check();
        self.device_tests.cancel();
        self.recording.stop();
        self.activity_capture.stop();
        self.status.clear();
        cx.notify();
    }
    fn poll_recording(&mut self, cx: &mut Context<Self>) {
        let anchor = self.current_annotation_anchor();
        let before = (
            self.recording.is_running(),
            self.recording.is_finishing(),
            self.recording.is_starting(),
        );
        let mut changed = false;
        for event in self.recording.poll() {
            match event {
                host::client::Event::Transcript(segment) => {
                    self.drafts.retain(|draft| draft.source != segment.source);
                    changed = true;
                    match self.store.message_for_segment(segment.id) {
                        Ok(Some(message)) => {
                            *self.word_counts.entry(day_for(message.time)).or_default() +=
                                message.text.split_whitespace().count();
                            self.utterance_ends
                                .insert(message.id, segment.end.timestamp_millis());
                            if day_for(message.time) == self.selected_day {
                                self.span.from = self
                                    .span
                                    .from
                                    .min(message.time.div_euclid(3_600_000) * 3_600_000);
                                self.span.to = self.span.to.max(
                                    (segment.end.timestamp_millis().div_euclid(3_600_000) + 1)
                                        * 3_600_000,
                                );
                                if !self.utterances.iter().any(|u| u.id == message.id) {
                                    self.utterances.push(message);
                                }
                                self.utterances.sort_by_key(|u| u.time);
                                self.scroll_to_live = self.can_follow_live();
                            }
                            self.recorded_activity =
                                self.store.recorded_activity().unwrap_or_default();
                            self.include_recorded_extent();
                            changed = true;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            self.status = error.to_string();
                            changed = true;
                        }
                    }
                }
                host::client::Event::TranscriptDeleted(id) => {
                    if let Some(index) = self.utterances.iter().position(|message| message.id == id)
                    {
                        let message = self.utterances.remove(index);
                        if let Some(count) = self.word_counts.get_mut(&day_for(message.time)) {
                            *count = count.saturating_sub(message.text.split_whitespace().count());
                        }
                    }
                    self.utterance_ends.remove(&id);
                    self.recorded_activity = self.store.recorded_activity().unwrap_or_default();
                    changed = true;
                }
                host::client::Event::AudioProblem {
                    previous,
                    current: None,
                } => {
                    if self.capture_problem.as_ref().is_some_and(|problem| {
                        Some(problem.details.as_str()) == previous.as_deref()
                    }) {
                        self.capture_problem = None;
                    }
                    changed = true;
                }
                host::client::Event::AudioProblem {
                    current: Some(error),
                    ..
                }
                | host::client::Event::ServiceError(error) => {
                    self.drafts
                        .retain(|draft| !error.starts_with(&format!("{}:", draft.source)));
                    // Do not replace a useful root cause with a producer's cleanup error.
                    if self.capture_problem.is_none() || !error.contains("closed channel") {
                        self.capture_problem = Some(recording::CaptureProblem::from_error(&error));
                    }
                    self.show_capture_details = false;
                    self.status.clear();
                    changed = true;
                }
                host::client::Event::Ready => {
                    if self.status == "Switching audio device…" {
                        self.status.clear();
                    }
                    changed = true;
                }
            }
        }
        if self.status == "Starting computer activity…"
            && self
                .recording
                .statuses
                .get(&host::protocol::SensorId::Activity)
                .is_some_and(|status| status.phase == host::protocol::Phase::Running)
        {
            self.status.clear();
            changed = true;
        }
        if !self.shutdown.is_finishing() && self.recording.take_on_air_cue() {
            if self.status == "Starting local transcription…" {
                self.status.clear();
            }
            if !self.headless {
                self.effects.on_air();
            }
            changed = true;
        }
        let after = (
            self.recording.is_running(),
            self.recording.is_finishing(),
            self.recording.is_starting(),
        );
        if before != after {
            if !after.0 {
                self.activity_capture.stop();
            }
            changed = true;
            if !after.0
                && !after.1
                && matches!(
                    self.status.as_str(),
                    "Finishing transcript…"
                        | "Starting local transcription…"
                        | "Starting computer activity…"
                )
            {
                self.status.clear();
            }
            self.update_tray();
        }
        if !after.0 && !after.1 && !self.drafts.is_empty() {
            self.drafts.clear();
            changed = true;
        }
        let drafts = if self.capture_modes[1] {
            self.recording.drafts()
        } else {
            vec![]
        };
        if drafts
            .iter()
            .map(|d| (&d.source, d.time, &d.text))
            .ne(self.drafts.iter().map(|d| (&d.source, d.time, &d.text)))
        {
            self.drafts = drafts;
            changed = true;
            if self.selected_day == self.calendar_today {
                self.scroll_to_live = self.can_follow_live();
            }
        }
        changed |= self.recording.take_state_changed();
        if self.recording.take_changed() {
            self.entries = self
                .store
                .timeline_entries()
                .unwrap_or_default()
                .into_iter()
                .filter_map(comment_entry)
                .filter(|e| day_for(e.time) == self.selected_day)
                .collect();
            changed = true;
        }
        if changed {
            self.annotation_anchor = self.annotation_anchor.or(anchor);
            cx.notify();
        }
    }
    fn poll_activity(&mut self, cx: &mut Context<Self>) {
        let anchor = self.current_annotation_anchor();
        let mut changed = false;
        for message in self.activity_capture.poll() {
            match message {
                activity::CaptureMessage::Status(authorized) => {
                    if self.activity_authorized != Some(authorized) {
                        self.activity_authorized = Some(authorized);
                        changed = true;
                    }
                }
                activity::CaptureMessage::Activity(_) => {}
                activity::CaptureMessage::Error(error) => {
                    self.activity_error = Some(error);
                    changed = true;
                }
            }
        }
        for entry in self.recording.poll_activity() {
            if day_for(entry.event.time) == self.selected_day
                && self.own_activity.shows(&entry.event)
            {
                if !self.activities.iter().any(|e| e.id == entry.id) {
                    self.activities.push(entry);
                }
                self.scroll_to_live = self.can_follow_live();
                changed = true;
            }
        }
        if changed {
            self.activities
                .sort_by_key(|entry| (entry.event.time, entry.id));
        }
        if changed {
            self.annotation_anchor = self.annotation_anchor.or(anchor);
            cx.notify();
        }
    }
    fn create_tray() -> Option<tray_icon::TrayIcon> {
        let icon =
            tray_icon::Icon::from_rgba(recording::icon_pixels([0.; 5], false), 24, 24).ok()?;
        tray_icon::TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("Worklog · Not recording")
            .build()
            .map_err(|e| eprintln!("Tray unavailable: {e}"))
            .ok()
    }
    fn update_tray(&self) {
        if let Some(tray) = &self.tray {
            if let Ok(icon) = tray_icon::Icon::from_rgba(
                recording::icon_pixels(
                    self.meter_levels,
                    self.recording.button_state() == recording::ButtonState::OnAir,
                ),
                24,
                24,
            ) {
                let _ = tray.set_icon(Some(icon));
            }
            let _ = tray.set_tooltip(Some(if self.recording.is_starting() {
                "Worklog · Starting…"
            } else if self.recording.is_running() {
                "Worklog · Recording"
            } else {
                "Worklog · Not recording"
            }));
        }
    }

    fn settings_footer(&self, _screen: &navigation::SettingsScreen, cx: &mut Context<Self>) -> Div {
        div().h_flex().pt_3().child(
            Button::new("settings-done")
                .large()
                .flex_1()
                .h(px(48.))
                .primary()
                .label("Done")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.permissions.cancel_check();
                    this.device_tests.cancel();
                    this.navigation.back();
                    cx.notify();
                })),
        )
    }
    fn capture_footer(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut actions = div().h_flex().justify_center().items_center().gap_2();
        if self.selected_day == self.calendar_today {
            actions = actions.child(self.capture_controls(cx));
        }
        div()
            .id("capture-footer")
            .w_full()
            .min_w_0()
            .role(Role::Group)
            .aria_label("Capture controls")
            .v_flex()
            .gap_2()
            .pt_2()
            .flex_shrink_0()
            .when(
                !self.status.is_empty()
                    && !matches!(
                        self.status.as_str(),
                        "Starting local transcription…" | "Starting computer activity…" | "Finishing transcript…" | "Switching audio device…"
                    ),
                |composer| {
                    composer.child(
                        div()
                            .text_xs()
                            .text_color(rgb(0xe66b72))
                            .child(self.status.clone()),
                    )
                },
            )
            .when_some(self.capture_problem.as_ref(), |composer, problem| {
                composer.child(
                    div()
                        .id("capture-problem")
                        .test_support()
                        .role(Role::Alert)
                        .aria_label(problem.summary.clone())
                        .w_full()
                        .min_w_0()
                        .p_3()
                        .rounded_lg()
                        .bg(appearance_color(0xf8fafb, cx))
                        .v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0xe66b72))
                                .child(problem.summary.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_sm()
                                .line_height(relative(1.4))
                                .child(problem.help.clone()),
                        )
                        .when(self.show_capture_details, |card| {
                            card.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .line_height(relative(1.4))
                                    .child(self.selectable("capture-error-details",problem.details.clone(),0,0)),
                            )
                        })
                        .child(
                            div()
                                .h_flex()
                                .gap_2()
                                .child(
                                    Button::new("capture-error-settings")
                                        .small()
                                        .label("Settings")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.navigation.open_settings();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("capture-error-details")
                                        .small()
                                        .ghost()
                                        .label(if self.show_capture_details {
                                            "Hide details"
                                        } else {
                                            "Show details"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_capture_details = !this.show_capture_details;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when(self.recording.is_running() && self.recording.statuses.get(&host::protocol::SensorId::Activity).is_some_and(|status| matches!(status.phase, host::protocol::Phase::Running | host::protocol::Phase::Failed)) && self.activity_authorized==Some(false),|composer|composer.child(
                div().id("activity-accessibility-hint").role(Role::Note).aria_label("Limited computer activity access").w_full().text_xs().child("App switches are being logged. Enable Accessibility in Settings for control events and raw attributes.").test_support()))
            .when_some(self.activity_error.clone(),|composer,error|composer.child(div().w_full().text_xs().text_color(rgb(0xe66b72)).child(format!("Computer activity: {error}"))))
            .child(actions)
    }
    fn minute_marker(time: i64, cx: &App) -> Stateful<Div> {
        let label = local(time, false);
        div()
            .id(("minute", time as usize))
            .role(Role::Note)
            .aria_label(format!("Minute {label}"))
            .absolute()
            .left(relative(0.5))
            .ml(px(-10.))
            .top(px(10.))
            .w(px(20.))
            .h(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .child(div().w(px(8.)).h(px(1.)).bg(appearance_color(0x71717a, cx)))
    }

    fn annotations_before(
        &self,
        mut rows: Div,
        entries: &mut std::iter::Peekable<std::vec::IntoIter<TimelineEntry>>,
        activities: &mut std::iter::Peekable<std::vec::IntoIter<activity::ActivityGroup>>,
        until: i64,
        previous_time: &mut Option<i64>,
        cx: &mut Context<Self>,
    ) -> Div {
        loop {
            let note_time = entries
                .peek()
                .map(|entry| entry.time)
                .filter(|time| *time <= until);
            let activity_time = activities
                .peek()
                .map(|group| group.time())
                .filter(|time| *time <= until);
            match (note_time, activity_time) {
                (None, None) => break,
                (Some(note), Some(activity)) if activity < note => {
                    if let Some(group) = activities.next() {
                        rows = self.gap_before(rows, previous_time, group.time(), cx);
                        rows = rows.child(self.activity_row(&group, cx).test_support());
                        if let Some(last) = group.entries.last() {
                            *previous_time = Some(
                                previous_time
                                    .map_or(last.event.time, |before| before.max(last.event.time)),
                            );
                        }
                    }
                }
                (Some(_), _) => {
                    if let Some(entry) = entries.next() {
                        rows = self.gap_before(rows, previous_time, entry.time, cx);
                        rows = rows.child(self.timeline_entry(&entry, cx).test_support());
                    }
                }
                (None, Some(_)) => {
                    if let Some(group) = activities.next() {
                        rows = self.gap_before(rows, previous_time, group.time(), cx);
                        rows = rows.child(self.activity_row(&group, cx).test_support());
                        if let Some(last) = group.entries.last() {
                            *previous_time = Some(
                                previous_time
                                    .map_or(last.event.time, |before| before.max(last.event.time)),
                            );
                        }
                    }
                }
            }
        }
        rows
    }
    fn timeline_entry(&self, entry: &TimelineEntry, cx: &mut Context<Self>) -> Stateful<Div> {
        let item = div()
            .id(("timeline-entry", entry.id as usize))
            .role(Role::Note)
            .aria_label(format!(
                "Note at {}: {}",
                local(entry.time, false),
                entry.body
            ))
            .relative()
            .child(self.row_anchor(entry.time))
            .child(self.preview_anchor(minimap::Target::Comment(entry.id)))
            .child(Self::minute_marker(entry.time, cx))
            .w_full()
            .py_2()
            .v_flex()
            .gap_2();
        let item = item.child(
            div().w_full().h_flex().justify_center().child(
                div()
                    .max_w(relative(0.6))
                    .px_4()
                    .py_3()
                    .rounded_2xl()
                    .bg(rgb(if cx.theme().is_dark() {
                        0x3b2b51
                    } else {
                        0xeee4f8
                    }))
                    .text_color(rgb(if cx.theme().is_dark() {
                        0xe6d6f5
                    } else {
                        0x50396e
                    }))
                    .v_flex()
                    .gap_1()
                    .text_sm()
                    .line_height(relative(1.45))
                    .child(self.selectable(
                        ("note-text", entry.id as usize),
                        entry.body.clone(),
                        entry.time,
                        0,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_right()
                            .opacity(0.75)
                            .child(local(entry.time, false)),
                    ),
            ),
        );
        item
    }
    fn capture_settings(&self, cx: &App) -> audio_settings::AudioSettings {
        audio_settings::AudioSettings {
            retain_audio: self.capture_modes[0],
            transcribe: self.capture_modes[1],
            model: local_audio::ModelChoice::ALL[self.engine],
            input: self
                .input_device
                .read(cx)
                .selected_value()
                .map(ToString::to_string)
                .unwrap_or_else(|| audio_settings::SYSTEM_DEFAULT.into()),
            output: self
                .output_device
                .read(cx)
                .selected_value()
                .map(ToString::to_string)
                .unwrap_or_else(|| audio_settings::SYSTEM_DEFAULT.into()),
        }
    }
    fn set_capture_sensor(
        &mut self,
        sensor: host::protocol::SensorId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.shutdown.is_finishing() {
            return;
        }
        if enabled && !self.recording.is_running() && !self.recording.is_finishing() {
            self.recording.selected = [
                sensor == host::protocol::SensorId::Audio,
                sensor == host::protocol::SensorId::Activity,
            ];
            self.toggle_recording_impl(cx);
            return;
        }
        let settings = self.capture_settings(cx);
        match self.recording.set_active(sensor, enabled, &settings) {
            Ok(()) => {
                if enabled {
                    self.permissions.cancel_check();
                    self.device_tests.cancel();
                    self.idle_timer.reset();
                }
            }
            Err(error) => self.status = error.to_string(),
        }
        self.update_tray();
        cx.notify();
    }
    fn set_capture_channel(&mut self, channel: usize, enabled: bool, cx: &mut Context<Self>) {
        use host::protocol::{Phase, SensorId};
        if self.shutdown.is_finishing() {
            return;
        }
        let running = self.recording.is_running();
        let audio_active = self
            .recording
            .statuses
            .get(&SensorId::Audio)
            .is_some_and(|s| {
                matches!(
                    s.phase,
                    Phase::Running | Phase::Starting | Phase::Recovering
                )
            });
        let activity_active = self
            .recording
            .statuses
            .get(&SensorId::Activity)
            .is_some_and(|s| {
                matches!(
                    s.phase,
                    Phase::Running | Phase::Starting | Phase::Recovering
                )
            });
        let mut choices = startup::CaptureChoices {
            audio: audio_active && self.capture_modes[0],
            transcript: audio_active && self.capture_modes[1],
            activity: activity_active,
        };
        match channel {
            0 => choices.audio = enabled,
            1 => choices.transcript = enabled,
            _ => choices.activity = enabled,
        }
        if choices.any() {
            match choices.save(&self.store.path().with_extension("capture.json")) {
                Ok(()) => self.capture_choices = choices,
                Err(error) => {
                    self.status = format!("Could not remember capture choice: {error}");
                    cx.notify();
                    return;
                }
            }
        }
        self.capture_modes = [choices.audio, choices.transcript];
        if channel == 2 {
            self.set_capture_sensor(SensorId::Activity, enabled, cx);
        } else {
            let want_capture = choices.audio || choices.transcript;
            if running && audio_active && want_capture {
                let settings = self.capture_settings(cx);
                self.recording.set_devices(&settings);
            } else {
                self.set_capture_sensor(SensorId::Audio, want_capture, cx);
            }
            if !choices.transcript {
                self.drafts.clear();
            }
        }
        cx.notify();
    }
    fn start_all_sensors(&mut self, cx: &mut Context<Self>) {
        self.capture_modes = [self.capture_choices.audio, self.capture_choices.transcript];
        self.recording.selected = [
            self.capture_choices.audio || self.capture_choices.transcript,
            self.capture_choices.activity,
        ];
        self.toggle_recording_impl(cx);
    }
    fn stop_all_sensors(&mut self, cx: &mut Context<Self>) {
        self.recording.stop();
        self.update_tray();
        cx.notify();
    }
    fn capture_channel_button(&self, channel: usize, cx: &mut Context<Self>) -> Button {
        use host::protocol::{Phase, SensorId};
        let sensor = if channel == 2 {
            SensorId::Activity
        } else {
            SensorId::Audio
        };
        let mut phase = self
            .recording
            .statuses
            .get(&sensor)
            .map(|s| s.phase)
            .unwrap_or(Phase::Stopped);
        let selected = channel == 2 || self.capture_modes[channel];
        if !selected {
            phase = Phase::Stopped;
        }
        if channel == 1 && selected && phase == Phase::Running {
            let (_, transcribing, transcript_phase) = self.recording.audio_modes();
            phase = if transcribing == Some(false) {
                Phase::Starting
            } else {
                transcript_phase.unwrap_or(phase)
            };
        }
        let active = matches!(phase, Phase::Starting | Phase::Running | Phase::Recovering);
        let on_air = phase == Phase::Running && !(channel < 2 && self.recording.audio_switching());
        let caption = match phase {
            Phase::Stopped => "Off",
            Phase::Starting => "Starting…",
            Phase::Recovering => "Reconnecting…",
            Phase::Stopping => "Stopping…",
            Phase::Failed => "Error",
            Phase::Running if channel < 2 && self.recording.audio_switching() => "Switching…",
            Phase::Running if channel == 0 => "Recording",
            Phase::Running if channel == 1 => "Live",
            Phase::Running => "Active",
        };
        let (id, state_id, name, icon, color) = match channel {
            0 => (
                "sensor-audio",
                "capture-state-audio",
                "Audio file",
                AppIcon::FileMusic,
                0xb93e47,
            ),
            1 => (
                "sensor-transcript",
                "capture-state-transcript",
                "Transcript",
                AppIcon::FileText,
                0x416d99,
            ),
            _ => (
                "sensor-activity",
                "capture-state-activity",
                "Activity",
                AppIcon::MousePointer,
                0x316d5c,
            ),
        };
        Button::new(id)
            .small()
            .h(px(28.))
            .rounded_full()
            .px_2()
            .text_xs()
            .flex_shrink_0()
            .icon(
                Icon::new(if on_air { AppIcon::RadioTower } else { icon })
                    .size(px(14.))
                    .text_color(if active {
                        rgb(0xffffff).into()
                    } else {
                        appearance_color(color, cx)
                    }),
            )
            .when(active, |button| {
                button.custom(
                    ButtonCustomVariant::new(cx)
                        .color(rgb(color).into())
                        .foreground(rgb(0xffffff).into())
                        .hover(rgb(color).into())
                        .active(rgb(color).into()),
                )
            })
            .toggled(active)
            .when(
                matches!(phase, Phase::Starting | Phase::Recovering),
                |button| button.child(gpui::component::spinner::Spinner::new().small()),
            )
            .disabled(phase == Phase::Stopping || self.shutdown.is_finishing())
            .label(name)
            .child(
                div()
                    .id(state_id)
                    .role(Role::Note)
                    .aria_label(format!(
                        "{}: {caption}",
                        if channel == 2 {
                            "Computer activity"
                        } else {
                            name
                        }
                    ))
                    .text_xs()
                    .child(caption)
                    .test_support(),
            )
            .child(
                Icon::new(if active || phase == Phase::Stopping {
                    AppIcon::Square
                } else {
                    AppIcon::Play
                })
                .size(px(11.)),
            )
            .tooltip(match channel {
                0 => "Save audio recordings. Transcript can run without saved audio.",
                1 => "Create live transcript text. Audio can be saved without transcription.",
                _ => "Record app, window and browser activity.",
            })
            .accessibility_label(format!(
                "{} {} sensor",
                if phase == Phase::Failed {
                    "Retry"
                } else if active {
                    "Stop"
                } else {
                    "Start"
                },
                if channel == 2 {
                    "activity"
                } else if channel == 1 {
                    "transcript"
                } else {
                    "audio"
                }
            ))
            .on_click(
                cx.listener(move |this, _, _, cx| this.set_capture_channel(channel, !active, cx)),
            )
    }
    fn capture_controls(&self, cx: &mut Context<Self>) -> Div {
        let running = self.recording.is_running();
        let finishing = self.recording.is_finishing();
        div()
            .v_flex()
            .justify_center()
            .items_center()
            .gap_2()
            .child(
                Button::new("record-control")
                    .h(px(44.))
                    .w(px(144.))
                    .primary()
                    .when(running, |button| {
                        button.custom(
                            ButtonCustomVariant::new(cx)
                                .color(rgb(0xb93e47).into())
                                .foreground(rgb(0xffffff).into())
                                .hover(rgb(0xaa303a).into())
                                .active(rgb(0x94232d).into()),
                        )
                    })
                    .icon(if running || finishing {
                        AppIcon::Square
                    } else {
                        AppIcon::RadioTower
                    })
                    .label(if finishing {
                        "Stopping…"
                    } else if running {
                        "Stop"
                    } else {
                        if self.capture_choices.all() {
                            "Start all"
                        } else {
                            "Start selected"
                        }
                    })
                    .accessibility_label(if finishing {
                        "Stopping sensors"
                    } else if running {
                        "Stop all sensors"
                    } else if self.capture_choices.all() {
                        "Start all sensors"
                    } else {
                        "Start selected sensors"
                    })
                    .when(
                        self.recording.button_state() == recording::ButtonState::OnAir,
                        |button| button.child(self.recording_meter(cx)),
                    )
                    .disabled(finishing || self.shutdown.is_finishing())
                    .tooltip(if running {
                        "Stop all running sensors".to_owned()
                    } else {
                        format!("Start {}", self.capture_choices.label())
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if running {
                            this.stop_all_sensors(cx)
                        } else {
                            this.start_all_sensors(cx)
                        }
                    })),
            )
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .child(self.capture_channel_button(0, cx))
                    .child(self.capture_channel_button(1, cx))
                    .child(self.capture_channel_button(2, cx)),
            )
    }
    fn footer(&self, cx: &mut Context<Self>) -> Div {
        if let navigation::Navigation::Settings(screen) = &self.navigation {
            return self.settings_footer(screen, cx);
        }
        div()
    }

    fn permission_checklist(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div()
            .w_full()
            .v_flex()
            .px_5()
            .rounded_xl()
            .bg(appearance_color(0xf0f2f4, cx));
        for index in 0..3_usize {
            let (title, description, allowed, state, icon, color) = match index {
                0 => (
                    "Your voice",
                    "Transcribe your microphone as Me.",
                    self.permissions.microphone == setup::Access::Granted,
                    self.permissions.microphone.label().to_owned(),
                    AppIcon::Mic,
                    ME_COLOR,
                ),
                1 => (
                    "Other speakers",
                    "Transcribe calls and sound playing on this Mac as Them.",
                    matches!(self.permissions.system_audio, setup::AudioCheck::Verified),
                    self.permissions.system_audio.label().to_owned(),
                    AppIcon::MessageCircle,
                    THEM_COLOR,
                ),
                _ => (
                    "Computer activity",
                    "Add app, window, browser, and control activity to your timeline. Allow Worklog Activity in macOS Accessibility.",
                    self.permissions.accessibility == Some(true),
                    match self.permissions.accessibility {
                        Some(true) => "Allowed",
                        Some(false) => "Not enabled",
                        None => "Checking permission…",
                    }
                    .to_owned(),
                    AppIcon::MousePointer,
                    0x71c4b6,
                ),
            };
            let checking =
                index == 1 && matches!(self.permissions.system_audio, setup::AudioCheck::Checking);
            let action = if checking {
                "Checking…"
            } else if allowed {
                "Check again"
            } else if index == 1 {
                if matches!(
                    self.permissions.system_audio,
                    setup::AudioCheck::NoAudio | setup::AudioCheck::Failed(_)
                ) {
                    "Retry check"
                } else {
                    "Check audio"
                }
            } else {
                "Enable"
            };
            let pane = match index {
                0 => "Privacy_Microphone",
                1 => "Privacy_AudioCapture",
                _ => "Privacy_Accessibility",
            };
            let controls = div()
                .h_flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new(("permission-action", index))
                        .primary()
                        .h(px(38.))
                        .min_w(px(132.))
                        .label(action)
                        .loading(checking)
                        .disabled(
                            (index == 1
                                && (checking
                                    || self.recording.is_running()
                                    || self.recording.is_finishing()))
                                || (index == 0
                                    && self.permissions.microphone == setup::Access::Restricted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let result = match index {
                                0 if this.permissions.microphone == setup::Access::Granted => {
                                    Ok(())
                                }
                                0 if this.permissions.microphone == setup::Access::NotRequested => {
                                    this.effects.request_microphone();
                                    Ok(())
                                }
                                0 => this.effects.open_privacy("Privacy_Microphone"),
                                1 => {
                                    let selected = this
                                        .output_device
                                        .read(cx)
                                        .selected_value()
                                        .map(ToString::to_string)
                                        .unwrap_or_else(|| audio_settings::SYSTEM_DEFAULT.into());
                                    this.effects.check_audio(&mut this.permissions, selected);
                                    Ok(())
                                }
                                _ if this.permissions.accessibility == Some(true) => Ok(()),
                                _ => this.effects.accessibility(&mut this.activity_capture),
                            };
                            this.activity_error = result.err().map(|e| e.to_string());
                            this.permissions.refresh();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(("permission-settings", index))
                        .outline()
                        .h(px(38.))
                        .min_w(px(132.))
                        .label("Open settings")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let result = if index == 2 {
                                this.effects.accessibility(&mut this.activity_capture)
                            } else {
                                this.effects.open_privacy(pane)
                            };
                            this.activity_error = result.err().map(|e| e.to_string());
                            this.permissions.refresh();
                            cx.notify();
                        })),
                );
            let content=div().v_flex().flex_1().min_w_0().gap_3()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_sm().child(description))
                .when(index==0,|body|body
                    .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("Input device"))
                    .child(Select::new(&self.input_device).accessibility_label("Microphone input device"))
                    .child(self.device_test_controls(false,cx))
                    .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("For clear Bluetooth music, use your Mac’s built-in microphone or a USB microphone.")))
                .when(index==1,|body|body
                    .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("Output device"))
                    .child(Select::new(&self.output_device).accessibility_label("System audio output device"))
                    .child(self.device_test_controls(true,cx))
                    .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("Play a little sound, then check audio. The check listens briefly without saving anything.")))
                .child(div().h_flex().items_center().gap_2()
                    .text_color(if allowed {appearance_color(0x65b987,cx)} else {appearance_color(0x71717a,cx)})
                    .child(if allowed {"✓"} else {"○"}).child(state))
                .when(index<2 && self.recording.switching_source(index==1),|body|body.child(div().text_sm().text_color(rgb(ME_COLOR)).child("Switching device…")))
                .child(controls)
                .when(index==2,|body|body.child(self.own_activity_control(cx)));
            list = list.child(
                div()
                    .id(("capture-feature", index))
                    .role(Role::Group)
                    .aria_label(title)
                    .h_flex()
                    .items_start()
                    .gap_4()
                    .py_5()
                    .when(index < 2, |row| {
                        row.border_b_1()
                            .border_color(appearance_color(0xd4d4d8, cx))
                    })
                    .child(Icon::new(icon).size(px(22.)).text_color(rgb(color)))
                    .child(content),
            );
        }
        list.when_some(
            self.permissions
                .error
                .clone()
                .or(self.activity_error.clone()),
            |list, error| {
                list.child(
                    div()
                        .pb_3()
                        .text_sm()
                        .text_color(rgb(0xe66b72))
                        .child(error),
                )
            },
        )
    }
    fn finish_setup(&mut self, settings: bool, cx: &mut Context<Self>) {
        match setup::complete(&self.setup_path) {
            Ok(()) => {
                self.permissions.cancel_check();
                self.device_tests.cancel();
                self.navigation.show_day();
                if settings {
                    self.navigation.open_settings();
                }
                self.status.clear();
            }
            Err(error) => self.status = error.to_string(),
        }
        cx.notify();
    }
    fn setup_page(&self, cx: &mut Context<Self>) -> Div {
        let checks = usize::from(self.permissions.microphone == setup::Access::Granted)
            + usize::from(self.permissions.accessibility == Some(true))
            + usize::from(matches!(
                self.permissions.system_audio,
                setup::AudioCheck::Verified
            ));
        div().size_full().v_flex().p_6().gap_4().bg(appearance_color(0xffffff,cx))
            .text_color(appearance_color(0x27272a,cx)).font_family(".AppleSystemUIFont").text_sm()
            .child(div().w_full().max_w(px(760.)).mx_auto().child(self.page_navigation(cx)))
            .child(div().id("setup-scroll").test_support().flex_1().min_h_0().overflow_y_scroll()
                .child(div().v_flex().w_full().max_w(px(760.)).mx_auto().gap_4()
                    .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child("Make Worklog ready"))
                    .child("Choose what goes on your timeline. Everything stays on this Mac.")
                    .child(div().text_sm().text_color(appearance_color(0x71717a,cx)).child(format!("{checks} of 3 checks complete · updates automatically")))
                    .child(self.permission_checklist(cx))
                    .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("If macOS asks you to restart Worklog after changing access, reopen the app to finish the check."))
                    .child(div().text_sm().text_color(appearance_color(0xe66b72,cx)).child(self.status.clone()))
                    .child(div().v_flex().gap_3().p_5().rounded_xl().border_1().border_color(appearance_color(0xd4d4d8,cx))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Your next step"))
                        .child("Start with the features you’ve enabled, or choose your transcription engine in Settings. Comments are always available.")
                        .child(div().h_flex().gap_3()
                            .child(Button::new("setup-start").primary().large().flex_1().h(px(44.)).label("Start using Worklog")
                                .on_click(cx.listener(|this,_,_,cx|this.finish_setup(false,cx))))
                            .child(Button::new("setup-settings").outline().large().flex_1().h(px(44.)).icon(IconName::Settings).label("Open Settings")
                                .on_click(cx.listener(|this,_,_,cx|this.finish_setup(true,cx))))))
                    .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("You can review setup from Settings at any time."))))
    }

    fn startup_controls(&self, cx: &mut Context<Self>) -> Div {
        div().v_flex().gap_4()
            .child(div().h_flex().justify_between().items_center().gap_4()
                .child(div().v_flex().flex_1().gap_1().child("Start Worklog when I log in")
                    .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("Open the app automatically at macOS login.")))
                .child(Switch::new("launch-at-login").accessibility_label("Start Worklog when I log in").checked(matches!(self.login_status,1|2))
                    .on_change(cx.listener(|this,checked,_,cx|{
                        this.startup_error=this.effects.set_login(*checked).err().map(|e|e.to_string());
                        this.login_status=this.effects.login_status();cx.notify();
                    }))))
            .when(self.login_status==2,|section|section.child(Button::new("approve-login-item").outline().label("Approve in macOS Login Items")
                .on_click(cx.listener(|this,_,_,_|this.effects.open_login_settings()))))
            .child(div().h_flex().justify_between().items_center().gap_4()
                .child(div().v_flex().flex_1().gap_1().child("Start recording when Worklog opens")
                    .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("Use your saved devices and transcription engine. Permissions must be allowed first.")))
                .child(Switch::new("record-on-launch").accessibility_label("Start recording when Worklog opens").checked(self.startup.record_on_launch)
                    .on_change(cx.listener(|this,checked,_,cx|{
                        let mut options=this.startup.clone();options.record_on_launch=*checked;
                        match options.save(&this.startup_path) {Ok(())=>{this.startup=options;this.startup_error=None;},Err(e)=>this.startup_error=Some(e.to_string())};cx.notify();
                    }))))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Stop after inactivity"))
            .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("Inactivity means no keyboard or mouse use and quiet audio on both sources. Listening to a call keeps recording active."))
            .child(RadioGroup::vertical("idle-stop").selected_index(startup::IDLE_OPTIONS.iter().position(|value|*value==self.startup.stop_after_minutes))
                .children(startup::IDLE_OPTIONS.iter().enumerate().map(|(index,value)|Radio::new(("idle-stop-option",index)).label(match value {None=>"Never · record all day".to_owned(),Some(minutes)=>format!("After {minutes} minutes")})))
                .on_change(cx.listener(|this,index,_,cx|{
                    if let Some(value)=startup::IDLE_OPTIONS.get(*index) {
                        let mut options=this.startup.clone();options.stop_after_minutes=*value;
                        match options.save(&this.startup_path) {Ok(())=>{this.startup=options;this.idle_timer.reset();this.startup_error=None;},Err(e)=>this.startup_error=Some(e.to_string())};cx.notify();
                    }
                })))
            .when_some(self.startup_error.clone(),|section,error|section.child(div().text_sm().text_color(rgb(0xe66b72)).child(error)))
    }
    fn settings_page(&self, cx: &mut Context<Self>) -> Div {
        let page = div().v_flex().gap_3()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Settings"),
                )
                .child(self.permission_checklist(cx))
                .child(div().mt_3().font_weight(FontWeight::SEMIBOLD).child("Transcription"))
                .child(div().text_sm().child("Word errors · lower is better"))
                .child(div().text_sm().text_color(appearance_color(0x71717a,cx)).child("11% means about 11 word errors per 100 words in the reference transcript. This is Word Error Rate (WER): words misheard, missed or added."))
                .child(self.engine_picker(cx))
                .child(self.benchmark_notes(cx))
                .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("All engines run locally. Your choice takes effect on the next recording."))
                .child(Button::new("review-setup").ghost().label("Review setup").on_click(cx.listener(|this,_,_,cx|{this.navigation.open_setup();this.permissions.refresh();cx.notify();})))
                .child(div().mt_3().font_weight(FontWeight::SEMIBOLD).child("Startup"))
                .child(self.startup_controls(cx))
                .child(div().mt_3().font_weight(FontWeight::SEMIBOLD).child("Storage"))
                .child("Set WORKLOG_DB before starting Worklog to choose a different database file.")
                .child(div().p_3().rounded_lg().bg(appearance_color(0xf0f2f4,cx)).text_sm().child("WORKLOG_DB=\"$HOME/Documents/worklog.sqlite\" worklog"))
                .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child("Use an absolute path to a SQLite file in an existing folder. Restart Worklog after changing the variable. Changing it selects another database; it does not move existing data. A Finder launch does not inherit variables from your shell."))
                .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child(self.selectable("database-location",format!("Current database: {}",self.store.path().display()),0,0)))
                .child(div().mt_3().text_xs().text_color(appearance_color(0x71717a,cx)).child("Audio and transcription stay on this Mac. Transcript and spans are stored separately in SQLite."));

        div()
            .track_focus(&self.text_focus)
            .size_full()
            .bg(appearance_color(0xffffff, cx))
            .text_color(appearance_color(0x27272a, cx))
            .font_family(".AppleSystemUIFont")
            .text_sm()
            .p(px(24.))
            .child(
                div()
                    .w_full()
                    .max_w(px(760.))
                    .mx_auto()
                    .h_full()
                    .v_flex()
                    .gap_3()
                    .child(self.page_navigation(cx))
                    .child(
                        div()
                            .id("utility-content")
                            .test_support()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(page),
                    )
                    .child(self.footer(cx)),
            )
    }
}
impl Render for Recorder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((time, previous_y)) = self.annotation_anchor.take() {
            let recorder = cx.entity().downgrade();
            self.effects.next_frame(
                window,
                Box::new(move |_, cx| {
                    let _ = recorder.update(cx, |this, cx| {
                        let new_y = this
                            .row_anchors
                            .borrow()
                            .get(&time)
                            .map(|bounds| bounds.origin.y);
                        if let Some(new_y) = new_y {
                            let delta = previous_y - new_y;
                            if delta.as_f32().abs() > 0.5 {
                                let offset = this.scroll.offset();
                                this.scroll.set_offset(point(
                                    offset.x,
                                    (offset.y + delta).clamp(-this.scroll.max_offset().y, px(0.)),
                                ));
                                this.last_scroll_offset = this.scroll.offset();
                                cx.notify();
                            }
                        }
                    });
                }),
            );
        }
        if let Some((target, time)) = self.pending_preview_jump.take() {
            let view = cx.entity().downgrade();
            self.effects.next_frame(
                window,
                Box::new(move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.jump_preview(&target, time, cx));
                }),
            );
        }
        if self.scroll_to_live {
            self.scroll_to_live = false;
            let scroll = self.scroll.clone();
            self.effects.next_frame(
                window,
                Box::new(move |window, _| {
                    scroll.scroll_to_bottom();
                    window.refresh();
                }),
            );
        }
        if self.navigation.is_setup() {
            return self.setup_page(cx).into_any_element();
        }
        if self.navigation.is_settings() {
            return self.settings_page(cx).into_any_element();
        }
        let talk_chart = self.timeline(TimelineFocus::Talk, cx);
        let activity_chart = self.timeline(TimelineFocus::Activity, cx);
        let talking = self.timeline_focus == TimelineFocus::Talk;
        let track_cell = self.track_bounds.clone();
        let connections = self.notes.clone();
        let anchors = self.row_anchors.clone();
        let mut track = div()
            .id("transcript-track")
            .role(Role::Group)
            .aria_label("Transcript range selector")
            .absolute()
            .left(relative(0.5))
            .ml(px(-10.))
            .top_0()
            .bottom_0()
            .w(px(20.))
            .cursor_crosshair()
            .child(
                canvas(
                    move |bounds, _, _| {
                        track_cell.set(bounds);
                    },
                    move |bounds, _, window, cx| {
                        window.paint_quad(fill(
                            Bounds::new(
                                bounds.origin + point(px(9.), px(0.)),
                                size(px(1.), bounds.size.height),
                            ),
                            appearance_color(0xd4d4d8, cx),
                        ));
                        let points = anchors
                            .borrow()
                            .iter()
                            .map(|(time, b)| (*time, b.origin.y.as_f32() + 16.))
                            .collect::<Vec<_>>();
                        for note in &connections {
                            if let Some((from, to)) = timeline_y_at(&points, note.span.from)
                                .zip(timeline_y_at(&points, note.span.to))
                            {
                                let top = from.max(bounds.top().as_f32());
                                let end = to.min(bounds.bottom().as_f32());
                                if end > top {
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(bounds.left() + px(5.), px(top)),
                                            size(px(3.), px(end - top)),
                                        ),
                                        appearance_color(0x9b79c6, cx),
                                    ));
                                }
                            }
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() && this.time_menu.is_none() {
                    this.hover_insert = Some((
                        this.time_at(event.position, true),
                        event.position.y.as_f32(),
                    ));
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !*over {
                    this.hover_insert = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let time = this.time_at(event.position, true);
                    this.time_menu = None;
                    this.drag = Some((RangeGesture::new(time, event.position.y.as_f32()), true));
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        if let Some((time, y)) = self.hover_insert.filter(|_| {
            self.time_menu.is_none()
                && self
                    .drag
                    .as_ref()
                    .is_none_or(|(gesture, _)| !gesture.is_marking())
        }) {
            track = track.child(
                Button::new("timeline-plus")
                    .absolute()
                    .left(px(-2.))
                    .top(px(y - self.track_bounds.get().top().as_f32() - 12.))
                    .size(px(24.))
                    .rounded_full()
                    .border_1()
                    .border_color(appearance_color(0xc7cbd1, cx))
                    .bg(appearance_color(0xffffff, cx))
                    .shadow_sm()
                    .icon(Icon::new(IconName::Plus).size(px(14.)))
                    .accessibility_label(format!("Actions at {}", local(time, false)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.time_menu = Some((time, point(this.track_bounds.get().left(), px(y))));
                        cx.notify();
                    })),
            );
        }
        self.row_anchors.borrow_mut().clear();
        self.preview_anchors.borrow_mut().clear();
        let mut messages = div().v_flex().w_full().gap_2();
        let visible_utterances = if talking {
            self.utterances.clone()
        } else {
            vec![]
        };
        let visible_drafts = if talking { self.drafts.clone() } else { vec![] };
        let visible_activities = if talking {
            vec![]
        } else {
            self.activities.clone()
        };
        let mut previous_time = None;
        let mut previous_speaker = String::new();
        let mut previous_minute = None;
        let mut entries = self.entries.clone().into_iter().peekable();
        let mut activity_groups = activity::app_groups(&visible_activities)
            .into_iter()
            .peekable();
        let empty_range = self.drag.is_none()
            && self.selection.is_some_and(|span| {
                !visible_utterances.iter().any(|u| span.contains(u.time))
                    && !self.entries.iter().any(|entry| span.contains(entry.time))
                    && !visible_drafts.iter().any(|draft| span.contains(draft.time))
                    && !visible_activities
                        .iter()
                        .any(|entry| span.contains(entry.event.time))
            });
        if (visible_utterances.is_empty()
            && self.entries.is_empty()
            && visible_activities.is_empty()
            && visible_drafts.is_empty())
            || empty_range
        {
            let mut empty = self.empty_transcript(
                if !talking {
                    if self.activity_loading {
                        "Loading computer activity…"
                    } else if empty_range {
                        "No activity in this span"
                    } else {
                        "No computer activity for this day"
                    }
                } else if self.recording.is_running()
                    && (!self.recording.audio_running() || !self.capture_modes[1])
                {
                    "Transcript is off"
                } else if self.recording.is_starting() {
                    "Preparing local transcription…"
                } else if self.recording.is_running() {
                    "Listening…"
                } else if self.recording.is_finishing() {
                    "Finishing transcript…"
                } else if empty_range {
                    "No messages in this span"
                } else {
                    "No transcript for this day"
                },
                cx,
            );
            if !empty_range
                && self.selected_day == self.calendar_today
                && !self.recording.is_running()
                && !self.recording.is_finishing()
            {
                empty = empty.child(
                    Button::new("empty-start-recording")
                        .primary()
                        .mt_3()
                        .label("Start recording")
                        .accessibility_label("Start recording in transcript")
                        .icon(Icon::new(AppIcon::Mic))
                        .on_click(cx.listener(|this, _, _, cx| this.start_all_sensors(cx))),
                );
            }
            messages = messages.child(empty.test_support());
        }
        let transcript = ordered_transcript_bubbles(&visible_utterances, &visible_drafts);
        let placements = transcript_placements(&transcript);
        let live_until = chrono::Utc::now().timestamp_millis().min(self.span.to);
        let overlaps = speech_overlap_groups(&transcript, &self.utterance_ends, live_until);
        let mut skip_until = 0;
        for (index, (u, placement)) in transcript
            .iter()
            .zip(placements)
            .enumerate()
            .filter(|(_, (u, _))| day_for(u.time) == self.selected_day)
            .take(if empty_range { 0 } else { usize::MAX })
        {
            if index < skip_until {
                continue;
            }
            messages = self.annotations_before(
                messages,
                &mut entries,
                &mut activity_groups,
                u.time,
                &mut previous_time,
                cx,
            );
            messages = self.gap_before(messages, &mut previous_time, u.time, cx);
            if let Some(group) = overlaps.iter().find(|group| group.start == index) {
                messages = messages.child(self.overlapping_speech(
                    &transcript[group.clone()],
                    live_until,
                    cx,
                ));
                previous_time = transcript[group.clone()]
                    .iter()
                    .map(|row| speech_end(row, &self.utterance_ends, live_until))
                    .max();
                previous_speaker = transcript[group.end - 1].speaker.clone();
                skip_until = group.end;
                continue;
            }
            let marked = self.selection.is_some_and(|s| s.contains(u.time));
            let id = u.utterance_id;
            let mine = u.speaker.eq_ignore_ascii_case("Me");
            let same_speaker = previous_speaker == u.speaker;
            previous_speaker = u.speaker.clone();
            let bubble = self.speech_bubble(&u, marked, cx);
            let minute = u.time.div_euclid(60_000) * 60_000;
            let show_minute = previous_minute != Some(minute);
            previous_minute = Some(minute);
            messages = messages.child(
                div()
                    .relative()
                    .w_full()
                    .h_flex()
                    .child(self.row_anchor(u.time))
                    .child(
                        self.preview_anchor(
                            id.map(minimap::Target::Message)
                                .unwrap_or_else(|| minimap::Target::Draft(u.source.clone())),
                        ),
                    )
                    .when(show_minute, |row| {
                        row.child(Self::minute_marker(minute, cx))
                    })
                    .when(
                        placement != SpeechPlacement::Center
                            && speech_end(u, &self.utterance_ends, live_until) > u.time,
                        |row| {
                            row.child(Self::speech_timing_bar(
                                u,
                                speech_end(u, &self.utterance_ends, live_until),
                                true,
                                cx,
                            ))
                        },
                    )
                    .when(mine, |row| row.justify_end())
                    .when(!same_speaker, |row| row.mt_2())
                    .child(if placement == SpeechPlacement::Center {
                        Self::solo_speech_lane(bubble)
                    } else {
                        Self::speech_lane(mine, bubble)
                    }),
            );
            if let Some(end) = id.and_then(|id| self.utterance_ends.get(&id)) {
                previous_time = Some(previous_time.map_or(*end, |before| before.max(*end)));
            }
        }
        if !empty_range {
            messages = self.annotations_before(
                messages,
                &mut entries,
                &mut activity_groups,
                i64::MAX,
                &mut previous_time,
                cx,
            );
        }
        if !empty_range && self.selected_day == self.calendar_today && previous_time.is_some() {
            messages = self.gap_before(messages, &mut previous_time, self.span.to, cx);
        }
        let content = div()
            .id("recorder")
            .test_support()
            .relative()
            .size_full()
            .bg(appearance_color(0xffffff, cx))
            .text_color(appearance_color(0x27272a, cx))
            .font_family(".AppleSystemUIFont")
            .text_sm()
            .p(px(24.))
            .v_flex()
            .gap_3()
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some((mut gesture, track)) = this.drag {
                    let end = this.time_at(e.position, track);
                    let selection = gesture.update(end, e.position.y.as_f32());
                    if gesture.is_marking() {
                        this.selection = selection;
                        this.pending_connection = None;
                        this.range_start = None;
                        this.editing_note = None;
                    }
                    this.drag = Some((gesture, track));
                    cx.notify();
                } else if this.minimap_scrolling {
                    let time = this.time_at(e.position, false);
                    this.scroll_to_time(time, cx);
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, e: &MouseUpEvent, window, cx| {
                this.minimap_scrolling = false;
                if let Some((mut gesture, track)) = this.drag.take() {
                    let time = this.time_at(e.position, track);
                    let selection = gesture.update(time, e.position.y.as_f32());
                    if gesture.is_marking() {
                        this.selection = selection;
                        this.prepare_span(e.position.y.as_f32(), window, cx);
                    } else if track {
                        this.time_menu = Some((time, e.position));
                    } else {
                        this.hover_minimap = Some((time, e.position.y.as_f32()));
                        this.scroll_to_time(time, cx);
                    }
                    cx.notify();
                }
            }))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                        "{} · Europe/Berlin",
                        self.selected_day.format("%-d %B %Y")
                    )))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .when(self.selected_day == self.calendar_today, |row| {
                                row.child(
                                    div()
                                        .text_xs()
                                        .text_color(appearance_color(0x71717a, cx))
                                        .child(
                                            chrono::DateTime::from_timestamp_millis(self.span.to)
                                                .unwrap_or_default()
                                                .with_timezone(&chrono_tz::Europe::Berlin)
                                                .format("%H:%M:%S")
                                                .to_string(),
                                        ),
                                )
                            })
                            .when(self.selection.is_some(), |row| {
                                row.child(
                                    Button::new("share-selection")
                                        .small()
                                        .icon(AppIcon::MessageCircle)
                                        .label("Copy for agent")
                                        .accessibility_label("Share selected range")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if let Some(span) = this.selection {
                                                this.start_context(
                                                    span.from,
                                                    Some(span.to),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        })),
                                )
                            })
                            .child(
                                Button::new("settings")
                                    .small()
                                    .ghost()
                                    .icon(IconName::Settings)
                                    .accessibility_label("Settings")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.time_menu = None;
                                        this.navigation.open_settings();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("close-worklog")
                                    .small()
                                    .ghost()
                                    .icon(IconName::Close)
                                    .accessibility_label("Close Worklog")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.request_shutdown(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_stretch()
                    .justify_center()
                    .relative()
                    .px(px(96.))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .max_w(px(1280.))
                            .min_h_0()
                            .v_flex()
                            .gap_3()
                            .child(
                                div()
                                    .w_full()
                                    .h_flex()
                                    .text_xs()
                                    .text_color(appearance_color(0x71717a, cx))
                                    .when(!talking, |row| {
                                        row.child(
                                            div().w_full().text_center().child("Computer activity"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("transcript")
                                    .test_support()
                                    .role(Role::Group)
                                    .aria_label(if talking {
                                        "Conversation transcript"
                                    } else {
                                        "Computer activity timeline"
                                    })
                                    // Extend the scroll clip to the workspace edge while
                                    // preserving the existing speech/ruler alignment.
                                    .ml(px(-24.))
                                    .pl(px(24.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        div()
                                            .relative()
                                            .w_full()
                                            .min_h_full()
                                            .v_flex()
                                            .justify_end()
                                            .child(track.test_support())
                                            .child(messages.flex_shrink_0()),
                                    ),
                            )
                            .child(div().relative().h_flex().justify_center().when(
                                (!self.utterances.is_empty()
                                    || !self.entries.is_empty()
                                    || !self.activities.is_empty())
                                    && !empty_range
                                    && (self.selection.is_some() || !self.at_live_edge),
                                |row| {
                                    row.child(
                                        Button::new("live")
                                            .primary()
                                            .small()
                                            .label("↓ Back to live")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.selection = None;
                                                this.editing_note = None;
                                                this.navigation.show_day();
                                                this.scroll_to_live = true;
                                                this.at_live_edge = true;
                                                this.status.clear();
                                                cx.notify();
                                            })),
                                    )
                                },
                            ))
                            .child(self.capture_footer(cx)),
                    )
                    .child(
                        div()
                            .id("timeline-minimaps")
                            .test_support()
                            .absolute()
                            .right(px(-16.))
                            .top_0()
                            .bottom_0()
                            .w(px(96.))
                            .h_full()
                            .flex_shrink_0()
                            .v_flex()
                            .gap_2()
                            .child(self.timeline_focus_control(cx))
                            .child(
                                div()
                                    .h_flex()
                                    .justify_between()
                                    .flex_1()
                                    .min_h_0()
                                    .child(talk_chart.test_support())
                                    .child(activity_chart.test_support()),
                            )
                            .child(
                                div().h_flex().justify_center().gap(px(2.)).children(
                                    [
                                        ("Me", ME_COLOR),
                                        ("Them", THEM_COLOR),
                                        ("Computer activity", 0x62b3a1),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(
                                        |(index, (label, color))| {
                                            div()
                                                .id(("minimap-color", index))
                                                .role(Role::Note)
                                                .aria_label(format!("{label} legend"))
                                                .size(px(5.))
                                                .rounded_full()
                                                .bg(speech_mark_color(color, cx))
                                                .tooltip(move |window, cx| {
                                                    Tooltip::element(move |_, _| {
                                                        div()
                                                            .id("minimap-legend-tooltip")
                                                            .role(Role::Note)
                                                            .aria_label(label)
                                                            .child(label)
                                                            .test_support()
                                                    })
                                                    .build(window, cx)
                                                })
                                                .test_support()
                                        },
                                    ),
                                ),
                            ),
                    ),
            );
        let _ = window;
        self.frame(content, cx).into_any_element()
    }
}
/// Preserve the standard macOS titled, resizable window.
fn desktop_window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(100.), px(100.)),
            size(px(960.), px(830.)),
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("Worklog".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        ..Default::default()
    }
}

pub fn run() -> anyhow::Result<()> {
    shutdown::install_signals()?;
    let path = match std::env::var_os("WORKLOG_DB") {
        Some(path) => PathBuf::from(path),
        None => {
            let dir = PathBuf::from(
                std::env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("HOME missing"))?,
            )
            .join("Library/Application Support/worklog");
            std::fs::create_dir_all(&dir)?;
            dir.join("worklog.sqlite")
        }
    };
    let data = load_desktop(path, |path| {
        let dir = host::ensure(path)?;
        let fixture = std::env::var("TEAM_UP_SPIKE_TRANSCRIPT")
            .ok()
            .filter(|s| !s.is_empty());
        let _: serde_json::Value = host::protocol::call(
            &dir.join("storage.sock"),
            "storage.bootstrap",
            serde_json::json!({"fixture":fixture}),
        )?;
        Ok(())
    })?;
    launch_desktop(data, Rc::new(effects::Native), |initialize| {
        desktop_application()
            .with_assets(gpui_kit_assets::AllAssets)
            .run(initialize)
    });
    Ok(())
}

fn load_desktop(
    path: PathBuf,
    initialize: impl FnOnce(&std::path::Path) -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<DesktopData> {
    let runtime = tokio::runtime::Runtime::new()?;
    let (store, utterances, notes) =
        runtime.block_on(runtime.spawn_blocking(move || -> anyhow::Result<_> {
            initialize(&path)?;
            let store = Store::open_view(&path)?;
            let utterances = store.utterances()?;
            let notes = store.notes()?;
            drop(store);
            let store = Store::open_view(&path)?;
            Ok((store, utterances, notes))
        }))??;
    let samples = fixture(false)?;
    let span = day_extent(&samples)?;
    Ok(DesktopData {
        store,
        samples,
        span,
        utterances,
        notes,
    })
}

struct DesktopData {
    store: Store,
    samples: Vec<Sample>,
    span: Span,
    utterances: Vec<Utterance>,
    notes: Vec<Note>,
}

fn launch_desktop(
    data: DesktopData,
    effects: Rc<dyn effects::Effects>,
    application: impl FnOnce(Box<dyn FnOnce(&mut App)>),
) {
    application(Box::new(move |cx| {
        gpui::init(cx);
        if let Err(error) = shutdown::install_quit_guard() {
            eprintln!("{error:#}");
            shutdown::allow_exit();
            cx.quit();
            return;
        }
        Theme::sync_system_appearance(None, cx);
        let options = desktop_window_options();
        let window_effects = effects.clone();
        if let Err(e) = window_effects.open_window(
            options,
            cx,
            Box::new(move |window, cx| {
                cx.new(|cx| {
                    Recorder::new(
                        data.store,
                        data.samples,
                        data.span,
                        data.utterances,
                        data.notes,
                        effects,
                        window,
                        cx,
                    )
                })
            }),
        ) {
            eprintln!("Window failed: {e}");
            shutdown::allow_exit();
            cx.quit();
            return;
        }
        cx.activate(true);
    }));
}

#[cfg(test)]
mod selectable_content_tests {
    use super::copyable;
    use super::gpui;
    use gpui::AppContext;
    use gpui::Focusable;
    use gpui::component::StyledExt;
    use gpui::{
        Context, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement, Render,
        Styled, TestAppContext, Window, div, point, px,
    };

    struct CopyProbe {
        focus: gpui::FocusHandle,
        composer: gpui::Entity<gpui::component::input::TextareaState>,
    }
    impl Render for CopyProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .track_focus(&self.focus)
                .v_flex()
                .child(div().w(px(300.)).h(px(32.)).child(copyable(
                    "first",
                    "First utterance",
                    1000,
                    0,
                    self.focus.clone(),
                )))
                .child(div().w(px(300.)).h(px(32.)).child(copyable(
                    "second",
                    "Second <utterance> & notes",
                    2000,
                    0,
                    self.focus.clone(),
                )))
                .child(
                    div()
                        .mt_2()
                        .w(px(300.))
                        .h(px(80.))
                        .child(gpui::component::input::Textarea::new(&self.composer)),
                )
        }
    }

    #[gpui::test]
    fn drag_select_and_copy_across_transcript_items(cx: &mut TestAppContext) {
        cx.update(gpui::init);
        let composer = std::rc::Rc::new(std::cell::RefCell::new(None));
        let editor = composer.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let input = cx.new(|cx| gpui::component::input::TextareaState::new(window, cx));
            *editor.borrow_mut() = Some(input.clone());
            let content = cx.new(|cx| CopyProbe {
                focus: cx.focus_handle(),
                composer: input,
            });
            gpui::base::Root::new(content, window, cx)
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_down(
            point(px(1.), px(12.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            point(px(280.), px(44.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_up(
            point(px(280.), px(44.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert_eq!(
                gpui::base::TextSelection::selected_text(window, cx),
                "First utterance\nSecond <utterance> & notes"
            );
        });
        cx.simulate_keystrokes("cmd-c");
        assert_eq!(
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
            Some("First utterance\nSecond <utterance> & notes".into())
        );
        let Some(composer) = composer.borrow().clone() else {
            panic!("Missing composer");
        };
        cx.update(|window, cx| composer.read(cx).focus_handle(cx).focus(window, cx));
        cx.simulate_keystrokes("cmd-v");
        assert_eq!(
            composer.read_with(cx, |input, _| input.value().to_string()),
            "First utterance\nSecond <utterance> & notes"
        );
    }
}

#[cfg(test)]
mod retired_breakpoint_tests {
    use super::comment_entry;
    use crate::TimelineEntry;
    #[test]
    fn authored_text_survives_without_empty_range_endpoints() {
        let mut entry = TimelineEntry {
            id: 1,
            time: 1000,
            utterance_id: None,
            body: String::new(),
            breakpoint: true,
            label: String::new(),
        };
        assert!(comment_entry(entry.clone()).is_none());
        entry.label = "Topic changed".into();
        entry.body = "Follow up tomorrow".into();
        let Some(comment) = comment_entry(entry) else {
            panic!("Lost existing annotation")
        };
        assert_eq!(comment.body, "Topic changed\nFollow up tomorrow");
        assert!(!comment.breakpoint);
    }
}

#[cfg(test)]
mod speech_layout_tests {
    use super::gpui;
    use super::{Recorder, copyable};
    use gpui::component::StyledExt;
    use gpui::{
        AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled,
        TestAppContext, Window, div, px,
    };
    type SpeechBounds = std::rc::Rc<std::cell::RefCell<[Option<gpui::Bounds<gpui::Pixels>>; 2]>>;
    struct SpeechProbe {
        focus: gpui::FocusHandle,
        bounds: SpeechBounds,
    }
    impl Render for SpeechProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut rows = div().w(px(900.)).v_flex();
            for mine in [false, true] {
                let name = if mine { "me-probe" } else { "them-probe" };
                let measured = self.bounds.clone();
                let bubble = div().on_children_prepainted(move |bounds, _, _| {
                    measured.borrow_mut()[usize::from(mine)] = bounds.first().copied();
                }).id(name)
                    .max_w_full().v_flex().px_4().py_3()
                    .child(copyable(if mine {"me-text"} else {"them-text"},
                        "A complete sentence should wrap naturally across the speaker column instead of becoming a narrow tower of single words.",
                        if mine {2000} else {1000}, 0, self.focus.clone()));
                rows = rows.child(Recorder::speech_lane(mine, bubble));
            }
            rows
        }
    }
    #[gpui::test]
    fn selectable_speech_uses_equal_readable_columns(cx: &mut TestAppContext) {
        cx.update(gpui::init);
        let measured: SpeechBounds = Default::default();
        let probe_bounds = measured.clone();
        let (_, window) = cx.add_window_view(move |window, cx| {
            let probe = cx.new(|cx| SpeechProbe {
                focus: cx.focus_handle(),
                bounds: probe_bounds,
            });
            gpui::base::Root::new(probe, window, cx)
        });
        window.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let Some(me) = measured.borrow()[1] else {
            panic!("Missing Me bubble")
        };
        let Some(them) = measured.borrow()[0] else {
            panic!("Missing Them bubble")
        };
        assert!(
            me.size.width > px(220.),
            "Me collapsed to min-content width: {:?}",
            me.size
        );
        assert!((me.size.width - them.size.width).abs() < px(1.));
        assert!(
            me.left() > px(450.) && them.right() < px(450.),
            "Speech crossed its center line"
        );
    }
}

#[cfg(test)]
mod utterance_timing_tests {
    #[test]
    fn exact_ranges_live_ends_and_missing_legacy_ends_are_distinguished() {
        let from = chrono::DateTime::parse_from_rfc3339("2026-11-11T10:30:02+01:00")
            .unwrap_or_default()
            .timestamp_millis();
        assert_eq!(
            super::utterance_time_range(from, Some(from + 7000), false),
            "10:30:02–10:30:09"
        );
        assert_eq!(
            super::utterance_time_range(from, None, true),
            "10:30:02–live"
        );
        assert_eq!(
            super::utterance_time_range(from, None, false),
            "10:30:02–end unknown"
        );
    }
}

#[cfg(test)]
mod window_chrome_tests {
    use super::desktop_window_options;
    #[test]
    fn desktop_uses_standard_native_window_chrome() {
        let options = desktop_window_options();
        assert!(options.is_minimizable && options.is_resizable);
        let Some(titlebar) = options.titlebar else {
            panic!("Native titlebar missing")
        };
        assert!(!titlebar.appears_transparent);
        assert_eq!(titlebar.title.as_deref(), Some("Worklog"));
        assert!(titlebar.traffic_light_position.is_none());
    }
}

#[cfg(feature = "test-support")]
#[path = "gui_testing.rs"]
pub mod testing;

#[cfg(all(test, feature = "test-support"))]
#[path = "../tests/unit/gui_edges.rs"]
mod edge_contracts;

#[cfg(test)]
#[path = "../tests/unit/minimap_marks.rs"]
mod minimap_mark_contracts;

#[cfg(test)]
mod compact_time_tests {
    use super::utterance_time_label;
    #[test]
    fn times_use_minutes_and_a_readable_duration() {
        assert_eq!(utterance_time_label(0, Some(1000), false), "01:00 · 1 sec");
        assert_eq!(
            utterance_time_label(0, Some(61_000), false),
            "01:00 · 1 min 1 sec"
        );
        assert_eq!(
            utterance_time_label(0, Some(60_000), false),
            "01:00 · 1 min"
        );
        assert_eq!(utterance_time_label(0, None, true), "01:00 · live");
        assert_eq!(utterance_time_label(0, None, false), "01:00");
    }
}
