use super::{ME_COLOR, MiniMap, THEM_COLOR};
use crate::{Note, Sample, Span, TimelineEntry, Utterance};
use std::{cell::Cell, rc::Rc};

fn rail() -> MiniMap {
    MiniMap {
        samples: vec![],
        recorded: vec![],
        span: Span { from: 0, to: 1000 },
        notes: vec![],
        entries: vec![],
        utterances: vec![],
        selection: None,
        viewport: None,
        activity_times: vec![],
        bounds: Rc::new(Cell::new(Default::default())),
    }
}
fn colors(map: &MiniMap, rows: usize) -> Vec<u32> {
    map.marks(28., rows as f32 * 8.)
        .into_iter()
        .map(|(_, color)| color)
        .collect()
}
fn event(time: i64, breakpoint: bool) -> TimelineEntry {
    TimelineEntry {
        id: time + 1,
        time,
        utterance_id: None,
        body: "Note".into(),
        breakpoint,
        label: String::new(),
    }
}

#[test]
fn mixed_turns_do_not_invent_overlap_but_real_overlap_uses_two_adjacent_speaker_colors() {
    let mut map = rail();
    map.recorded = vec![
        (Span { from: 0, to: 400 }, 1),
        (
            Span {
                from: 400,
                to: 1000,
            },
            2,
        ),
    ];
    assert_eq!(colors(&map, 1), [THEM_COLOR]);
    map.recorded = vec![
        (Span { from: 0, to: 500 }, 1),
        (
            Span {
                from: 500,
                to: 1000,
            },
            2,
        ),
    ];
    assert_eq!(colors(&map, 1), [ME_COLOR]);
    map.recorded.push((Span { from: 250, to: 260 }, 3));
    assert_eq!(colors(&map, 1), [ME_COLOR, THEM_COLOR]);
    map.recorded = vec![(Span { from: 0, to: 1000 }, u8::MAX)];
    assert_eq!(colors(&map, 1), [ME_COLOR, THEM_COLOR]);
}

#[test]
fn samples_and_legacy_utterances_supply_colors_without_filling_real_recorded_gaps() {
    let mut map = rail();
    map.span.to = 180_000;
    map.samples = vec![
        Sample {
            time: 0,
            me: 1.,
            them: 0.,
        },
        Sample {
            time: 60_000,
            me: 0.,
            them: 1.,
        },
        Sample {
            time: 120_000,
            me: 1.,
            them: 1.,
        },
    ];
    assert_eq!(
        colors(&map, 3),
        [ME_COLOR, THEM_COLOR, ME_COLOR, THEM_COLOR]
    );
    map.recorded = vec![(
        Span {
            from: 60_000,
            to: 120_000,
        },
        2,
    )];
    assert_eq!(colors(&map, 3), [0xd4d4d8, THEM_COLOR, 0xd4d4d8]);
    map.recorded.clear();
    map.samples.clear();
    map.utterances = vec![
        Utterance {
            id: 1,
            time: 1,
            speaker: "mE".into(),
            text: "Mine".into(),
        },
        Utterance {
            id: 2,
            time: 60_000,
            speaker: "Them".into(),
            text: "Theirs".into(),
        },
    ];
    assert_eq!(colors(&map, 3), [ME_COLOR, THEM_COLOR, 0xd4d4d8]);
}

#[test]
fn comments_override_speech_and_activity_and_retired_empty_breakpoints_do_not_appear() {
    let mut map = rail();
    map.recorded = vec![(Span { from: 0, to: 1000 }, 3)];
    map.activity_times = vec![0];
    map.entries.push(event(0, false));
    assert_eq!(colors(&map, 1), [0x9b79c6]);
    map.entries[0].breakpoint = true;
    assert_eq!(colors(&map, 1), [ME_COLOR, THEM_COLOR]);
    map.recorded.clear();
    assert_eq!(colors(&map, 1), [0x62b3a1]);
    map.activity_times.clear();
    assert_eq!(colors(&map, 1), [0xd4d4d8]);
}

#[test]
fn legacy_range_endpoints_remain_visible_without_coloring_the_entire_day() {
    let mut map = rail();
    map.span.to = 1200;
    map.notes.push(Note {
        span: Span { from: 0, to: 1000 },
        label: "Earlier saved range".into(),
        body: "Context".into(),
    });
    let marks = colors(&map, 12);
    assert_eq!(marks[0], 0x9b79c6);
    assert_eq!(marks[10], 0x9b79c6);
    assert!(marks[1..10].iter().all(|color| *color == 0xd4d4d8));
    assert_eq!(marks[11], 0xd4d4d8);
}

#[test]
fn time_boundaries_keep_adjacent_events_in_their_own_rows() {
    let mut map = rail();
    map.recorded = vec![
        (Span { from: -500, to: 0 }, 3),
        (Span { from: 0, to: 500 }, 1),
        (
            Span {
                from: 500,
                to: 1000,
            },
            2,
        ),
        (
            Span {
                from: 1000,
                to: 1500,
            },
            3,
        ),
    ];
    assert_eq!(colors(&map, 2), [ME_COLOR, THEM_COLOR]);
    map.recorded.clear();
    map.activity_times = vec![-1, 500, 1000];
    assert_eq!(colors(&map, 2), [0xd4d4d8, 0x62b3a1]);
}

#[test]
fn selection_and_viewport_use_distinct_widths_keep_speech_color_and_fit_narrow_rails() {
    let mut map = rail();
    map.viewport = Some(Span { from: 0, to: 1000 });
    let visible = map.marks(28., 8.);
    assert_eq!(visible[0].1, 0x71717a);
    assert_eq!(visible[0].0.size.width.as_f32(), 18.);
    map.selection = map.viewport;
    assert_eq!(map.marks(28., 8.)[0].0.size.width.as_f32(), 22.);
    map.recorded.push((Span { from: 0, to: 1000 }, 1));
    assert_eq!(colors(&map, 1), [ME_COLOR]);
    let narrow = map.marks(5., 8.);
    assert_eq!(narrow[0].0.size.width.as_f32(), 5.);
    assert_eq!(narrow[0].0.origin.x.as_f32(), 0.);
    map.selection = None;
    map.viewport = None;
    let normal = map.marks(28., 16.);
    assert_eq!(normal[0].0.size.width.as_f32(), 12.);
    assert_eq!(normal[0].0.origin.x.as_f32(), 8.);
    assert_eq!(normal[0].0.origin.y.as_f32(), 4.);
    assert_eq!(normal[1].0.origin.y.as_f32(), 12.);
    assert_eq!(normal[0].0.size.height.as_f32(), 2.);
}

#[test]
fn tiny_or_empty_plot_geometry_still_has_a_bounded_mark_calculation() {
    let mut map = rail();
    map.span = Span { from: 0, to: 0 };
    let marks = map.marks(0., 0.);
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].0.size.width.as_f32(), 0.);
    assert_eq!(marks[0].0.origin.y.as_f32(), 0.);
    assert_eq!(marks[0].1, 0xd4d4d8);
}
