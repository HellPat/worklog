//! Bundled GUI contribution for this vertical slice.
use super::*;
impl Recorder {
    pub(crate) fn activity_row(
        &self,
        group: &activity::ActivityGroup,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = group.id();
        let time = group.time();
        let application = group
            .entries
            .first()
            .map(|entry| entry.event.application.clone())
            .unwrap_or_default();
        let pages = activity::page_groups(&group.entries);
        let mut tree = div().v_flex().gap_1();
        for (index, page) in pages.iter().enumerate() {
            let Some(first) = page.entries.first() else {
                continue;
            };
            let page_id = first.id;
            let expanded = self.expanded_app_visits.contains(&page_id);
            let title = if first.event.window.is_empty() {
                first.event.summary()
            } else {
                first.event.window.clone()
            };
            let mut node = div()
                .relative()
                .child(self.preview_anchor(minimap::Target::Activity(page_id)))
                .pl_4()
                .py_1()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(1.))
                        .bg(rgb(0x71c4b6))
                        .when(index + 1 == pages.len(), |line| line.h(px(14.)))
                        .when(index + 1 < pages.len(), |line| line.h_full()),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(14.))
                        .w(px(12.))
                        .h(px(1.))
                        .bg(rgb(0x71c4b6)),
                )
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new(("activity-page", page_id as usize))
                                .ghost()
                                .size(px(20.))
                                .icon(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .accessibility_label(format!(
                                    "{} page {}",
                                    if expanded { "Collapse" } else { "Expand" },
                                    title
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.expanded_app_visits.remove(&page_id) {
                                        this.expanded_app_visits.insert(page_id);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .v_flex()
                                .gap_1()
                                .child(div().text_sm().line_clamp(2).child(self.selectable(
                                    ("activity-page-title", page_id as usize),
                                    title,
                                    first.event.time,
                                    10,
                                )))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(appearance_color(0x71717a, cx))
                                        .child(local(first.event.time, false)),
                                ),
                        ),
                );
            if expanded {
                let mut events = div()
                    .ml(px(10.))
                    .pl_3()
                    .border_l_1()
                    .border_color(rgb(0x71c4b6))
                    .v_flex()
                    .gap_2()
                    .py_2();
                if let Some(url) = page
                    .entries
                    .iter()
                    .find_map(|entry| entry.event.url.clone())
                {
                    events = events.child(div().text_xs().text_color(rgb(0x71c4b6)).child(
                        self.selectable(
                            ("activity-page-url", page_id as usize),
                            url,
                            first.event.time,
                            11,
                        ),
                    ));
                }
                for entry in &page.entries {
                    events = events.child(
                        div()
                            .id(("activity-action", entry.id as usize))
                            .role(Role::Note)
                            .aria_label(format!(
                                "{} {}",
                                local(entry.event.time, true),
                                entry.event.summary()
                            ))
                            .v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(appearance_color(0x71717a, cx))
                                    .child(local(entry.event.time, true)),
                            )
                            .child(div().text_sm().child(self.selectable(
                                ("activity-event-action", entry.id as usize),
                                entry.event.summary(),
                                entry.event.time,
                                12,
                            ))),
                    );
                }
                node = node.child(events);
            }
            tree = tree.child(node);
        }
        let events = group.entries.clone();
        let bubble = div()
            .w_full()
            .min_w_0()
            .p_3()
            .rounded_lg()
            .bg(rgb(if cx.theme().is_dark() {
                0x26343b
            } else {
                0xeaf0f3
            }))
            .v_flex()
            .gap_2()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(AppIcon::MousePointer).size(px(14.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.selectable(
                                ("activity-app-name", id as usize),
                                application,
                                time,
                                8,
                            )),
                    )
                    .child(
                        Button::new(("activity-inspect", id as usize))
                            .ghost()
                            .size(px(24.))
                            .icon(AppIcon::FileCode)
                            .accessibility_label("Inspect activity in editor")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let result = this
                                    .store
                                    .activity_details(&events)
                                    .and_then(|events| {
                                        activity::write_details(
                                            &this.store.path().with_file_name("activity-details"),
                                            &events,
                                        )
                                    })
                                    .and_then(|path| this.effects.open_details(&path));
                                this.activity_error = result.err().map(|error| error.to_string());
                                cx.notify();
                            })),
                    ),
            )
            .child(tree);
        div()
            .id(("activity-row", id as usize))
            .role(Role::Group)
            .aria_label(format!("Computer activity at {}", local(time, false)))
            .relative()
            .w_full()
            .h_flex()
            .justify_center()
            .py_2()
            .child(self.row_anchor(time))
            .child(Self::minute_marker(time, cx))
            .child(div().w(relative(0.84)).min_w_0().px_4().child(bubble))
    }
    pub(crate) fn own_activity_control(&self, cx: &mut Context<Self>) -> Div {
        div().v_flex().gap_2().mt_2()
            .child(div().font_weight(FontWeight::MEDIUM).child("Worklog’s own activity"))
            .child(RadioGroup::horizontal("worklog-own-activity").w_full().gap_2()
                .selected_index(activity::OwnActivity::ALL.iter().position(|mode|*mode==self.own_activity))
                .children(activity::OwnActivity::ALL.iter().enumerate().map(|(index,mode)| {
                    Radio::new(("own-activity-option",index)).label(mode.label())
                        .flex_1().p_3().border_1().rounded_lg()
                        .border_color(appearance_color(if *mode==self.own_activity {ME_COLOR}else{0xd4d4d8},cx))
                }))
                .on_change(cx.listener(|this,index: &usize,_,cx| {
                    if let Some(mode)=activity::OwnActivity::ALL.get(*index) {
                        match mode.save(&this.activity_settings_path) {
                            Ok(())=>{
                                this.own_activity=*mode;
                                this.activities=this.store.activity_display_for_day(this.selected_day).unwrap_or_default().into_iter()
                                    .filter(|entry|mode.shows(&entry.event)).collect();
                                this.activity_error=None;
                            }
                            Err(error)=>this.activity_error=Some(error.to_string()),
                        }
                        cx.notify();
                    }
                })))
            .child(div().text_xs().text_color(appearance_color(0x71717a,cx)).child(match self.own_activity {
                activity::OwnActivity::Off=>"Worklog’s own activity is not recorded. Other apps are unaffected; existing records are kept.",
                activity::OwnActivity::Hidden=>"Recorded, but hidden from the timeline and minimap. Available through the CLI. This is the default.",
                activity::OwnActivity::Visible=>"Recorded and shown on the timeline and minimap, including previously hidden activity.",
            }))
    }
}
