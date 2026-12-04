//! The diff viewer as an editor tab: the committed text against the working tree, side by side or
//! unified, with word emphasis, collapsed unchanged parts and a jump from change to change. Reading
//! the two sides, diffing and parsing run off the UI thread; an answer that is late is dropped.

use crate::git::Git;
use crate::theme::{self, metrics};
use crate::workspace::Workspace;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffFile, DiffInlineUnit, DiffLinePosition, DiffMode, DiffSide, DiffState};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::*;
use similar::{Algorithm, DiffOp, capture_diff_slices, group_diff_ops};
use std::path::PathBuf;

actions!(difftab, [NextChange, PreviousChange]);

const CONTEXT: usize = 3;

fn key(line: &str, ignore_whitespace: bool) -> String {
    let line = line.trim_end_matches(['\n', '\r']);
    if ignore_whitespace { line.split_whitespace().collect::<Vec<_>>().join(" ") } else { line.to_owned() }
}

/// A unified patch of `rel` that holds the whole file as context: the viewer folds the unchanged
/// parts itself. With `ignore_whitespace` lines that differ only in whitespace count as equal.
pub fn patch(rel: &str, old: &str, new: &str, ignore_whitespace: bool) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let keys = |lines: &[&str]| lines.iter().map(|l| key(l, ignore_whitespace)).collect::<Vec<_>>();
    let ops = capture_diff_slices(Algorithm::Myers, &keys(&a), &keys(&b));
    if ops.iter().all(|op| matches!(op, DiffOp::Equal { .. })) {
        return String::new();
    }
    let mut out = format!("diff --git a/{rel} b/{rel}\n");
    out.push_str(&if old.is_empty() { "--- /dev/null\n".to_owned() } else { format!("--- a/{rel}\n") });
    out.push_str(&if new.is_empty() { "+++ /dev/null\n".to_owned() } else { format!("+++ b/{rel}\n") });
    let line = |out: &mut String, sign: char, text: &str| {
        out.push(sign);
        out.push_str(text.trim_end_matches('\n'));
        out.push('\n');
    };
    for group in group_diff_ops(ops, usize::MAX / 2) {
        let (first, last) = (group.first().unwrap(), group.last().unwrap());
        let (old_range, new_range) =
            (first.old_range().start..last.old_range().end, first.new_range().start..last.new_range().end);
        let start = |range: &std::ops::Range<usize>| if range.is_empty() { range.start } else { range.start + 1 };
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            start(&old_range),
            old_range.len(),
            start(&new_range),
            new_range.len()
        ));
        for op in group {
            match op {
                DiffOp::Equal { new_index, len, .. } => {
                    (new_index..new_index + len).for_each(|i| line(&mut out, ' ', b[i]))
                }
                DiffOp::Delete { old_index, old_len, .. } => {
                    (old_index..old_index + old_len).for_each(|i| line(&mut out, '-', a[i]))
                }
                DiffOp::Insert { new_index, new_len, .. } => {
                    (new_index..new_index + new_len).for_each(|i| line(&mut out, '+', b[i]))
                }
                DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                    (old_index..old_index + old_len).for_each(|i| line(&mut out, '-', a[i]));
                    (new_index..new_index + new_len).for_each(|i| line(&mut out, '+', b[i]));
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Added,
    Removed,
    Changed,
}

/// A change on the overview lane: where it is in the new text (one-based, `len` lines) and in the old text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub kind: MarkKind,
    pub new_line: usize,
    pub old_line: usize,
    pub len: usize,
    /// Lines of the new text, the height the lane is divided by.
    pub total: usize,
}

/// The changes of the file as marks for the 12 px lane next to the viewer.
pub fn lane_marks(old: &str, new: &str, ignore_whitespace: bool) -> Vec<Mark> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let keys = |lines: &[&str]| lines.iter().map(|l| key(l, ignore_whitespace)).collect::<Vec<_>>();
    let total = b.len().max(1);
    capture_diff_slices(Algorithm::Myers, &keys(&a), &keys(&b))
        .into_iter()
        .filter_map(|op| {
            let (kind, old_index, new_index, len) = match op {
                DiffOp::Equal { .. } => return None,
                DiffOp::Insert { old_index, new_index, new_len } => (MarkKind::Added, old_index, new_index, new_len),
                DiffOp::Delete { old_index, new_index, .. } => (MarkKind::Removed, old_index, new_index, 1),
                DiffOp::Replace { old_index, new_index, new_len, .. } => {
                    (MarkKind::Changed, old_index, new_index, new_len)
                }
            };
            Some(Mark { kind, new_line: new_index + 1, old_line: old_index + 1, len, total })
        })
        .collect()
}

