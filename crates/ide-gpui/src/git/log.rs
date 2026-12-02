//! The Git tool window at the bottom: branches, the log, and the diff of the shown commit or file.

use super::{Git, RepoState, date};
use crate::workspace::Workspace;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffMode};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::Pos;

pub struct LogPanel {
    git: Entity<Git>,
    workspace: WeakEntity<Workspace>,
    _subscriptions: Vec<Subscription>,
}

impl LogPanel {
    pub fn new(git: Entity<Git>, workspace: WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&git, |_, _, cx| cx.notify())];
        Self { git, workspace, _subscriptions: subscriptions }
    }

    fn diff_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let git = self.git.read(cx);
        let Some(diff) = &git.diff else {
            return div()
                .flex_1()
                .p_2()
                .text_color(cx.theme().muted_foreground)
                .child("Select a file or a commit")
                .into_any_element();
        };
        let mode = git.mode;
        let markers: Vec<_> = diff
            .hunks
            .iter()
            .enumerate()
            .map(|(i, h)| {
                gpui_kit::component::diff::DiffGutterMarker::new(("hunk", i), h.marker.clone())
                    .with_label(i.to_string())
            })
            .collect();
        let stage = self.git.clone();
        let (workspace, base) = (self.workspace.clone(), diff.base.clone());
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .child(div().flex_1().truncate().child(diff.title.clone()))
                    .child(self.mode_button("git-unified", "Unified", DiffMode::Unified, mode == DiffMode::Unified))
                    .child(self.mode_button("git-split", "Side by side", DiffMode::Split, mode == DiffMode::Split)),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Diff::new(&diff.state)
                        .gutter_markers(markers)
                        .render_gutter_marker(move |marker, _, _| {
                            let index: usize = marker.label().parse().unwrap_or(0);
                            let git = stage.clone();
                            Button::new(("stage-hunk", index))
                                .ghost()
                                .small()
                                .label("+")
                                .on_click(move |_, _, cx| git.update(cx, |g, cx| g.stage_hunk(index, cx)))
                        })
                        .on_line_click(move |pos, _, window, cx| {
                            let path = base.join(pos.path().as_ref());
                            let at = Pos { line: pos.line().saturating_sub(1) as u32, col: 0 };
                            workspace.update(cx, |w, cx| w.open_file(path, Some(at), window, cx)).ok();
                        }),
                ),
            )
            .into_any_element()
    }

    fn mode_button(&self, id: &'static str, label: &'static str, mode: DiffMode, on: bool) -> impl IntoElement {
        let git = self.git.clone();
        Button::new(id)
            .ghost()
            .small()
            .selected(on)
            .label(label)
            .on_click(move |_, _, cx| git.update(cx, |g, cx| g.set_mode(mode, cx)))
    }

    fn branches(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let git = self.git.read(cx);
        let rows: Vec<_> = git
            .branches
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let (name, repo, current) = (b.name.clone(), self.git.clone(), b.current);
                div()
                    .id(("git-branch-row", i))
                    .px_2()
                    .truncate()
                    .when(current, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .when(!current, |d| {
                        d.cursor_pointer().on_click(move |_, _, cx| repo.update(cx, |g, cx| g.checkout(name.clone(), cx)))
                    })
                    .child(b.name.clone())
            })
            .collect();
        div()
            .id("git-branches")
            .w(px(180.))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().border)
            .children(rows)
    }

    fn log(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let git = self.git.read(cx);
        let more = git.log_more;
        let rows: Vec<_> = git
            .log
            .iter()
            .map(|c| {
                let (id, repo) = (c.id.clone(), self.git.clone());
                div()
                    .id(SharedString::from(c.id.clone()))
                    .flex()
                    .flex_row()
                    .gap_2()
                    .px_2()
                    .cursor_pointer()
                    .child(div().flex_1().truncate().child(c.summary.clone()))
                    .child(div().text_color(cx.theme().muted_foreground).child(format!(
                        "{} {}",
                        c.author,
                        date(c.time_ms)
                    )))
                    .on_click(move |_, _, cx| repo.update(cx, |g, cx| g.show_commit(id.clone(), cx)))
            })
            .collect();
        let git = self.git.clone();
        div()
            .id("git-log")
            .w(px(420.))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().border)
            .children(rows)
            .when(more, |d| {
                d.child(
                    Button::new("git-log-more")
                        .ghost()
                        .small()
                        .label("Load more")
                        .on_click(move |_, _, cx| git.update(cx, |g, cx| g.load_log(false, cx))),
                )
            })
    }
}

impl Render for LogPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.git.update(cx, |g, cx| {
            g.sync(cx);
            g.ensure_log(cx);
        });
        let (repo, busy) = {
            let g = self.git.read(cx);
            (g.repo, g.busy.is_some())
        };
        let root = div().size_full().flex().flex_col();
        if repo == RepoState::NotRepo {
            let git = self.git.clone();
            return root
                .p_3()
                .gap_2()
                .child("This project is not a git repository.")
                .child(
                    div().child(
                        Button::new("git-init")
                            .primary()
                            .small()
                            .label("Initialize repository")
                            .disabled(busy)
                            .on_click(move |_, _, cx| git.update(cx, |g, cx| g.init_repository(cx))),
                    ),
                )
                .into_any_element();
        }
        let git = self.git.clone();
        let fetch = Button::new("git-fetch").ghost().small().label("Fetch").disabled(busy).on_click(move |_, _, cx| git.update(cx, Git::fetch));
        let dialog = |id: &'static str, label: &'static str, push: bool| {
            let workspace = self.workspace.clone();
            Button::new(id).ghost().small().label(label).disabled(busy).on_click(move |_, window, cx| {
                workspace
                    .update(cx, |w, cx| {
                        w.sync_dialog().update(cx, |d, cx| if push { d.open_push(window, cx) } else { d.open_update(window, cx) })
                    })
                    .ok();
            })
        };
        root.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(div().flex_1())
                .child(fetch)
                .child(dialog("git-pull", "Update", false))
                .child(dialog("git-push", "Push", true)),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_row()
                .child(self.branches(cx))
                .child(self.log(cx))
                .child(self.diff_view(cx)),
        )
        .into_any_element()
    }
}
