//! The window wears the web version's palettes, switches at run time, and the bundled fonts are known.

mod common;

use common::rig;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{AssetSource as _, TestAppContext};
use ide_gpui::icons::Assets;
use ide_gpui::theme::{self, Palette, Setting};

#[gpui_kit::test]
fn the_kit_reads_the_islands_palettes_and_switches_at_run_time(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    let (frame, island) = (Palette::of(false).frame, Palette::of(false).island);
    rig.cx.read(|cx| {
        assert_eq!(cx.theme().background, frame);
        assert_eq!(theme::palette(cx).island, island);
        assert_eq!(cx.theme().highlight_theme.style.editor_background, Some(island));
        assert!(!theme::is_dark(cx));
    });
    rig.cx.update(|_, cx| theme::set_setting(Setting { theme: "dark".into(), ..Setting::default() }, false, cx));
    let dark = Palette::of(true);
    rig.cx.read(|cx| {
        assert_eq!(cx.theme().background, dark.frame);
        assert_eq!(theme::palette(cx).island, dark.island);
        assert_eq!(cx.theme().highlight_theme.style.editor_background, Some(dark.island));
        assert!(theme::is_dark(cx));
        assert_eq!(cx.theme().font_family.as_ref(), theme::UI_FONT);
        assert_eq!(cx.theme().mono_font_family.as_ref(), theme::CODE_FONT);
    });
}

#[gpui_kit::test]
fn embedded_icons_rasterise_in_colour(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.cx.read(|cx| {
        for path in [
            "ui-icons/expui/fileTypes/rust.svg",
            "ui-icons/expui/fileTypes/rust_dark.svg",
            "ui-icons/expui/toolwindows/project@20x20.svg",
            "ui-icons/openidea/fileTypes/go.svg",
        ] {
            let bytes = Assets.load(path).unwrap().unwrap_or_else(|| panic!("{path} is not embedded"));
            cx.svg_renderer().render_single_frame(&bytes, 2.).unwrap_or_else(|e| panic!("{path}: {e}"));
        }
    });
}
