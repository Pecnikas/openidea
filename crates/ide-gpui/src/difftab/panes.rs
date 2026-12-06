//! The side-by-side view of a file of the working tree as two editors: the text it is compared with on the left,
//! read-only, and a second view of the file's own document on the right. They scroll together, line marks and a strip
//! between them show the hunks, and the strip stages one hunk.

use super::{DiffTab, Hunk, level};
use crate::editor::{DocView, EditorArea};
use crate::theme::{self, metrics};
use gpui_kit::component::input::{
    Editor, EditorState, GutterDecoration, GutterDecorationCollection, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle,
};
use gpui_kit::*;
use std::ops::Range;
use std::time::Duration;

const DEBOUNCE: Duration = Duration::from_millis(150);
pub(super) const STRIP: f32 = 44.;

pub(super) struct Panes {
    pub left: Entity<EditorState>,
    pub right: Entity<DocView>,
    left_fill: RangeDecorationCollection,
    right_fill: RangeDecorationCollection,
    left_gutter: GutterDecorationCollection,
    _subs: Vec<Subscription>,
}

/// The byte offset every line of `text` starts at, and the end of the text.
fn starts(text: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    v.push(text.len());
    v
}

fn span(starts: &[usize], lines: &Range<usize>) -> Range<usize> {
    let at = |l: usize| starts[l.min(starts.len() - 1)];
    at(lines.start)..at(lines.end)
}

impl DiffTab {
    /// The editors, once they are mounted and the viewer is side by side.
    fn shown(&self) -> Option<&Panes> {
        self.panes.as_ref().filter(|_| self.mode == gpui_kit::component::diff::DiffMode::Split)
    }

    /// The document the right side edits, while the side-by-side editors are shown.
    pub fn doc(&self) -> Option<&Entity<DocView>> {
        self.shown().map(|p| &p.right)
    }

    pub fn hunks(&self) -> &[Hunk] {
        &self.hunks
    }

    /// Whether the right side is the file on disk, so it can be typed into.
    pub fn editable(&self) -> bool {
        self.revs.is_none() && self.history.is_none() && self.staging != super::Staging::Staged && self.path.is_file()
    }

    pub(super) fn stop_editing(&mut self) {
        self.panes = None;
        self.claim = None;
        self.opening = false;
        self.sibling_wait = false;
        self.edit_subs.clear();
        self.debounce = None;
    }

