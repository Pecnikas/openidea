//! Customize Main Toolbar: which title bar widgets show, left, center or right (`workbench/mainToolbar.ts`), saved in `appearance.mainToolbar`.

use ide_core::settings::MainToolbarSettings;

pub const PROJECT: &str = "project";
pub const VCS: &str = "vcs.branch";
pub const BUILD: &str = "build.project";
pub const RUN: &str = "run.widget";
const ACTION: &str = "action:";
pub const SEARCH: &str = "action:navigate.searchEverywhere";

/// The widgets the title bar has, in their default order: id, menu label, whether the default side is the left.
pub const WIDGETS: [(&str, &str, bool); 5] = [
    (PROJECT, "Project Widget", true),
    (VCS, "VCS Widget", true),
    (BUILD, "Build Project", false),
    (RUN, "Run Widget", false),
    (SEARCH, "Search Everywhere", false),
];

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// The saved layout, or the default one; a widget saved nowhere (not even as hidden) goes to its default side's end.
pub fn layout(saved: Option<&MainToolbarSettings>) -> MainToolbarSettings {
    let Some(saved) = saved else {
        return MainToolbarSettings { left: ids(&[PROJECT, VCS]), right: ids(&[BUILD, RUN, SEARCH]), ..Default::default() };
    };
    let mut out = saved.clone();
    for (id, _, left) in WIDGETS {
        let known = [&saved.left, &saved.center, &saved.right, &saved.hidden].iter().any(|l| l.iter().any(|x| x == id));
        if !known && !id.starts_with(ACTION) {
            if left { &mut out.left } else { &mut out.right }.push(id.to_owned());
        }
    }
    out
}

pub fn shown(layout: &MainToolbarSettings, id: &str) -> bool {
    [&layout.left, &layout.center, &layout.right].iter().any(|l| l.iter().any(|x| x == id))
}

/// Shows or hides `id`; an id the title bar does not have changes nothing.
pub fn toggle(saved: Option<&MainToolbarSettings>, id: &str) -> MainToolbarSettings {
    let mut l = layout(saved);
    let Some(&(id, _, left)) = WIDGETS.iter().find(|w| w.0 == id) else { return l };
    if shown(&l, id) {
        for list in [&mut l.left, &mut l.center, &mut l.right] {
            list.retain(|x| x != id);
        }
        if !id.starts_with(ACTION) {
            l.hidden.push(id.to_owned());
        }
    } else {
        l.hidden.retain(|x| x != id);
        if left { &mut l.left } else { &mut l.right }.push(id.to_owned());
    }
    l
}

/// The widget ids to draw in one zone: the ones the title bar has, in the saved order.
pub fn known<'a>(zone: &'a [String]) -> impl Iterator<Item = &'static str> + 'a {
    zone.iter().filter_map(|id| WIDGETS.iter().find(|w| w.0 == id).map(|w| w.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_layout_is_the_title_bar_order() {
        let l = layout(None);
        assert_eq!((l.left, l.center, l.right), (ids(&[PROJECT, VCS]), vec![], ids(&[BUILD, RUN, SEARCH])));
    }

    #[test]
    fn hide_then_show_round_trips_to_the_same_zone() {
        let hidden = toggle(None, RUN);
        assert!(!shown(&hidden, RUN) && hidden.hidden == ids(&[RUN]));
        let back = toggle(Some(&hidden), RUN);
        assert_eq!((back.right, back.hidden), (ids(&[BUILD, SEARCH, RUN]), vec![]));
    }

    #[test]
    fn hidden_actions_leave_no_trace_and_come_back_on_the_right() {
        let off = toggle(None, SEARCH);
        assert!(off.hidden.is_empty() && !shown(&off, SEARCH) && !shown(&layout(Some(&off)), SEARCH));
        assert_eq!(toggle(Some(&off), SEARCH).right, ids(&[BUILD, RUN, SEARCH]));
    }

    #[test]
    fn unknown_ids_are_ignored() {
        assert_eq!(toggle(None, "nope"), layout(None));
        let saved = MainToolbarSettings { left: ids(&["nope", PROJECT]), ..Default::default() };
        assert_eq!(known(&layout(Some(&saved)).left).collect::<Vec<_>>(), [PROJECT, VCS]);
    }

    #[test]
    fn hidden_widgets_are_not_added_back() {
        let saved = MainToolbarSettings { hidden: ids(&[VCS]), ..Default::default() };
        let l = layout(Some(&saved));
        assert!(!shown(&l, VCS) && shown(&l, PROJECT) && shown(&l, RUN) && !shown(&l, SEARCH));
    }
}
