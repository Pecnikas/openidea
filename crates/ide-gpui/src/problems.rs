//! The problems tool window; filled in by a later step.

use crate::workspace::Workspace;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

pub struct ProblemsPanel {
    #[allow(dead_code)]
    workspace: WeakEntity<Workspace>,
}

impl ProblemsPanel {
    pub fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self { workspace }
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_3().text_color(cx.theme().muted_foreground).child("Not implemented yet")
    }
}
