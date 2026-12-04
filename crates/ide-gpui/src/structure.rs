//! The Structure tool window: the outline of the active file as a tree that follows the caret.

use crate::deco_ui::symbol_icon;
use crate::editor::{DocView, EditorArea};
use crate::icons;
use crate::outline::Outline;
use crate::theme::{self, metrics};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_core::{Pos, SymbolKind, Visibility};
use std::collections::HashSet;
use std::path::PathBuf;

const MAX_ROWS: usize = 3000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub alphabetical: bool,
    pub by_visibility: bool,
    pub show_fields: bool,
    pub show_non_public: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { alphabetical: false, by_visibility: false, show_fields: true, show_non_public: true }
    }
}

fn is_field(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::Field | SymbolKind::Property | SymbolKind::Variable | SymbolKind::Constant | SymbolKind::EnumMember
    )
}

fn visibility_rank(v: Option<Visibility>) -> u8 {
    match v {
        Some(Visibility::Public) => 0,
        Some(Visibility::Protected) => 1,
        Some(Visibility::Package) => 2,
        Some(Visibility::Private) => 3,
        None => 0,
    }
}

pub struct StructurePanel {
    editors: Entity<EditorArea>,
    filter: Entity<InputState>,
    collapsed: HashSet<usize>,
    options: Options,
    path: Option<PathBuf>,
    followed: Option<usize>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

/// Fuzzy name match: the query's letters appear in order, case ignored.
fn matches(name: &str, query: &str) -> bool {
    let mut letters = name.chars().flat_map(char::to_lowercase);
    query.chars().flat_map(char::to_lowercase).all(|q| letters.any(|c| c == q))
}

/// The rows to show, as node indices: with a query the matches and their ancestors, else every node
/// whose ancestors are all expanded.
pub fn visible(outline: &Outline, query: &str, collapsed: &HashSet<usize>, opts: &Options) -> Vec<usize> {
    let query = query.trim();
    let hidden: Vec<bool> = {
        let mut hidden = vec![false; outline.len()];
        for i in 0..outline.len() {
            let node = outline.node(i);
            let own = (!opts.show_fields && is_field(node.kind))
                || (!opts.show_non_public && node.visibility.is_some_and(|v| v != Visibility::Public));
            hidden[i] = own || outline.parent(i).is_some_and(|p| hidden[p]);
        }
        hidden
    };
    let order = ordered(outline, opts);
    let mut keep = vec![query.is_empty(); outline.len()];
    if !query.is_empty() {
        for i in 0..outline.len() {
            if matches(&outline.node(i).name, query) {
                let mut at = Some(i);
                while let Some(n) = at.filter(|&n| !keep[n]) {
                    keep[n] = true;
                    at = outline.parent(n);
                }
            }
        }
    }
    order
        .into_iter()
        .filter(|&i| {
            keep[i] && !hidden[i] && {
                let mut at = outline.parent(i);
                let mut open = true;
                while let Some(p) = at {
                    open &= !query.is_empty() || !collapsed.contains(&p);
                    at = outline.parent(p);
                }
                open
            }
        })
        .collect()
}

/// Node indices in tree order; siblings sorted when an option asks for it.
fn ordered(outline: &Outline, opts: &Options) -> Vec<usize> {
    if !opts.alphabetical && !opts.by_visibility {
        return (0..outline.len()).collect();
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); outline.len() + 1];
    for i in 0..outline.len() {
        children[outline.parent(i).unwrap_or(outline.len())].push(i);
    }
    for list in &mut children {
        list.sort_by_cached_key(|&i| {
            let n = outline.node(i);
            (
                if opts.by_visibility { visibility_rank(n.visibility) } else { 0 },
                if opts.alphabetical { n.name.to_lowercase() } else { String::new() },
            )
        });
    }
    let mut out = Vec::with_capacity(outline.len());
    let mut stack: Vec<usize> = children[outline.len()].iter().rev().copied().collect();
    while let Some(i) = stack.pop() {
        out.push(i);
        stack.extend(children[i].iter().rev());
    }
    out
}

