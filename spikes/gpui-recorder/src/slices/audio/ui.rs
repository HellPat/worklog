//! Bundled GUI contribution for this vertical slice.
use super::*;
use gpui::base::TestSupportExt;
impl Recorder {
    pub(crate) fn speech_timing_bar(
        row: &TranscriptBubble,
        to: i64,
        on_axis: bool,
        cx: &App,
    ) -> AnyElement {
        let mine = row.speaker.eq_ignore_ascii_case("Me");
        let range = utterance_time_range(row.time, Some(to), row.utterance_id.is_none());
        div()
            .id(SharedString::from(format!(
                "speech-range-{}-{}",
                row.source, row.time
            )))
            .role(Role::Note)
            .aria_label(format!("{} speaking {range}", row.speaker))
            .absolute()
            .top(px(4.))
            .bottom(px(4.))
            .w(px(3.))
            .rounded_full()
            .when(on_axis, |bar| {
                bar.left(relative(0.5)).ml(px(if mine { 2. } else { -5. }))
            })
            .when(!on_axis && mine, |bar| bar.left(px(2.)))
            .when(!on_axis && !mine, |bar| bar.right(px(2.)))
            .bg(rgb(Self::speech_background(mine, cx)))
            .border_1()
            .border_color(appearance_color(0x71717a, cx))
            .tooltip(move |window, cx| Tooltip::new(range.clone()).build(window, cx))
            .test_support()
            .into_any_element()
    }
    pub(crate) fn overlapping_speech(
        &self,
        rows: &[TranscriptBubble],
        live_until: i64,
        cx: &App,
    ) -> AnyElement {
        let end = |row: &TranscriptBubble| speech_end(row, &self.utterance_ends, live_until);
        let mut times: Vec<_> = rows.iter().flat_map(|row| [row.time, end(row)]).collect();
        times.sort_unstable();
        times.dedup();
        // Event boundaries share grid lines. Text determines the minimum row
        // height, keeping interruptions aligned without clipping long passages.
        let mut group = div()
            .id(("speech-overlap", rows[0].time as usize))
            .role(Role::Group)
            .aria_label("Overlapping speech")
            .relative()
            .w_full()
            .grid()
            .grid_cols(2)
            .mt_2();
        for row in rows {
            let to = end(row);
            let start = times.binary_search(&row.time).unwrap_or(0);
            let stop = times.binary_search(&to).unwrap_or(start + 1);
            let mine = row.speaker.eq_ignore_ascii_case("Me");
            let marked = self.selection.is_some_and(|span| span.contains(row.time));
            let anchors = self.row_anchors.clone();
            let endpoint = canvas(
                move |bounds, _, _| {
                    anchors.borrow_mut().insert(
                        to,
                        Bounds::new(
                            point(bounds.left(), bounds.bottom() - px(16.)),
                            size(bounds.size.width, px(0.)),
                        ),
                    );
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full();
            group = group.child(
                div()
                    .relative()
                    .min_w_0()
                    .row_start(start as i16 + 1)
                    .row_end(stop as i16 + 1)
                    .col_start(if mine { 2 } else { 1 })
                    .px_4()
                    .py_1()
                    .child(self.row_anchor(row.time))
                    .child(endpoint)
                    .child(
                        self.preview_anchor(
                            row.utterance_id
                                .map(minimap::Target::Message)
                                .unwrap_or_else(|| minimap::Target::Draft(row.source.clone())),
                        ),
                    )
                    .child(Self::speech_timing_bar(row, to, false, cx))
                    .child(
                        self.speech_bubble(row, marked, cx)
                            .w_full()
                            .min_w_0()
                            .test_support(),
                    ),
            );
        }
        for index in 0..times.len() - 1 {
            group = group.child(
                div()
                    .relative()
                    .col_start(1)
                    .col_end(3)
                    .row_start(index as i16 + 1)
                    .row_end(index as i16 + 2)
                    .min_h(px(12.)),
            );
        }
        group.test_support().into_any_element()
    }
    pub(crate) fn speech_background(mine: bool, cx: &App) -> u32 {
        if cx.theme().is_dark() {
            if mine { 0x284769 } else { 0x2a2d33 }
        } else if mine {
            0xdceaf7
        } else {
            0xf0f2f4
        }
    }
    pub(crate) fn speech_lane(mine: bool, bubble: Stateful<Div>) -> Div {
        // Selectable text has a small intrinsic width. Give the bubble its lane
        // width explicitly so it wraps to the column, rather than to one word.
        let bubble = bubble.w_full().min_w_0();
        let lane = div()
            .w(relative(0.5))
            .flex_shrink_0()
            .min_w_0()
            .px_4()
            .h_flex();
        let empty = || div().w(relative(0.5)).min_w_0();
        if mine {
            div()
                .w_full()
                .h_flex()
                .child(empty())
                .child(lane.child(bubble.test_support()))
        } else {
            div()
                .w_full()
                .h_flex()
                .child(lane.justify_end().child(bubble.test_support()))
                .child(empty())
        }
    }
    pub(crate) fn solo_speech_lane(bubble: Stateful<Div>) -> Div {
        div().w_full().h_flex().justify_center().child(
            div()
                .w(relative(0.72))
                .max_w(px(640.))
                .min_w_0()
                .px_4()
                .child(bubble.w_full().min_w_0().test_support()),
        )
    }
    pub(crate) fn bubble_metadata(
        &self,
        _speaker: &str,
        time: i64,
        end: Option<i64>,
        streaming: bool,
        mine: bool,
        cx: &App,
    ) -> Div {
        let range = utterance_time_range(time, end, streaming);
        div()
            .h_flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(rgb(if cx.theme().is_dark() {
                if mine { 0xc3d2e3 } else { 0xabb2bc }
            } else {
                0x526273
            }))
            .child(
                self.selectable(
                    "message-time",
                    utterance_time_label(time, end, streaming),
                    time,
                    2,
                )
                .id(("speech-time", time as usize))
                .test_support()
                .role(Role::Note)
                .aria_label(format!("Speech time {range}"))
                .tooltip(move |window, cx| Tooltip::new(range.clone()).build(window, cx)),
            )
            .child(self.speaker_avatar(mine, time))
    }
    pub(crate) fn recording_meter(&self, _cx: &App) -> Div {
        let mut meter = div()
            .id("recording-meter")
            .role(Role::Meter)
            .aria_label("Microphone level")
            .h(px(24.))
            .h_flex()
            .items_center()
            .gap(px(3.));
        for level in self.meter_levels {
            meter = meter.child(
                div()
                    .w(px(3.))
                    .h(px(3. + level * 19.))
                    .rounded_full()
                    .bg(rgb(0xffffff)),
            );
        }
        div().child(meter)
    }
    pub(crate) fn device_test_controls(&self, output: bool, cx: &mut Context<Self>) -> Div {
        let level = if self.recording.is_running() {
            self.recording.input_level()
        } else {
            self.device_tests.level()
        };
        let active = self.device_tests.busy();
        let message = match &self.device_tests.state {
            device_test::State::Idle => None,
            device_test::State::Microphone => Some("Speak to see your input level.".to_owned()),
            device_test::State::Output => Some("Playing through the selected output…".to_owned()),
            device_test::State::Finished(text) | device_test::State::Failed(text) => {
                Some(text.clone())
            }
        }
        .filter(|_| self.device_tests.output == output);

        div()
            .v_flex()
            .gap_2()
            .child(
                div()
                    .h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        Button::new(if output { "test-output" } else { "test-input" })
                            .outline()
                            .h(px(38.))
                            .min_w(px(132.))
                            .label(if output {
                                "Play test sound"
                            } else if self.recording.is_running() {
                                "Live input"
                            } else {
                                "Test microphone"
                            })
                            .disabled(
                                active
                                    || (!output
                                        && (self.recording.is_running()
                                            || self.permissions.microphone
                                                != setup::Access::Granted)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let selected = if output {
                                    this.output_device.read(cx).selected_value()
                                } else {
                                    this.input_device.read(cx).selected_value()
                                }
                                .map(ToString::to_string)
                                .unwrap_or_else(|| audio_settings::SYSTEM_DEFAULT.into());
                                this.effects
                                    .test_device(&mut this.device_tests, output, selected);
                                cx.notify();
                            })),
                    )
                    .when(!output, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .max_w(px(220.))
                                .h(px(8.))
                                .rounded_full()
                                .bg(appearance_color(0xd4d4d8, cx))
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative((level * 5.).clamp(0., 1.)))
                                        .rounded_full()
                                        .bg(rgb(ME_COLOR)),
                                ),
                        )
                    }),
            )
            .when_some(message, |row, message| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(appearance_color(0x71717a, cx))
                        .child(message),
                )
            })
    }
    pub(crate) fn engine_picker(&self, cx: &mut Context<Self>) -> RadioGroup {
        RadioGroup::vertical("transcription-engine")
            .w_full()
            .gap_2()
            .selected_index(Some(self.engine))
            .children(
                local_audio::ModelChoice::ALL
                    .iter()
                    .enumerate()
                    .map(|(index, model)| {
                        let description = match model {
                                local_audio::ModelChoice::Parakeet => "Choose for conversations in European languages when you can wait for completed passages. Supports 25 European languages; text arrives in roughly twelve-second chunks.",
                                local_audio::ModelChoice::Nemotron => "Choose for live conversations. Words appear while you speak, then settle into the final transcript. Supports multilingual streaming.",
                                local_audio::ModelChoice::Whisper => "Choose for a broader range of languages, or try it when another engine struggles with your audio. Completed text arrives in roughly twelve-second chunks.",
                            };
                        Radio::new(("engine-option", index))
                            .accessibility_label(model.short_name())
                            .w_full()
                            .p_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(appearance_color(
                                if self.engine == index {
                                    0x8dbdeb
                                } else {
                                    0xd4d4d8
                                },
                                cx,
                            ))
                            .child(
                                div()
                                    .v_flex()
                                    .gap_2()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .h_flex()
                                            .justify_between()
                                            .gap_3()
                                            .flex_wrap()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(model.short_name()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .px_2()
                                                    .py_1()
                                                    .rounded_md()
                                                    .bg(appearance_color(0xedf4fb, cx))
                                                    .text_color(appearance_color(0x586c82, cx))
                                                    .child(benchmarks::delivery(*model)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(appearance_color(0x71717a, cx))
                                            .child(description),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(appearance_color(0x71717a, cx))
                                            .child(model.label()),
                                    )
                                    .child(div().h_flex().gap_2().children(
                                        benchmarks::LANGUAGES.iter().enumerate().map(
                                            |(language, name)| {
                                                let score = benchmarks::for_model(*model)
                                                    .and_then(|b| b.wer[language]);
                                                div()
                                                    .v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .p_2()
                                                    .gap_1()
                                                    .rounded_md()
                                                    .bg(appearance_color(0xf8fafb, cx))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(appearance_color(
                                                                0x71717a, cx,
                                                            ))
                                                            .child(*name),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .child(benchmarks::wer_label(score)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(appearance_color(
                                                                0x71717a, cx,
                                                            ))
                                                            .child("word errors"),
                                                    )
                                            },
                                        ),
                                    )),
                            )
                    }),
            )
            .on_change(cx.listener(|this, index: &usize, _, cx| {
                if let Some(model) = local_audio::ModelChoice::ALL.get(*index) {
                    let mut settings =
                        audio_settings::AudioSettings::load(&this.audio_settings_path);
                    settings.model = *model;
                    match settings.save(&this.audio_settings_path) {
                        Ok(()) => {
                            this.engine = *index;
                            this.status.clear();
                        }
                        Err(error) => this.status = error.to_string(),
                    }
                    cx.notify();
                }
            }))
    }
    pub(crate) fn benchmark_notes(&self, cx: &mut Context<Self>) -> Div {
        div().v_flex().gap_2().text_xs().text_color(appearance_color(0x71717a,cx))
            .child("Published model results. Compare models within each language: English and the other languages use different test recordings. Quality on your Mac can differ.")
            .when_some(benchmarks::catalog(), |section,catalog| section
                .child(Button::new("asr-benchmark-source").link()
                    .label(format!("Open ASR Leaderboard · v{} · {}",catalog.version,catalog.published))
                    .on_click(|_,_,cx| {
                        if let Some(catalog)=benchmarks::catalog() {cx.open_url(&catalog.source);}
                    })))
    }
}

