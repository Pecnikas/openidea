//! View options of the editors: soft wrap, whitespace, editor font size and the inline blame switch.

use crate::theme::metrics;
use crate::workspace::Workspace;
use gpui_kit::{App, Context, Global, Pixels, Window, actions, px};
use ide_core::settings::Settings;
use std::path::Path;

actions!(
    viewopts,
    [
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize,
        ToggleSoftWrap,
        ToggleWhitespaces,
        ToggleInlineBlame
    ]
);

const MIN_ZOOM: i32 = -6;
const MAX_ZOOM: i32 = 36;

#[derive(Default)]
struct Zoom(i32);

impl Global for Zoom {}

/// The zoom after `step` more points; 0 resets.
pub fn stepped(current: i32, step: i32) -> i32 {
    if step == 0 { 0 } else { (current + step).clamp(MIN_ZOOM, MAX_ZOOM) }
}

pub fn code_size(cx: &App) -> Pixels {
    metrics::FS_CODE + px(cx.try_global::<Zoom>().map_or(0, |z| z.0) as f32)
}

/// Rows grow with the font.
pub fn code_line_height(cx: &App) -> Pixels {
    metrics::LH_CODE * (code_size(cx) / metrics::FS_CODE)
}

/// `*` and `?` match, case does not matter, as the web's file patterns do.
fn glob(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|n| glob(rest, &name[n..])),
        Some((c, rest)) => {
            name.split_first().is_some_and(|(n, tail)| (*c == '?' || c.eq_ignore_ascii_case(n)) && glob(rest, tail))
        }
    }
}

/// Whether the file name matches one of the `;` or `,` separated patterns.
pub fn matches_patterns(patterns: &str, name: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    patterns
        .split([';', ','])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .any(|p| glob(&p.chars().collect::<Vec<_>>(), &name))
}

/// Soft wrap of a new editor: `editor.softWrap` and the file patterns, as the web does.
pub fn soft_wrap(settings: &Settings, path: &Path) -> bool {
    let files = &settings.editor.general.soft_wrap_files;
    let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    settings.editor.soft_wrap && matches_patterns(if files.is_empty() { "*" } else { files }, &name)
}

impl Workspace {
    pub fn zoom_editors(&mut self, step: i32, cx: &mut Context<Self>) {
        let now = stepped(cx.try_global::<Zoom>().map_or(0, |z| z.0), step);
        cx.set_global(Zoom(now));
        cx.refresh_windows();
    }

    pub fn toggle_soft_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.active_editor(cx) {
            let state = view.read(cx).state.clone();
            state.update(cx, |s, cx| {
                let on = !s.is_soft_wrap();
                s.set_soft_wrap(on, window, cx)
            });
        }
    }

    pub fn toggle_whitespaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.active_editor(cx) {
            let state = view.read(cx).state.clone();
            state.update(cx, |s, cx| {
                let on = !s.is_showing_whitespaces();
                s.set_show_whitespaces(on, window, cx)
            });
        }
    }

    /// Flips `vcs.git.inlineBlame`; every editor takes it from the settings event.
    pub fn toggle_inline_blame(&mut self, cx: &mut Context<Self>) {
        let on = !ide_host::ops::project::settings_get(&self.backend().host, &self.backend().window).vcs.git.inline_blame;
        self.backend()
            .call(cx, move |host, w| async move {
                use ide_workspace::SettingsScope::Global;
                ide_host::ops::project::settings_set(&host, &w, Global, "vcs.git.inlineBlame".into(), on.to_string())
                    .map(drop)
            })
            .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_patterns_wrap_prose_only() {
        let files = "*.md; *.txt; *.rst; *.adoc";
        assert!(matches_patterns(files, "README.md"));
        assert!(matches_patterns(files, "notes.TXT"));
        assert!(!matches_patterns(files, "main.rs"));
        assert!(!matches_patterns(files, "md"));
        assert!(matches_patterns("a?c.*,x", "abc.rs"));
        assert!(!matches_patterns("", "a.md"));
    }

    #[test]
    fn zoom_is_clamped_and_resets() {
        assert_eq!(stepped(0, 1), 1);
        assert_eq!(stepped(MAX_ZOOM, 1), MAX_ZOOM);
        assert_eq!(stepped(MIN_ZOOM, -1), MIN_ZOOM);
        assert_eq!(stepped(5, 0), 0);
    }

    #[test]
    fn soft_wrap_follows_settings_and_name() {
        let mut s = Settings::default();
        assert!(!soft_wrap(&s, Path::new("/p/a.rs")));
        assert!(soft_wrap(&s, Path::new("/p/a.md")));
        s.editor.soft_wrap = false;
        assert!(!soft_wrap(&s, Path::new("/p/a.md")));
    }
}
