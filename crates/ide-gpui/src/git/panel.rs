//! The branch widget of the title bar and the status bar.

use super::{Git, RepoState};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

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