fn depth(outline: &Outline, mut i: usize) -> usize {
    let mut d = 0;
    while let Some(p) = outline.parent(i) {
        d += 1;
        i = p;
    }
    d
}

impl StructurePanel {
    pub fn new(editors: Entity<EditorArea>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let subscriptions = vec![
            cx.observe(&editors, |_, _, cx| cx.notify()),
            cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            editors,
            filter,
            collapsed: HashSet::new(),
            options: Options::default(),
            path: None,
            followed: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn set_options(&mut self, options: Options, cx: &mut Context<Self>) {
        self.options = options;
        cx.notify();
    }

    pub fn filter(&self) -> &Entity<InputState> {
        &self.filter
    }

    /// The names of the rows shown for the active file.
    pub fn rows(&self, cx: &App) -> Vec<String> {
        let Some(view) = self.editors.read(cx).active().cloned() else { return Vec::new() };
        let view = view.read(cx);
        let outline = &view.decor.outline;
        let query = self.filter.read(cx).value().to_string();
        visible(outline, &query, &self.collapsed, &self.options)
            .into_iter()
            .map(|i| outline.node(i).name.clone())
            .collect()
    }

    /// The name of the row the caret is in.
    pub fn followed(&self, cx: &App) -> Option<String> {
        let view = self.editors.read(cx).active().cloned()?;
        let view = view.read(cx);
        let i = self.followed?;
        (i < view.decor.outline.len()).then(|| view.decor.outline.node(i).name.clone())
    }
}

impl StructurePanel {
    fn row(&self, view: &Entity<DocView>, i: usize, current: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let p = *theme::palette(cx);
        let v = view.read(cx);
        let outline = &v.decor.outline;
        let node = outline.node(i).clone();
        let has_children = i + 1 < outline.len() && outline.parent(i + 1) == Some(i);
        let selected = current == Some(i);
        let collapsed = self.collapsed.contains(&i);
        let at = Pos::new(node.at.0, node.at.1);
        let target = view.clone();
        let label = node.name.clone();
        div()
            .id(("structure-row", i))
            .w_full()
            .debug_selector(move || format!("structure-row-{label}"))
            .h(metrics::ROW)
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .pl(px(6. + 16. * depth(outline, i) as f32))
            .pr(px(8.))
            .rounded(metrics::CONTROL_RADIUS)
            .cursor_pointer()
            .when(selected, |d| d.bg(p.selected))
            .when(!selected, |d| d.hover(|d| d.bg(p.hover)))
            .child(div().id(("structure-fold", i)).size(px(14.)).flex_none().when(has_children, |d| {
                d.child(icons::icon_tinted(
                    if collapsed { "chevron-right" } else { "chevron-down" },
                    px(12.),
                    Some(p.fg_muted),
                    cx,
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.collapsed.remove(&i) {
                        this.collapsed.insert(i);
                    }
                    cx.notify();
                    cx.stop_propagation();
                }))
            }))
            .child(icons::icon(symbol_icon(node.kind), metrics::ICON, cx))
            .child(div().truncate().child(node.name.clone()))
            .children(
                node.detail.map(|d| div().truncate().text_color(p.fg_muted).text_size(metrics::FS_SMALL).child(d)),
            )
            .on_click(move |_, window, cx| target.update(cx, |v, cx| v.goto(at, window, cx)))
            .into_any_element()
    }
}

impl Render for StructurePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *theme::palette(cx);
        let active = self.editors.read(cx).active().cloned();
        let path = active.as_ref().map(|v| v.read(cx).path.clone());
        if path != self.path {
            self.path = path;
            self.collapsed.clear();
            self.followed = None;
        }
        let Some(view) = active else {
            return div().p(px(12.)).text_color(p.fg_muted).child("No structure to show").into_any_element();
        };
        let (rows, current, header) = {
            let v = view.read(cx);
            let outline = &v.decor.outline;
            let query = self.filter.read(cx).value().to_string();
            let line = v.cursor(cx).line;
            let current = outline.chain(line).last().copied();
            let rows: Vec<usize> =
                visible(outline, &query, &self.collapsed, &self.options).into_iter().take(MAX_ROWS).collect();
            (rows, current, v.path.file_name().map(|n| n.to_string_lossy().to_string()))
        };
        if self.followed != current {
            if let Some(at) = current.and_then(|c| rows.iter().position(|&r| r == c)) {
                self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
            }
            self.followed = current;
        }
        let o = self.options;
        let toggles: Vec<_> = [
            ("structure-sort", "Sort Alphabetically", o.alphabetical, 0),
            ("structure-vis", "Sort by Visibility", o.by_visibility, 1),
            ("structure-fields", "Show Fields", o.show_fields, 2),
            ("structure-public", "Show Non-Public", o.show_non_public, 3),
        ]
        .into_iter()
        .map(|(id, label, on, which)| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .px(px(6.))
                .h(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .whitespace_nowrap()
                .text_size(metrics::FS_SMALL)
                .rounded(metrics::CONTROL_RADIUS)
                .cursor_pointer()
                .when(on, |d| d.bg(p.selected))
                .hover(|d| d.bg(p.hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mut o = this.options;
                    match which {
                        0 => o.alphabetical = !o.alphabetical,
                        1 => o.by_visibility = !o.by_visibility,
                        2 => o.show_fields = !o.show_fields,
                        _ => o.show_non_public = !o.show_non_public,
                    }
                    this.set_options(o, cx);
                }))
        })
        .collect();
        let count = rows.len();
        let list = uniform_list(
            "structure-list",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.map(|n| this.row(&view, rows[n], current, cx)).collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .px(px(4.));
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_size(metrics::FS_UI)
            .child(
                div()
                    .p(px(6.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .debug_selector(|| "structure-toolbar".to_owned())
                    .child(div().flex_1().min_w(px(100.)).child(Input::new(&self.filter)))
                    .children(toggles),
            )
            .children(header.map(|h| div().px(px(10.)).h(metrics::ROW).flex_none().text_color(p.fg_muted).child(h)))
            .child(list)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use ide_core::{OutlineItem, Range, SymbolKind, Visibility};

    fn item(name: &str, children: Vec<OutlineItem>) -> OutlineItem {
        let at = Pos::new(0, 0);
        OutlineItem {
            name: name.into(),
            kind: SymbolKind::Function,
            detail: None,
            range: Range { start: at, end: at },
            selection_range: Range { start: at, end: at },
            children,
            visibility: None,
            implements: None,
            self_type: None,
        }
    }

    #[test]
    fn collapsing_hides_children_and_a_query_keeps_ancestors() {
        let outline =
            Outline::new(&[item("Outer", vec![item("inner_fn", vec![]), item("other", vec![])]), item("Last", vec![])]);
        assert_eq!(visible(&outline, "", &HashSet::new(), &Options::default()), vec![0, 1, 2, 3]);
        assert_eq!(visible(&outline, "", &HashSet::from([0]), &Options::default()), vec![0, 3]);
        assert_eq!(visible(&outline, "inf", &HashSet::from([0]), &Options::default()), vec![0, 1]);
        assert!(matches("inner_fn", "IF"));
    }

    #[test]
    fn options_sort_the_siblings_and_hide_fields_and_non_public() {
        let mut field = item("zeta", vec![]);
        field.kind = SymbolKind::Field;
        let mut private = item("beta", vec![]);
        private.visibility = Some(Visibility::Private);
        let outline = Outline::new(&[item("Class", vec![field, private, item("alpha", vec![])])]);
        let all = Options::default();
        assert_eq!(visible(&outline, "", &HashSet::new(), &all), vec![0, 1, 2, 3]);
        let sorted = Options { alphabetical: true, ..all };
        let names = |o: &Options| {
            visible(&outline, "", &HashSet::new(), o)
                .into_iter()
                .map(|i| outline.node(i).name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&sorted), ["Class", "alpha", "beta", "zeta"]);
        assert_eq!(names(&Options { by_visibility: true, ..all }), ["Class", "zeta", "alpha", "beta"]);
        assert_eq!(names(&Options { show_fields: false, show_non_public: false, ..all }), ["Class", "alpha"]);
    }
}
