//! Commit graph lanes of the log, computed from the parents of commits in topological order (children before
//! parents), as `features/vcs/graph.ts` does for the web log. Pages continue from the state of the one before.

use crate::theme::Palette;
use gpui_kit::Hsla;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seg {
    pub from: usize,
    pub to: usize,
    pub color: usize,
    pub dashed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRow {
    pub lane: usize,
    pub color: usize,
    /// Top half: lines entering from the previous row, ending at the node's level.
    pub up: Vec<Seg>,
    /// Bottom half: lines leaving towards the next row.
    pub down: Vec<Seg>,
    pub width: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Lane {
    id: String,
    color: usize,
    dashed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct GraphState {
    lanes: Vec<Option<Lane>>,
    next_color: usize,
}

pub struct Node<'a> {
    pub id: &'a str,
    pub parents: &'a [String],
    pub dashed: &'a [bool],
}

fn put(lanes: &mut Vec<Option<Lane>>, at: usize, lane: Option<Lane>) {
    if at >= lanes.len() {
        lanes.resize(at + 1, None);
    }
    lanes[at] = lane;
}

fn first_free(lanes: &[Option<Lane>]) -> usize {
    lanes.iter().position(Option::is_none).unwrap_or(lanes.len())
}

pub fn compute(commits: &[Node], state: GraphState) -> (Vec<GraphRow>, GraphState) {
    let GraphState { mut lanes, mut next_color } = state;
    let mut rows = Vec::with_capacity(commits.len());
    for c in commits {
        let matching: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.as_ref().is_some_and(|l| l.id == c.id))
            .map(|(i, _)| i)
            .collect();
        let (lane, color) = match matching.first() {
            Some(&m) => (m, lanes[m].as_ref().map_or(0, |l| l.color)),
            None => {
                next_color += 1;
                (first_free(&lanes), next_color - 1)
            }
        };
        let width_before = lanes.len();
        let up: Vec<Seg> = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                let l = l.as_ref()?;
                Some(Seg { from: i, to: if l.id == c.id { lane } else { i }, color: l.color, dashed: l.dashed })
            })
            .collect();
        for &m in &matching {
            lanes[m] = None;
        }
        put(&mut lanes, lane, None);
        let mut down: Vec<Seg> = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.as_ref().map(|l| Seg { from: i, to: i, color: l.color, dashed: l.dashed }))
            .collect();
        for (k, p) in c.parents.iter().enumerate() {
            let dashed = c.dashed.get(k).copied().unwrap_or(false);
            if k == 0 {
                put(&mut lanes, lane, Some(Lane { id: p.clone(), color, dashed }));
                down.push(Seg { from: lane, to: lane, color, dashed });
                continue;
            }
            let existing = lanes.iter().position(|l| l.as_ref().is_some_and(|l| l.id == *p));
            if let Some(slot) = existing {
                let color = lanes[slot].as_ref().map_or(0, |l| l.color);
                down.push(Seg { from: lane, to: slot, color, dashed });
                continue;
            }
            let slot = first_free(&lanes);
            let col = next_color;
            next_color += 1;
            put(&mut lanes, slot, Some(Lane { id: p.clone(), color: col, dashed }));
            down.push(Seg { from: lane, to: slot, color: col, dashed });
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        let width_after = down.iter().map(|s| s.to + 1).max().unwrap_or(0);
        rows.push(GraphRow { lane, color, up, down, width: width_before.max(width_after).max(lane + 1) });
    }
    (rows, GraphState { lanes, next_color })
}

/// The lane colours of the web (`LANE_COLORS`), cycled by colour index.
pub fn lane_color(index: usize, p: &Palette) -> Hsla {
    [p.accent, p.vcs_added, p.vcs_modified, p.warning, p.info, p.success, p.link, p.danger][index % 8]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Head,
    Local,
    Remote,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefLabel {
    pub kind: RefKind,
    pub text: String,
}

/// `refLabels` of `logOptions.ts` with the defaults (not compact, tag names shown): HEAD, local branches, remote
/// branches (a name with a slash when the remotes are not known), tags.
pub fn ref_labels(refs: &[String], remotes: &std::collections::HashSet<String>) -> Vec<RefLabel> {
    let is_remote = |r: &str| if remotes.is_empty() { r.contains('/') } else { remotes.contains(r) };
    let label = |kind, text: &str| RefLabel { kind, text: text.to_owned() };
    let branches: Vec<&String> = refs.iter().filter(|r| *r != "HEAD" && !r.starts_with("tag: ")).collect();
    let mut out = Vec::new();
    if refs.iter().any(|r| r == "HEAD") {
        out.push(label(RefKind::Head, "HEAD"));
    }
    out.extend(branches.iter().filter(|b| !is_remote(b)).map(|b| label(RefKind::Local, b)));
    out.extend(branches.iter().filter(|b| is_remote(b)).map(|b| label(RefKind::Remote, b)));
    out.extend(refs.iter().filter_map(|r| r.strip_prefix("tag: ")).map(|t| label(RefKind::Tag, t)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(list: &[(&str, &[&str])]) -> Vec<GraphRow> {
        let owned: Vec<(String, Vec<String>)> =
            list.iter().map(|(id, p)| (id.to_string(), p.iter().map(|s| s.to_string()).collect())).collect();
        let nodes: Vec<Node> = owned.iter().map(|(id, p)| Node { id, parents: p, dashed: &[] }).collect();
        compute(&nodes, GraphState::default()).0
    }

    #[test]
    fn a_linear_history_stays_in_lane_zero() {
        let rows = run(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert!(rows.iter().all(|r| r.lane == 0 && r.width == 1));
        assert_eq!(rows[1].up.len(), 1);
        assert!(rows[2].down.is_empty());
    }

    #[test]
    fn a_merge_opens_a_second_lane_and_the_fork_closes_it() {
        // m merges b into a's line; f is the fork point of both
        let rows = run(&[("m", &["a", "b"]), ("a", &["f"]), ("b", &["f"]), ("f", &[])]);
        assert_eq!(rows[0].down.iter().map(|s| (s.from, s.to)).collect::<Vec<_>>(), vec![(0, 0), (0, 1)]);
        assert_eq!(rows[2].lane, 1);
        assert_eq!(rows[3].lane, 0);
        assert!(rows[3].up.iter().any(|s| s.from == 1 && s.to == 0));
    }

    #[test]
    fn pages_continue_from_the_state() {
        let all =
            [("m", vec!["a".to_owned(), "b".to_owned()]), ("a", vec!["f".to_owned()]), ("b", vec!["f".to_owned()])];
        let nodes: Vec<Node> = all.iter().map(|(id, p)| Node { id, parents: p, dashed: &[] }).collect();
        let (first, state) = compute(&nodes[..2], GraphState::default());
        let (second, _) = compute(&nodes[2..], state);
        let (whole, _) = compute(&nodes, GraphState::default());
        assert_eq!([first, second].concat(), whole);
    }

    #[test]
    fn refs_are_grouped_as_the_web_does() {
        let refs: Vec<String> = ["tag: v1", "origin/main", "main", "HEAD"].iter().map(|s| s.to_string()).collect();
        let kinds: Vec<_> = ref_labels(&refs, &Default::default()).into_iter().map(|l| (l.kind, l.text)).collect();
        assert_eq!(
            kinds,
            vec![
                (RefKind::Head, "HEAD".into()),
                (RefKind::Local, "main".into()),
                (RefKind::Remote, "origin/main".into()),
                (RefKind::Tag, "v1".into())
            ]
        );
    }
}