pub struct DiffTab {
    git: Entity<Git>,
    workspace: WeakEntity<Workspace>,
    pub path: PathBuf,
    /// The commit whose change of `path` is shown, with the earlier path of a rename.
    commit: Option<(String, Option<PathBuf>)>,
    rel: String,
    state: Entity<DiffState>,
    mode: DiffMode,
    ignore_whitespace: bool,
    words: bool,
    folded: bool,
    sides: Option<(String, String)>,
    loaded: u64,
    generation: u64,
    loading: bool,
    changed: bool,
    marks: Vec<Mark>,
    /// How often the next / previous change was asked.
    pub jumps: usize,
    error: Option<String>,
    focus: FocusHandle,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl DiffTab {
    pub fn new(git: Entity<Git>, workspace: WeakEntity<Workspace>, path: PathBuf, cx: &mut Context<Self>) -> Self {
        Self::build(git, workspace, path, None, cx)
    }

    pub fn at_commit(
        git: Entity<Git>,
        workspace: WeakEntity<Workspace>,
        path: PathBuf,
        old: Option<PathBuf>,
        id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(git, workspace, path, Some((id, old)), cx)
    }

    fn build(
        git: Entity<Git>,
        workspace: WeakEntity<Workspace>,
        path: PathBuf,
        commit: Option<(String, Option<PathBuf>)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = git.read(cx).mode;
        let rel = git.read(cx).changes.iter().find(|c| c.path.0 == path).map_or_else(
            || path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            |c| c.rel_path.clone(),
        );
        let state = cx.new(|cx| {
            DiffState::new(Vec::new(), cx)
                .with_mode(mode)
                .with_context_lines(Some(CONTEXT))
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });
        let subscriptions = vec![cx.observe(&git, |this, git, cx| {
            if this.commit.is_none() && git.read(cx).revision != this.loaded {
                this.load(cx);
            }
        })];
        let mut tab = Self {
            git,
            workspace,
            path,
            commit,
            rel,
            state,
            mode,
            ignore_whitespace: false,
            words: true,
            folded: true,
            sides: None,
            loaded: u64::MAX,
            generation: 0,
            loading: false,
            changed: false,
            marks: Vec::new(),
            jumps: 0,
            error: None,
            focus: cx.focus_handle(),
            task: None,
            _subscriptions: subscriptions,
        };
        tab.load(cx);
        tab
    }

    pub fn title(&self) -> &str {
        self.path.file_name().and_then(|n| n.to_str()).unwrap_or(&self.rel)
    }

    pub fn state(&self) -> &Entity<DiffState> {
        &self.state
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn ignores_whitespace(&self) -> bool {
        self.ignore_whitespace
    }

    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    /// Scrolls the viewer to what a lane mark stands for.
    pub fn show_mark(&mut self, mark: Mark, cx: &mut Context<Self>) {
        let (side, line) = if mark.kind == MarkKind::Removed {
            (DiffSide::Original, mark.old_line)
        } else {
            (DiffSide::Modified, mark.new_line)
        };
        let position = DiffLinePosition::new(self.rel.clone(), side, line);
        self.state.update(cx, |s, cx| s.scroll_to_line(position, cx));
    }

    pub fn has_changes(&self) -> bool {
        self.changed
    }

    /// Reads both sides again, then diffs.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.loading = true;
        let revision = self.git.read(cx).revision;
        let git = self.git.read(cx);
        let read = match &self.commit {
            Some((id, old)) => git.read_commit_sides(self.path.clone(), old.clone(), id.clone(), cx),
            None => git.read_sides(self.path.clone(), cx),
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.loaded = revision;
                match result {
                    Ok(sides) => {
                        this.error = None;
                        this.sides = Some(sides);
                        this.rebuild(cx);
                    }
                    Err(e) => {
                        this.loading = false;
                        this.error = Some(e.message);
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let Some((old, new)) = self.sides.clone() else { return };
        self.generation += 1;
        let (generation, rel, ignore) = (self.generation, self.rel.clone(), self.ignore_whitespace);
        self.loading = true;
        let work = cx.background_spawn(async move {
            let text = patch(&rel, &old, &new, ignore);
            let files =
                if text.is_empty() { Ok(Vec::new()) } else { DiffFile::parse(&text).map_err(|e| e.to_string()) };
            (files, lane_marks(&old, &new, ignore))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let (files, marks) = work.await;
            this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.loading = false;
                match files {
                    Ok(files) => {
                        this.changed = !files.is_empty();
                        this.marks = marks;
                        this.state.update(cx, |s, cx| s.set_files(files, cx));
                    }
                    Err(e) => this.error = Some(format!("Cannot show the diff: {e}")),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn set_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.state.update(cx, |s, cx| s.set_mode(mode, cx));
        cx.notify();
    }

    pub fn set_ignore_whitespace(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ignore_whitespace = on;
        self.rebuild(cx);
    }

    pub fn set_words(&mut self, on: bool, cx: &mut Context<Self>) {
        self.words = on;
        self.state.update(cx, |s, cx| s.set_inline_unit(on.then_some(DiffInlineUnit::Word), cx));
        cx.notify();
    }

    pub fn set_folded(&mut self, on: bool, cx: &mut Context<Self>) {
        self.folded = on;
        self.state.update(cx, |s, cx| s.set_context_lines(on.then_some(CONTEXT), cx));
        cx.notify();
    }

    pub fn next_change(&mut self, cx: &mut Context<Self>) {
        self.jumps += 1;
        self.state.update(cx, |s, cx| s.next_change(cx));
    }

    pub fn previous_change(&mut self, cx: &mut Context<Self>) {
        self.jumps += 1;
        self.state.update(cx, |s, cx| s.previous_change(cx));
    }

    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        run: fn(&mut Self, bool, &mut Context<Self>),
    ) -> impl IntoElement {
        div().debug_selector(move || id.to_owned()).child(
            Button::new(id)
                .ghost()
                .small()
                .selected(on)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| run(this, !on, cx))),
        )
    }

    fn action(
        &self,
        id: &'static str,
        icon: &'static str,
        tip: &'static str,
        cx: &mut Context<Self>,
        run: fn(&mut Self, &mut Context<Self>),
    ) -> impl IntoElement {
        crate::find::icon_button(id, icon, tip.into(), false, cx)
            .debug_selector(move || id.to_owned())
            .on_click(cx.listener(move |this, _, _, cx| run(this, cx)))
    }

    /// The overview lane: one mark per change, as long as the change is of the file, a click shows it.
    fn lane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *theme::palette(cx);
        let border = p.border;
        div()
            .id("diff-lane")
            .debug_selector(|| "diff-lane".to_owned())
            .relative()
            .flex_none()
            .w(metrics::OVERVIEW_LANE)
            .h_full()
            .border_l_1()
            .border_color(border)
            .children(self.marks.iter().copied().enumerate().map(|(i, m)| {
                let color = match m.kind {
                    MarkKind::Added => p.diff_inserted_stripe,
                    MarkKind::Removed => p.diff_deleted_stripe,
                    MarkKind::Changed => p.diff_modified_stripe,
                };
                let top = (m.new_line - 1) as f32 / m.total as f32;
                div()
                    .id(("diff-lane-mark", i))
                    .debug_selector(move || format!("diff-lane-mark-{i}"))
                    .absolute()
                    .top(relative(top))
                    .left_0()
                    .right_0()
                    .h(relative(m.len as f32 / m.total as f32))
                    .min_h(px(3.))
                    .cursor_pointer()
                    .bg(color)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_mark(m, cx)))
            }))
    }

    fn mode_button(
        &self,
        id: &'static str,
        icon: &'static str,
        tip: &'static str,
        mode: DiffMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        crate::find::icon_button(id, icon, tip.into(), self.mode == mode, cx)
            .debug_selector(move || id.to_owned())
            .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx)))
    }
}

