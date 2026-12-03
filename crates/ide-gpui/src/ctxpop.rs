//! A right-click menu drawn inside the window (the kit's native menu cannot be driven by a test or follow the theme):
//! rows with a stable id, separators and submenus that open to the side when the pointer comes over their row and stay until it comes over another one.

use crate::theme::{self, metrics};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub enum Row {
    Item { id: usize, label: String, hint: Option<String>, enabled: bool, active: bool },
    Sub { label: String, rows: Vec<Row> },
    Sep,
}

impl Row {
    pub fn item(id: usize, label: impl Into<String>) -> Self {
        Row::Item { id, label: label.into(), hint: None, enabled: true, active: false }
    }

    pub fn hint(mut self, text: &str) -> Self {
        if let Row::Item { hint, .. } = &mut self {
            *hint = Some(text.to_owned());
        }
        self
    }

    pub fn active(mut self, on: bool) -> Self {
        if let Row::Item { active, .. } = &mut self {
            *active = on;
        }
        self
    }

    pub fn when(mut self, on: bool) -> Self {
        if let Row::Item { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }
}

/// The submenu that is open, as the path of its row; empty for none. One menu is on screen at a time.
#[derive(Default)]
struct OpenSub(String);

impl Global for OpenSub {}

/// The pointer came over a row: what is open now is `path`, so a sibling's submenu closes.
fn over(path: String) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |entered, window, cx| {
        if *entered && cx.try_global::<OpenSub>().is_none_or(|o| o.0 != path) {
            cx.set_global(OpenSub(path.clone()));
            window.refresh();
        }
    }
}

pub type Pick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn rows(prefix: &str, level: &str, list: &[Row], pick: &dyn Fn(usize) -> Pick, cx: &App) -> Vec<AnyElement> {
    let p = theme::palette(cx);
    let opened = cx.try_global::<OpenSub>().map_or("", |o| o.0.as_str());
    list.iter()
        .enumerate()
        .map(|(n, row)| match row {
            Row::Sep => div().h(px(1.)).mx(px(4.)).my(px(4.)).bg(p.border).into_any_element(),
            Row::Item { id, label, hint, enabled, active } => {
                let key = format!("{prefix}-{id}");
                let base = div()
                    .id(SharedString::from(key.clone()))
                    .debug_selector(move || key.clone())
                    .on_hover(over(level.to_owned()))
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(16.))
                    .rounded(metrics::CONTROL_RADIUS)
                    .child(div().flex_1().truncate().child(label.clone()))
                    .children(hint.clone().map(|h| div().text_color(p.fg_muted).text_size(metrics::FS_SMALL).child(h)));
                let base = if *active { base.bg(p.hover) } else { base };
                if *enabled {
                    base.cursor_pointer().hover(|d| d.bg(p.hover)).on_click(pick(*id)).into_any_element()
                } else {
                    base.text_color(p.fg_muted).into_any_element()
                }
            }
            Row::Sub { label, rows: inner } => {
                let group = SharedString::from(format!("{prefix}-sub-{n}"));
                let path = format!("{level}{prefix}-sub-{n}/");
                let open = opened.starts_with(&path);
                div()
                    .id(group.clone())
                    .on_hover(over(path.clone()))
                    .debug_selector({
                        let key = group.to_string();
                        move || key
                    })
                    .relative()
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .rounded(metrics::CONTROL_RADIUS)
                    .when(open, |d| d.bg(p.hover))
                    .hover(|d| d.bg(p.hover))
                    .child(div().flex_1().child(label.clone()))
                    .child(icons_chevron(cx))
                    .when(open, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_full()
                                .top(px(-4.))
                                .child(frame(rows(&format!("{prefix}-{n}"), &path, inner, pick, cx), cx)),
                        )
                    })
                    .into_any_element()
            }
        })
        .collect()
}

fn icons_chevron(cx: &App) -> impl IntoElement {
    div().text_color(theme::palette(cx).fg_muted).child("\u{203A}")
}

pub fn frame(children: Vec<AnyElement>, cx: &App) -> Div {
    let p = theme::palette(cx);
    div()
        .min_w(px(200.))
        .occlude()
        .flex()
        .flex_col()
        .p(px(4.))
        .rounded(metrics::POPUP_RADIUS)
        .border_1()
        .border_color(p.border_popup)
        .bg(p.popup)
        .text_color(p.fg)
        .text_size(metrics::FS_UI)
        .children(children)
}

/// The menu at `at` (window coordinates); `pick(id)` makes the click handler of an item, `close` runs on a click outside.
pub fn menu(
    prefix: &str,
    at: Point<Pixels>,
    list: &[Row],
    pick: impl Fn(usize) -> Pick,
    close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    // A submenu hangs outside the bounds of the menu. Closing on the press would take its item away before the click,
    // so the left button closes on release, in the same event that runs the item.
    let close = std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
        cx.set_global(OpenSub::default());
        close(window, cx)
    });
    let pick = |id| -> Pick {
        let run = pick(id);
        Box::new(move |event, window, cx| {
            cx.set_global(OpenSub::default());
            run(event, window, cx)
        })
    };
    let on_press = close.clone();
    let body = frame(rows(prefix, "", list, &pick, cx), cx)
        .on_mouse_down_out(move |event, window, cx| {
            if event.button != MouseButton::Left {
                on_press(window, cx)
            }
        })
        .on_mouse_up_out(MouseButton::Left, move |_, window, cx| close(window, cx));
    deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(body)).with_priority(2)
}