impl Recorder {
    fn speaker_avatar(&self, mine: bool, time: i64) -> AnyElement {
        let avatar = div()
            .id(("speaker-avatar", time as usize))
            .test_support()
            .role(Role::Image)
            .aria_label(if mine { "Me" } else { "Them" })
            .flex_shrink_0()
            .size(px(24.))
            .rounded_full()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(0xffffff))
            .bg(rgb(if mine { 0x43678c } else { 0x58616c }))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(rgb(0xffffff));
        if mine {
            if let Some(photo) = &self.account_photo {
                return avatar
                    .child(
                        img(photo.clone())
                            .size_full()
                            .rounded_full()
                            .object_fit(ObjectFit::Cover),
                    )
                    .into_any_element();
            }
        }
        avatar
            .child(if mine { "M" } else { "T" })
            .into_any_element()
    }
    pub(crate) fn speech_bubble(
        &self,
        u: &TranscriptBubble,
        marked: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let id = u.utterance_id;
        let streaming = id.is_none();
        let mine = u.speaker.eq_ignore_ascii_case("Me");
        let background = Self::speech_background(mine, cx);
        let mut bubble = div()
            .id(match id {
                Some(id) => ElementId::from(("utterance", id as usize)),
                None => ElementId::from(SharedString::from(format!("live-utterance-{}", u.source))),
            })
            .role(Role::Group)
            .aria_label(if streaming {
                format!("Live transcript {}: {}", u.speaker, u.text)
            } else {
                format!("{}, {}: {}", u.speaker, local(u.time, false), u.text)
            })
            .relative()
            .max_w_full()
            .px_4()
            .py_3()
            .rounded_2xl()
            .when(mine, |bubble| bubble.rounded_bl_sm())
            .when(!mine, |bubble| bubble.rounded_br_sm())
            .border_1()
            .border_color(if marked {
                rgb(0x8dbdeb).into()
            } else {
                transparent_black()
            })
            .bg(rgb(background))
            .when(streaming, |bubble| {
                bubble
                    .text_color(appearance_color(0x71717a, cx))
                    .opacity(0.65)
            })
            .text_size(px(15.))
            .line_height(relative(1.45))
            .v_flex()
            .gap_1()
            .child(self.selectable(
                SharedString::from(format!("transcript-text-{}-{}", u.source, u.time)),
                u.text.clone(),
                u.time,
                0,
            ))
            .child(self.bubble_metadata(
                &u.speaker,
                u.time,
                id.and_then(|id| self.utterance_ends.get(&id).copied()),
                streaming,
                mine,
                cx,
            ));
        {
            if let Some(id) = id
                && let Some(replies) = self.replies.get(&id).cloned()
            {
                for (reply_index, reply) in replies.into_iter().enumerate() {
                    bubble = bubble.child(
                        div()
                            .id(("reply-body", reply_index))
                            .role(Role::Note)
                            .aria_label(reply.clone())
                            .mt_2()
                            .ml_4()
                            .pl_3()
                            .py_2()
                            .border_l_2()
                            .border_color(appearance_color(0x9b79c6, cx))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(appearance_color(0x71717a, cx))
                                    .child("Comment"),
                            )
                            .child(self.selectable(
                                ("reply-text", reply_index),
                                reply,
                                u.time,
                                3 + reply_index as u64,
                            )),
                    );
                }
            }
        }

        bubble
    }
}
