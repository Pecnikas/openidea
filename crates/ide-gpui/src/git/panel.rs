//! The views of [`Git`]: the tool window and the branch widget of the title bar.

use super::{Git, GitEvent, RepoState, date};
use crate::workspace::Workspace;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::diff::{Diff, DiffMode};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::Pos;
use ide_vcs::{ChangeKind, FileStatus};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Changes,
    Log,
}

pub struct GitPanel {
    git: Entity<Git>,
    workspace: WeakEntity<Workspace>,
    message: Entity<TextareaState>,
    amend: bool,
    tab: Tab,
    _subscriptions: Vec<Subscription>,
}

impl GitPanel {
    pub fn new(
        git: Entity<Git>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| TextareaState::new(window, cx).placeholder("Commit message"));
        let subscriptions = vec![
            cx.observe(&git, |_, _, cx| cx.notify()),
            cx.subscribe_in(&git, window, |this, _, event: &GitEvent, window, cx| match event {
                GitEvent::Committed => {
                    this.amend = false;
                    this.message.update(cx, |m, cx| m.set_value("", window, cx));
                }
            }),
        ];
        Self { git, workspace, message, amend: false, tab: Tab::Changes, _subscriptions: subscriptions }
    }

    pub fn git(&self) -> &Entity<Git> {
        &self.git
    }

    pub fn message(&self) -> &Entity<TextareaState> {
        &self.message
    }

    pub fn set_amend(&mut self, amend: bool, cx: &mut Context<Self>) {
        self.amend = amend;
        cx.notify();
    }

    pub fn commit(&mut self, cx: &mut Context<Self>) {
        let (text, amend) = (self.message.read(cx).value().to_string(), self.amend);
        self.git.update(cx, |g, cx| g.commit(text, amend, cx));
    }

    fn row(&self, group: &'static str, file: &FileStatus, muted: Hsla) -> impl IntoElement {
        let staged = group == "staged";
        let kind = if staged { file.staged } else { file.unstaged };
        let letter = match kind {
            Some(ChangeKind::Added) => "A",
            Some(ChangeKind::Deleted) => "D",
            Some(ChangeKind::Renamed) => "R",
            Some(ChangeKind::Untracked) => "U",
            Some(ChangeKind::Conflicted) => "C",
            _ => "M",
        };
        let path = file.path.0.clone();
        let id = format!("{group}:{}", file.rel_path);
        let git = self.git.clone();
        let button =
            |label: &'static str| Button::new(SharedString::from(format!("{label}-{id}"))).ghost().small().label(label);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .child(div().w(px(14.)).text_color(muted).child(letter))
            .child(
                div()
                    .id(SharedString::from(id.clone()))
                    .flex_1()
                    .truncate()
                    .cursor_pointer()
                    .child(file.rel_path.clone())
                    .on_click({
                        let (git, path) = (git.clone(), path.clone());
                        move |_, _, cx| git.update(cx, |g, cx| g.show_file(path.clone(), staged, cx))
                    }),
            )
            .when(!staged, |d| {
                d.child(button("Revert").on_click({
                    let (git, path) = (git.clone(), path.clone());
                    move |_, window, cx| git.update(cx, |g, cx| g.confirm_revert(path.clone(), window, cx))
                }))
            })
            .child(if staged { button("Unstage") } else { button("Stage") }.on_click({
                let path = path.clone();
                move |_, _, cx| {
                    git.update(cx, |g, cx| {
                        if staged { g.unstage(vec![path.clone()], cx) } else { g.stage(vec![path.clone()], cx) }
                    })
                }
            }))
    }

    fn group(
        &self,
        group: &'static str,
        title: &'static str,
        files: Vec<FileStatus>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let paths: Vec<PathBuf> = files.iter().map(|f| f.path.0.clone()).collect();
        let git = self.git.clone();
        let staged = group == "staged";
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().child(format!("{title} ({})", files.len())))
                    .child(
                        Button::new(SharedString::from(format!("{group}-all")))
                            .ghost()
                            .small()
                            .label(if staged { "Unstage all" } else { "Stage all" })
                            .on_click(move |_, _, cx| {
                                let paths = paths.clone();
                                git.update(cx, |g, cx| if staged { g.unstage(paths, cx) } else { g.stage(paths, cx) })
                            }),
                    ),
            )
            .children(files.iter().map(|f| self.row(group, f, muted)))
    }

    fn changes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let git = self.git.read(cx);
        let own = |v: Vec<&FileStatus>| v.into_iter().cloned().collect::<Vec<_>>();
        let (staged, unstaged, untracked) = (own(git.staged()), own(git.unstaged()), own(git.untracked()));
        let clean = staged.is_empty() && unstaged.is_empty() && untracked.is_empty();
        div()
            .id("git-changes")
            .w(px(300.))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().border)
            .children((!staged.is_empty()).then(|| self.group("staged", "Staged", staged, cx)))
            .children((!unstaged.is_empty()).then(|| self.group("unstaged", "Changes", unstaged, cx)))
            .children((!untracked.is_empty()).then(|| self.group("untracked", "Untracked", untracked, cx)))
            .when(clean, |d| d.p_2().text_color(cx.theme().muted_foreground).child("No changes"))
    }

    fn commit_box(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.message.read(cx).value().to_string();
        let git = self.git.read(cx);
        let block = git.commit_block(&text, self.amend);
        let theme = cx.theme();
        div()
            .id("git-commit")
            .w(px(260.))
            .h_full()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_r_1()
            .border_color(theme.border)
            .child(Textarea::new(&self.message).h(px(64.)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        Checkbox::new("git-amend")
                            .label("Amend")
                            .checked(self.amend)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| this.set_amend(*checked, cx))),
                    )
                    .child(
                        Button::new("git-commit-button")
                            .primary()
                            .small()
                            .label("Commit")
                            .disabled(block.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.commit(cx))),
                    ),
            )
            .children(block.map(|reason| div().text_sm().text_color(theme.muted_foreground).child(reason)))
            .children(git.busy.clone().map(|b| div().text_sm().child(format!("{b} {}", git.progress))))
            .when(!git.output.is_empty(), |d| {
                d.child(
                    div()
                        .id("git-output")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_sm()
                        .text_color(theme.danger)
                        .child(git.output.clone()),
                )
            })
    }

    fn diff_view(&self, window_cx: &mut Context<Self>) -> AnyElement {
        let cx = window_cx;
        let git = self.git.read(cx);
        let Some(diff) = &git.diff else {
            return div()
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

    fn tab_button(&self, id: &'static str, tab: Tab, cx: &mut Context<Self>) -> impl IntoElement {
        let label = if tab == Tab::Changes { "Changes" } else { "Log" };
        Button::new(id).ghost().small().selected(self.tab == tab).label(label).on_click(cx.listener(
            move |this, _, _, cx| {
                this.tab = tab;
                if tab == Tab::Log {
                    this.git.update(cx, |g, cx| g.load_log(true, cx));
                }
                cx.notify();
            },
        ))
    }
}

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.git.update(cx, |g, cx| g.sync(cx));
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
        let remote = |id: &'static str, label: &'static str, run: fn(&mut Git, &mut Context<Git>)| {
            let git = self.git.clone();
            Button::new(id).ghost().small().label(label).disabled(busy).on_click(move |_, _, cx| git.update(cx, run))
        };
        let body = match self.tab {
            Tab::Changes => {
                div().flex_1().min_h_0().flex().flex_row().child(self.changes(cx)).child(self.commit_box(cx))
            }
            Tab::Log => div().flex_1().min_h_0().flex().flex_row().child(self.log(cx)),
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
                .child(self.tab_button("git-tab-changes", Tab::Changes, cx))
                .child(self.tab_button("git-tab-log", Tab::Log, cx))
                .child(div().flex_1())
                .child(remote("git-fetch", "Fetch", Git::fetch))
                .child(remote("git-pull", "Pull", Git::pull))
                .child(remote("git-push", "Push", Git::push)),
        )
        .child(body.child(self.diff_view(cx)))
        .into_any_element()
    }
}

