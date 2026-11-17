//! Audio presentation and transcript contract, independent of the GUI runtime.
#[derive(Clone, Debug)]
pub struct Utterance {
    pub id: i64,
    pub time: i64,
    pub speaker: String,
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct LiveUtterance {
    pub source: String,
    pub time: i64,
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct TranscriptBubble {
    pub utterance_id: Option<i64>,
    pub source: String,
    pub time: i64,
    pub speaker: String,
    pub text: String,
}
/// Streaming text occupies its chronological position from its first delta.
/// Finalization changes its contents/style, rather than moving it past notes.
pub fn ordered_transcript_bubbles(
    utterances: &[Utterance],
    drafts: &[LiveUtterance],
) -> Vec<TranscriptBubble> {
    let mut rows: Vec<_> = utterances
        .iter()
        .map(|u| TranscriptBubble {
            utterance_id: Some(u.id),
            source: if u.speaker.eq_ignore_ascii_case("Me") {
                "microphone"
            } else {
                "system audio"
            }
            .into(),
            time: u.time,
            speaker: u.speaker.clone(),
            text: u.text.clone(),
        })
        .chain(drafts.iter().map(|draft| {
            TranscriptBubble {
                utterance_id: None,
                source: draft.source.clone(),
                time: draft.time,
                speaker: if draft.source == "microphone" {
                    "Me"
                } else {
                    "Them"
                }
                .into(),
                text: draft.text.clone(),
            }
        }))
        .collect();
    rows.sort_by(|a, b| a.time.cmp(&b.time).then_with(|| a.source.cmp(&b.source)));
    rows
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechPlacement {
    Center,
    Left,
    Right,
}

/// Solo speech stays centered. Only conversations with words from both sources
/// use opposite sides. A five-minute quiet gap starts a separate conversation.
pub fn transcript_placements(rows: &[TranscriptBubble]) -> Vec<SpeechPlacement> {
    let mut placements = vec![SpeechPlacement::Center; rows.len()];
    let mut start = 0;
    while start < rows.len() {
        let mut end = start + 1;
        while end < rows.len() && rows[end].time.saturating_sub(rows[end - 1].time) < 300_000 {
            end += 1;
        }
        let speakers = rows[start..end].iter().fold(0, |speakers, row| {
            let text = row.text.trim();
            if text.is_empty() || (row.utterance_id.is_none() && text == "Listening…") {
                speakers
            } else {
                speakers
                    | if row.speaker.eq_ignore_ascii_case("Me") {
                        1
                    } else {
                        2
                    }
            }
        });
        if speakers == 3 {
            for index in start..end {
                placements[index] = if rows[index].speaker.eq_ignore_ascii_case("Me") {
                    SpeechPlacement::Right
                } else {
                    SpeechPlacement::Left
                };
            }
        }
        start = end;
    }
    placements
}

/// Connected intervals may share a visual row only when opposite speakers
/// really overlap. Missing final end times never invent simultaneous speech.
pub fn speech_overlap_groups(
    rows: &[TranscriptBubble],
    ends: &std::collections::BTreeMap<i64, i64>,
    live_until: i64,
) -> Vec<std::ops::Range<usize>> {
    let end = |row: &TranscriptBubble| speech_end(row, ends, live_until);
    let mut groups = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        let mut stop = start + 1;
        let mut until = end(&rows[start]);
        while stop < rows.len() && rows[stop].time < until {
            until = until.max(end(&rows[stop]));
            stop += 1;
        }
        let mut last = [i64::MIN; 2];
        let mut speakers = 0;
        let mut lanes_clear = true;
        for row in &rows[start..stop] {
            let lane = usize::from(row.speaker.eq_ignore_ascii_case("Me"));
            lanes_clear &= row.time >= last[lane] && end(row) > row.time;
            last[lane] = end(row);
            if !(row.utterance_id.is_none() && matches!(row.text.trim(), "" | "Listening…")) {
                speakers |= 1 << lane;
            }
        }
        if stop > start + 1 && speakers == 3 && lanes_clear {
            groups.push(start..stop);
        }
        start = stop;
    }
    groups
}

pub fn speech_end(
    row: &TranscriptBubble,
    ends: &std::collections::BTreeMap<i64, i64>,
    live_until: i64,
) -> i64 {
    row.utterance_id
        .and_then(|id| ends.get(&id).copied())
        .unwrap_or_else(|| {
            if row.utterance_id.is_none() {
                live_until
            } else {
                row.time
            }
        })
        .max(row.time)
}
