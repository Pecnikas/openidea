//! Back / Forward history (cmd-[ and cmd-]), as the web editor keeps it: `entries[index]` is the current place and
//! follows the caret; only a navigation that changes the caret line or the file leaves the place behind. A back
//! entry within `MERGE_LINES` lines of the one before it replaces it.

use std::path::PathBuf;

pub const MERGE_LINES: u32 = 4;
const MAX_ENTRIES: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
}

fn same_place(a: &Place, b: &Place) -> bool {
    a.path == b.path && a.line.abs_diff(b.line) < MERGE_LINES
}

pub const MERGE_VISIT_LINES: u32 = 5;
const MAX_VISITS: usize = 60;

/// A place of the caret for Recent Locations: the line's text, whether an edit was made there, when.
#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    pub place: Place,
    pub text: String,
    pub changed: bool,
    pub at: std::time::SystemTime,
}

/// Recent Locations as the web records them: most recent first, visits within `MERGE_VISIT_LINES` lines merge
/// and keep the changed flag.
#[derive(Default)]
pub struct Visits(Vec<Visit>);

impl Visits {
    pub fn record(&mut self, visit: Visit) {
        let near = |v: &Visit| {
            v.place.path == visit.place.path && v.place.line.abs_diff(visit.place.line) <= MERGE_VISIT_LINES
        };
        let changed = visit.changed || self.0.iter().find(|v| near(v)).is_some_and(|v| v.changed);
        self.0.retain(|v| !near(v));
        self.0.insert(0, Visit { changed, ..visit });
        self.0.truncate(MAX_VISITS);
    }

    pub fn list(&self) -> &[Visit] {
        &self.0
    }

    pub fn remove_path(&mut self, path: &std::path::Path) {
        self.0.retain(|v| v.place.path != path);
    }
}

/// "Just now", "14 minutes ago", "3 hours ago", "2 days ago".
pub fn ago(secs: u64) -> String {
    let plural = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match secs {
        0..60 => "Just now".into(),
        60..3600 => plural(secs / 60, "minute"),
        3600..86400 => plural(secs / 3600, "hour"),
        _ => plural(secs / 86400, "day"),
    }
}

#[derive(Default)]
pub struct History {
    entries: Vec<Place>,
    index: usize,
}

impl History {
    pub fn current(&self) -> Option<&Place> {
        self.entries.get(self.index)
    }

    pub fn can_go_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.index + 1 < self.entries.len()
    }

    /// Records the caret place; `navigation`: the move came from a navigation command. A file switch always counts.
    pub fn update(&mut self, place: Place, navigation: bool) {
        let Some(cur) = self.entries.get(self.index) else {
            self.entries = vec![place];
            self.index = 0;
            return;
        };
        let switched = cur.path != place.path;
        if !switched && (!navigation || cur.line == place.line) {
            self.entries[self.index] = place;
            return;
        }
        self.entries.truncate(self.index + 1);
        if self.index > 0 && same_place(&self.entries[self.index - 1], &self.entries[self.index]) {
            self.entries.remove(self.index - 1);
        }
        self.entries.push(place);
        if self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
        self.index = self.entries.len() - 1;
    }

    /// Moves to the previous accepted entry, skipping duplicates of the current place that stale entries expose.
    pub fn back(&mut self, accept: impl Fn(&Place) -> bool) -> Option<Place> {
        self.step((0..self.index).rev(), accept)
    }

    pub fn forward(&mut self, accept: impl Fn(&Place) -> bool) -> Option<Place> {
        self.step(self.index + 1..self.entries.len(), accept)
    }

    fn step(&mut self, candidates: impl Iterator<Item = usize>, accept: impl Fn(&Place) -> bool) -> Option<Place> {
        let cur = self.entries.get(self.index).cloned();
        let mut skipped = false;
        for i in candidates {
            let candidate = &self.entries[i];
            if !accept(candidate) {
                skipped = true;
                continue;
            }
            if skipped && cur.as_ref().is_some_and(|c| same_place(candidate, c)) {
                continue;
            }
            self.index = i;
            return Some(candidate.clone());
        }
        None
    }

    /// Drops the entries of a deleted file.
    pub fn remove_path(&mut self, path: &std::path::Path) {
        let cur = self.entries.get(self.index).cloned();
        self.entries.retain(|e| e.path != path);
        self.index = match cur.filter(|c| c.path != path) {
            Some(c) => self.entries.iter().position(|e| *e == c).unwrap_or(0),
            None => self.entries.len().saturating_sub(1),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{History, Place, Visit, Visits, ago};
    use std::time::SystemTime;

    fn visit(path: &str, line: u32, changed: bool) -> Visit {
        Visit { place: Place { path: path.into(), line, col: 0 }, text: String::new(), changed, at: SystemTime::now() }
    }

    #[test]
    fn visits_merge_by_line_and_keep_the_changed_flag() {
        let mut v = Visits::default();
        v.record(visit("a", 10, true));
        v.record(visit("b", 1, false));
        v.record(visit("a", 14, false));
        let list: Vec<_> = v.list().iter().map(|v| (v.place.path.to_str().unwrap(), v.place.line, v.changed)).collect();
        assert_eq!(list, [("a", 14, true), ("b", 1, false)]);
        v.record(visit("a", 40, false));
        assert_eq!(v.list().len(), 3);
        assert_eq!(
            (ago(5), ago(61), ago(7200), ago(86400 * 3)),
            ("Just now".into(), "1 minute ago".into(), "2 hours ago".into(), "3 days ago".into())
        );
    }

    fn at(path: &str, line: u32) -> Place {
        Place { path: path.into(), line, col: 0 }
    }

    #[test]
    fn navigation_leaves_the_place_behind_and_typing_does_not() {
        let mut h = History::default();
        h.update(at("a", 1), false);
        h.update(at("a", 2), false);
        assert!(!h.can_go_back(), "a caret move is not a navigation");
        h.update(at("a", 50), true);
        assert!(h.can_go_back());
        h.update(at("b", 3), false);
        assert_eq!(h.back(|_| true), Some(at("a", 50)));
        assert_eq!(h.back(|_| true), Some(at("a", 2)));
        assert_eq!(h.back(|_| true), None);
        assert_eq!(h.forward(|_| true), Some(at("a", 50)));
        h.update(at("c", 1), true);
        assert!(!h.can_go_forward(), "a new navigation drops the forward entries");
    }

    #[test]
    fn close_places_merge_and_unreachable_ones_are_skipped() {
        let mut h = History::default();
        h.update(at("a", 10), false);
        h.update(at("a", 12), true);
        h.update(at("a", 40), true);
        assert_eq!(h.back(|_| true), Some(at("a", 12)));
        assert_eq!(h.back(|_| true), None, "the entry 2 lines from the first replaced it");
        let mut h = History::default();
        h.update(at("a", 1), false);
        h.update(at("gone", 1), false);
        h.update(at("b", 1), false);
        assert_eq!(h.back(|p| p.path != std::path::Path::new("gone")), Some(at("a", 1)));
        h.remove_path(std::path::Path::new("a"));
        assert!(h.current().is_some());
    }
}