/// The branch button of the title bar with its popup.
pub struct GitBar {
    git: Entity<Git>,
    open: bool,
    focus_pending: bool,
    /// The popup opens above the button (the status bar copy).
    up: bool,
    name: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl GitBar {
    pub fn new(git: Entity<Git>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(git, false, window, cx)
    }

    pub fn new_up(git: Entity<Git>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(git, true, window, cx)
    }

    fn build(git: Entity<Git>, up: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("New branch name"));
        let subscriptions = vec![
            cx.observe(&git, |_, _, cx| cx.notify()),
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.create(window, cx);
                }
            }),
        ];
        Self { git, open: false, focus_pending: false, up, name, _subscriptions: subscriptions }
    }

    pub fn git(&self) -> &Entity<Git> {
        &self.git
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        self.focus_pending = self.open;
        cx.notify();
    }

    pub fn name(&self) -> &Entity<InputState> {
        &self.name
    }

    pub fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.name.read(cx).value().to_string();
        self.name.update(cx, |n, cx| n.set_value("", window, cx));
        self.open = false;
        self.git.update(cx, |g, cx| g.create_branch(text, cx));
        cx.notify();
    }

    pub fn checkout(&mut self, branch: String, cx: &mut Context<Self>) {
        self.open = false;
        self.git.update(cx, |g, cx| g.checkout(branch, cx));
        cx.notify();
    }
}