    /// Opens the file's document behind the tabs, then a second view of it for the right pane.
    pub(super) fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let Some(editors) = self.workspace.update(cx, |w, cx| w.open_doc_behind(path, window, cx)).ok() else {
            self.opening = false;
            return;
        };
        self.edit_subs
            .push(cx.observe_in(&editors, window, |this, editors, window, cx| this.attach(editors, window, cx)));
        self.attach(editors, window, cx);
    }

    fn attach(&mut self, editors: Entity<EditorArea>, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.is_some() || self.sibling_wait || self.sides.is_none() {
            return;
        }
        let path = self.path.clone();
        let Some(tab) = editors.read(cx).tabs().iter().find(|t| t.read(cx).path == path).cloned() else { return };
        if self.claim.is_none() {
            self.claim = Some(editors.update(cx, |a, _| a.claim_doc(&tab)));
            self.edit_subs.push(cx.observe_in(&tab, window, move |this, _, window, cx| {
                if let Some(editors) = this.editors.clone() {
                    this.attach(editors, window, cx);
                }
            }));
        }
        self.editors = Some(editors.clone());
        self.sibling_wait = true;
        let Some(claim) = self.claim.clone() else { return };
        let task = editors.update(cx, |a, cx| a.diff_sibling(tab.clone(), &claim, window, cx));
        cx.spawn_in(window, async move |this, cx| {
            let view = task.await;
            this.update_in(cx, |this, window, cx| {
                this.sibling_wait = false;
                if let Some(view) = view {
                    this.mount(view, &tab, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn mount(&mut self, right: Entity<DocView>, tab: &Entity<DocView>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((base, _)) = self.sides.clone() else { return };
        let language = tab.read(cx).language.clone();
        let left = cx.new(|cx| {
            let state = EditorState::new(window, cx)
                .line_number(true)
                .gutter_order(theme::GUTTER_ORDER)
                .searchable(false)
                .language(language)
                .default_value(base);
            state
        });
        left.update(cx, |s, cx| s.set_readonly(true, cx));
        let left_fill = left.update(cx, |s, cx| s.create_range_decorations_collection(Vec::new(), cx));
        let left_gutter = left.update(cx, |s, cx| s.create_gutter_decorations_collection(Vec::new(), cx));
        let right_fill =
            right.read(cx).state.clone().update(cx, |s, cx| s.create_range_decorations_collection(Vec::new(), cx));
        self.seen_edits = right.read(cx).edit_count();
        let subs = vec![
            cx.observe(&left, |this, _, cx| this.scrolled(true, cx)),
            cx.observe(&right, |this, _, cx| this.right_changed(cx)),
        ];
        self.panes = Some(Panes { left, right, left_fill, right_fill, left_gutter, _subs: subs });
        self.last_scroll = (0., 0.);
        self.from_doc(cx);
    }

    fn right_changed(&mut self, cx: &mut Context<Self>) {
        self.scrolled(false, cx);
        let Some(n) = self.panes.as_ref().map(|p| p.right.read(cx).edit_count()) else { return };
        if n != self.seen_edits {
            self.seen_edits = n;
            self.debounce = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DEBOUNCE).await;
                this.update(cx, |this, cx| this.from_doc(cx)).ok();
            }));
        }
        cx.notify();
    }

    /// Diffs the text the document holds now against the other side; a newer edit drops what is still running.
    pub(super) fn from_doc(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.panes.as_ref().map(|p| p.right.read(cx).text(cx)) else { return };
        self.rebuild_with(Some(text), cx);
    }

    /// One pane moved: the other follows to the line that is level with the first line on screen.
    fn scrolled(&mut self, from_left: bool, cx: &mut Context<Self>) {
        let Some(p) = &self.panes else { return };
        let (left, right) = (p.left.clone(), p.right.read(cx).state.clone());
        let (l, r) = (left.read(cx).target_scroll_y_f64(), right.read(cx).target_scroll_y_f64());
        let lh = f64::from(f32::from(metrics::LH_CODE));
        let follow = |y: f64, to_old: bool| {
            let top = (-y / lh).max(0.);
            -(level(&self.hunks, top.floor() as usize, to_old) as f64 + top.fract()) * lh
        };
        if from_left && (l - self.last_scroll.0).abs() > 0.5 {
            let y = follow(l, false);
            self.last_scroll = (l, y);
            right.update(cx, |s, cx| s.set_scroll_y_f64(y, cx));
        } else if !from_left && (r - self.last_scroll.1).abs() > 0.5 {
            let y = follow(r, true);
            self.last_scroll = (y, r);
            left.update(cx, |s, cx| s.set_scroll_y_f64(y, cx));
        }
    }

    /// Puts `line` of the file (0-based) near the top of both panes.
    pub(super) fn scroll_to(&mut self, line: usize, cx: &mut Context<Self>) -> bool {
        let Some(p) = &self.panes else { return false };
        let y = -(line.saturating_sub(3) as f64) * f64::from(f32::from(metrics::LH_CODE));
        p.right.read(cx).state.clone().update(cx, |s, cx| s.set_scroll_y_f64(y, cx));
        true
    }

    /// The next or previous hunk after the first line on screen.
    pub(super) fn jump(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.shown() else { return false };
        let lh = f64::from(f32::from(metrics::LH_CODE));
        let top = (-p.right.read(cx).state.read(cx).target_scroll_y_f64() / lh).max(0.).floor() as usize + 3;
        let found = if forward {
            self.hunks.iter().find(|h| h.new.start > top).or(self.hunks.first())
        } else {
            self.hunks.iter().rev().find(|h| h.new.start + 3 < top).or(self.hunks.last())
        };
        let Some(line) = found.map(|h| h.new.start) else { return true };
        self.scroll_to(line, cx)
    }

    /// Colours the changed lines of both editors and marks them in the gutter of the left one.
    pub(super) fn decorate(&mut self, cx: &mut Context<Self>) {
        let (Some(p), Some((old, new))) = (&self.panes, &self.sides) else { return };
        let pal = *theme::palette(cx);
        let (os, ns) = (starts(old), starts(new));
        let fill = |range: Range<usize>, color: Hsla| {
            RangeDecoration::new(range).with_style(RangeDecorationStyle::Fill).with_color(color.opacity(0.22))
        };
        let color = |h: &Hunk| {
            if h.old.is_empty() {
                pal.gutter_added
            } else if h.new.is_empty() {
                pal.gutter_deleted
            } else {
                pal.gutter_modified
            }
        };
        let hunks = &self.hunks;
        p.left_fill
            .set(hunks.iter().filter(|h| !h.old.is_empty()).map(|h| fill(span(&os, &h.old), color(h))).collect(), cx);
        p.left_gutter.set(
            hunks
                .iter()
                .filter(|h| !h.old.is_empty())
                .map(|h| GutterDecoration::new(span(&os, &h.old)).with_color(color(h)))
                .collect(),
            cx,
        );
        let current = p.right.read(cx).text(cx) == *new;
        p.right_fill.set(
            hunks.iter().filter(|h| current && !h.new.is_empty()).map(|h| fill(span(&ns, &h.new), color(h))).collect(),
            cx,
        );
    }

    /// The editors with the strip between them; `None` while the viewer is not side by side or they are not ready.
    pub(super) fn panes_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if std::mem::take(&mut self.base_stale) {
            let base = self.sides.as_ref().map(|s| s.0.clone())?;
            self.panes.as_ref()?.left.update(cx, |s, cx| s.set_value(base, window, cx));
            self.decorate(cx);
        }
        let p = self.shown()?;
        let pal = *theme::palette(cx);
        let lh = f32::from(metrics::LH_CODE);
        let (ly, ry) = (p.left.read(cx).scroll_y_f64() as f32, p.right.read(cx).state.read(cx).scroll_y_f64() as f32);
        let unstage = self.index_change(cx);
        let me = cx.entity().downgrade();
        let mut bands = Vec::new();
        let mut buttons = Vec::new();
        for (k, h) in self.hunks.iter().enumerate() {
            let (a0, a1) = (h.old.start as f32 * lh + ly, h.old.end as f32 * lh + ly);
            let (c0, c1) = (h.new.start as f32 * lh + ry, h.new.end as f32 * lh + ry);
            let color = if h.old.is_empty() {
                pal.gutter_added
            } else if h.new.is_empty() {
                pal.gutter_deleted
            } else {
                pal.gutter_modified
            };
            bands.push((a0, a1.max(a0 + 1.), c0, c1.max(c0 + 1.), color.opacity(0.35)));
            if let Some(unstage) = unstage {
                let me = me.clone();
                let tip = if unstage { "Unstage Change" } else { "Stage Change" };
                buttons.push(
                    div().absolute().top(px(c0 + (c1 - c0).max(lh) / 2. - 10.)).left(px(STRIP / 2. - 10.)).child(
                        crate::find::icon_button(
                            "diff-stage",
                            if unstage { "minus" } else { "plus" },
                            tip.into(),
                            false,
                            cx,
                        )
                        .debug_selector(move || format!("diff-stage-{k}"))
                        .on_click(move |_, _, cx| {
                            me.update(cx, |t, cx| t.stage_change(k, cx)).ok();
                        }),
                    ),
                );
            }
        }
        let strip = div()
            .relative()
            .flex_none()
            .w(px(STRIP))
            .h_full()
            .overflow_hidden()
            .bg(crate::theme::code_background(cx))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for (a0, a1, c0, c1, color) in bands {
                            let mut path = PathBuilder::fill();
                            path.move_to(point(bounds.left(), bounds.top() + px(a0)));
                            path.line_to(point(bounds.right(), bounds.top() + px(c0)));
                            path.line_to(point(bounds.right(), bounds.top() + px(c1)));
                            path.line_to(point(bounds.left(), bounds.top() + px(a1)));
                            path.close();
                            if let Ok(path) = path.build() {
                                window.paint_path(path, color);
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(buttons);
        let editor = |state: &Entity<EditorState>, cx: &App| {
            Editor::new(state)
                .h(relative(1.))
                .bordered(false)
                .line_height(metrics::LH_CODE)
                .gutter_style(theme::gutter_style(theme::palette(cx)))
        };
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_row()
                .child(
                    div()
                        .debug_selector(|| "diff-left".to_owned())
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(editor(&p.left, cx)),
                )
                .child(strip)
                .child(
                    div()
                        .debug_selector(|| "diff-editor".to_owned())
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(p.right.clone()),
                )
                .into_any_element(),
        )
    }
}