impl Focusable for DiffTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *theme::palette(cx);
        let (path, workspace) = (self.path.clone(), self.workspace.clone());
        let message = self
            .error
            .clone()
            .or_else(|| (!self.loading && !self.changed && self.sides.is_some()).then(|| "No differences".to_owned()));
        div()
            .key_context("DiffTab")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.next_change(cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| this.previous_change(cx)))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(px(30.))
                    .px_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(metrics::FS_SMALL)
                    .child(self.action("diff-previous", "arrow-up", "Previous Difference", cx, Self::previous_change))
                    .child(self.action("diff-next", "arrow-down", "Next Difference", cx, Self::next_change))
                    .child(self.mode_button(
                        "diff-split",
                        "diff-side-by-side",
                        "Side-by-side Viewer",
                        DiffMode::Split,
                        cx,
                    ))
                    .child(self.mode_button("diff-unified", "diff-unified", "Unified Viewer", DiffMode::Unified, cx))
                    .child(self.toggle(
                        "diff-ignore-whitespace",
                        "Ignore whitespace",
                        self.ignore_whitespace,
                        cx,
                        Self::set_ignore_whitespace,
                    ))
                    .child(self.toggle("diff-words", "Highlight words", self.words, cx, Self::set_words))
                    .child(
                        crate::find::icon_button(
                            "diff-fold",
                            "collapse-all",
                            "Collapse Unchanged Fragments".into(),
                            self.folded,
                            cx,
                        )
                        .debug_selector(|| "diff-fold".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.set_folded(!this.folded, cx))),
                    )
                    .child(div().flex_1())
                    .child(div().debug_selector(|| "diff-open-file".to_owned()).child(
                        Button::new("diff-open-file").ghost().small().label("Open file").on_click(
                            move |_, window, cx| {
                                let path = path.clone();
                                workspace.update(cx, |w, cx| w.open_file(path, None, window, cx)).ok();
                            },
                        ),
                    )),
            )
            .child(match message {
                Some(text) => div().p_2().text_color(p.fg_muted).child(text).into_any_element(),
                None => div()
                    .flex_1()
                    .min_h_0()
                    .font_features(theme::code_features(false))
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(Diff::new(&self.state).bg(crate::theme::code_background(cx))),
                    )
                    .child(self.lane(cx))
                    .into_any_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_patch_holds_the_whole_file_and_marks_the_changed_lines() {
        let p = patch("f", "a\nb\nc\n", "a\nB\nc\nd\n", false);
        assert!(p.starts_with("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,4 @@\n a\n-b\n+B\n c\n+d\n"), "{p}");
    }

    #[test]
    fn whitespace_only_changes_vanish_when_ignored() {
        assert!(patch("f", "a  b\n", "a b\n", true).is_empty());
        assert!(!patch("f", "a  b\n", "a b\n", false).is_empty());
        let p = patch("f", "a  b\nc\n", "a b\nc\nd\n", true);
        assert!(p.contains("+d\n") && !p.contains("-a"), "{p}");
    }

    #[test]
    fn the_lane_marks_each_change_where_it_is_in_the_new_text() {
        let m = lane_marks("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n", false);
        assert_eq!(
            m,
            [
                Mark { kind: MarkKind::Changed, new_line: 2, old_line: 2, len: 1, total: 5 },
                Mark { kind: MarkKind::Added, new_line: 5, old_line: 5, len: 1, total: 5 },
            ]
        );
        let gone = lane_marks("a\nb\n", "a\n", false);
        assert_eq!(gone, [Mark { kind: MarkKind::Removed, new_line: 2, old_line: 2, len: 1, total: 1 }]);
        assert!(lane_marks("a  b\n", "a b\n", true).is_empty());
    }

    #[test]
    fn a_new_file_comes_from_nothing() {
        let p = patch("n", "", "x\n", false);
        assert!(p.contains("--- /dev/null\n+++ b/n\n@@ -0,0 +1,1 @@\n+x\n"), "{p}");
    }
}