impl GitBar {
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            cx.notify();
        }
    }
}

impl Render for GitBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.name.update(cx, |n, cx| n.focus(window, cx));
        }
        self.git.update(cx, |g, cx| g.sync(cx));
        let git = self.git.read(cx);
        if git.repo != RepoState::Repo {
            return div().into_any_element();
        }
        let info = git.info.clone().unwrap_or_default();
        let mut label = info.head.clone().unwrap_or_else(|| "detached HEAD".into());
        if info.ahead > 0 {
            label.push_str(&format!(" \u{2191}{}", info.ahead));
        }
        if info.behind > 0 {
            label.push_str(&format!(" \u{2193}{}", info.behind));
        }
        let branches: Vec<_> = git
            .branches
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let name = b.name.clone();
                let icon = if b.current { "current-branch-label" } else { "branch-label" };
                let row = crate::titlebar::popup_row(("branch", i), Some(icon), b.name.clone(), None, cx);
                if b.current {
                    row.cursor_default().font_weight(FontWeight::SEMIBOLD)
                } else {
                    row.on_click(cx.listener(move |this, _, _, cx| this.checkout(name.clone(), cx)))
                }
            })
            .collect();
        let (local, remote): (Vec<_>, Vec<_>) =
            branches.into_iter().zip(git.branches.iter()).partition(|(_, b)| !b.remote);
        let p = *crate::theme::palette(cx);
        let section = |title: &'static str| div().px_2().pt_1().text_size(crate::theme::metrics::FS_SMALL).text_color(p.fg_muted).child(title);
        div()
            .relative()
            .child(
                div()
                    .id("git-branch")
                    .h(crate::theme::metrics::TOOLBAR_WIDGET)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(crate::theme::metrics::TAB_RADIUS)
                    .cursor_pointer()
                    .when(self.open, |d| d.bg(p.toolbar_hover))
                    .hover(|d| d.bg(p.toolbar_hover))
                    .child(crate::icons::icon("branch", crate::theme::metrics::ICON, cx))
                    .child(div().child(label))
                    .child(crate::icons::icon_tinted("chevron-down", px(12.), Some(p.fg_muted), cx))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            )
            .when(self.open, |d| {
                d.child(deferred(
                    crate::titlebar::popup_frame("git-branch-popup", self.up, px(260.), cx)
                        .key_context("BranchPopup")
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close(cx)))
                        .on_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, _, cx| this.close(cx)))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_1()
                                .p_1()
                                .child(div().flex_1().child(Input::new(&self.name)))
                                .child(
                                    Button::new("git-branch-create")
                                        .primary()
                                        .small()
                                        .label("Create")
                                        .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                                ),
                        )
                        .child(section("Local"))
                        .children(local.into_iter().map(|(b, _)| b))
                        .child(section("Remote"))
                        .children(remote.into_iter().map(|(b, _)| b)),
                ))
            })
            .into_any_element()
    }
}
