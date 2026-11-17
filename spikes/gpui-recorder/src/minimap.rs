//! Small chronological context around the exact minimap jump time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Me,
    Them,
    Activity,
    Comment,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Message(i64),
    Draft(String),
    Activity(i64),
    Comment(i64),
}

#[derive(Default)]
pub struct Hover {
    rail: bool,
    preview: bool,
    left: Option<std::time::Instant>,
}
impl Hover {
    pub fn rail(&mut self, over: bool, now: std::time::Instant) {
        self.rail = over;
        self.update(now);
    }
    pub fn preview(&mut self, over: bool, now: std::time::Instant) {
        self.preview = over;
        self.update(now);
    }
    fn update(&mut self, now: std::time::Instant) {
        if self.rail || self.preview {
            self.left = None;
        } else {
            self.left.get_or_insert(now);
        }
    }
    pub fn expired(&self, now: std::time::Instant) -> bool {
        !self.rail
            && !self.preview
            && self.left.is_some_and(|left| {
                now.saturating_duration_since(left) >= std::time::Duration::from_millis(300)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub target: Target,
    pub time: i64,
    pub label: String,
    pub text: String,
    pub kind: Kind,
    pub streaming: bool,
}
/// Choose the five closest items, then restore chronological reading order.
/// No invented rows in empty or sparsely populated days.
pub fn nearby(mut items: Vec<Preview>, time: i64) -> Vec<Preview> {
    items.sort_by_key(|item| (item.time.abs_diff(time), item.time));
    items.truncate(5);
    items.sort_by_key(|item| item.time);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(time: i64) -> Preview {
        Preview {
            target: Target::Message(time),
            time,
            label: String::new(),
            text: String::new(),
            kind: Kind::Me,
            streaming: false,
        }
    }
    #[test]
    fn context_is_nearby_and_chronological_at_middle_and_edges() {
        let items: Vec<_> = (0..10).map(|n| item(n * 1000)).collect();
        let times = |t| {
            nearby(items.clone(), t)
                .iter()
                .map(|i| i.time)
                .collect::<Vec<_>>()
        };
        assert_eq!(times(5000), vec![3000, 4000, 5000, 6000, 7000]);
        assert_eq!(times(0), vec![0, 1000, 2000, 3000, 4000]);
        assert_eq!(times(9000), vec![5000, 6000, 7000, 8000, 9000]);
        assert_eq!(times(i64::MAX).len(), 5);
    }
    #[test]
    fn empty_days_and_short_days_are_not_padded() {
        assert!(nearby(vec![], 0).is_empty());
        assert_eq!(
            nearby(vec![item(20), item(10)], 12),
            vec![item(10), item(20)]
        );
    }
}

#[cfg(test)]
mod hover_contracts {
    use super::Hover;
    use std::time::{Duration, Instant};
    #[test]
    fn crossing_the_gap_into_a_lens_keeps_it_open_until_both_surfaces_are_left() {
        let now = Instant::now();
        let mut hover = Hover::default();
        assert!(!hover.expired(now));
        hover.rail(true, now);
        assert!(!hover.expired(now + Duration::from_secs(10)));
        hover.rail(false, now);
        assert!(!hover.expired(now + Duration::from_millis(299)));
        hover.preview(true, now + Duration::from_millis(200));
        assert!(!hover.expired(now + Duration::from_secs(10)));
        hover.preview(false, now + Duration::from_secs(11));
        hover.rail(
            false,
            now + Duration::from_secs(11) + Duration::from_millis(100),
        );
        assert!(!hover.expired(now + Duration::from_secs(11) + Duration::from_millis(299)));
        assert!(hover.expired(now + Duration::from_secs(11) + Duration::from_millis(300)));
        hover.rail(true, now + Duration::from_secs(12));
        assert!(!hover.expired(now + Duration::from_secs(13)));
    }
}

/// A compact chat separator replaces empty clock rows after a real break.
pub fn quiet_gap_label(from: i64, to: i64) -> Option<String> {
    let minutes = to.saturating_sub(from) / 60_000;
    if minutes < 5 {
        return None;
    }
    let hours = minutes / 60;
    let remainder = minutes % 60;
    let amount = if hours == 0 {
        format!("{minutes} minutes")
    } else if remainder == 0 {
        format!("{hours} hour{}", if hours == 1 { "" } else { "s" })
    } else {
        format!(
            "{hours} hour{} {remainder} minute{}",
            if hours == 1 { "" } else { "s" },
            if remainder == 1 { "" } else { "s" }
        )
    };
    Some(format!("~{amount} passed"))
}

#[cfg(test)]
mod gap_tests {
    use super::quiet_gap_label;
    #[test]
    fn gaps_are_compact_and_only_follow_real_breaks() {
        for (minutes, expected) in [
            (0, None),
            (4, None),
            (5, Some("~5 minutes passed")),
            (45, Some("~45 minutes passed")),
            (60, Some("~1 hour passed")),
            (61, Some("~1 hour 1 minute passed")),
            (125, Some("~2 hours 5 minutes passed")),
        ] {
            assert_eq!(quiet_gap_label(0, minutes * 60_000).as_deref(), expected);
        }
        assert_eq!(quiet_gap_label(300_000, 299_999), None);
        assert_eq!(quiet_gap_label(i64::MAX, i64::MIN), None);
    }
}
