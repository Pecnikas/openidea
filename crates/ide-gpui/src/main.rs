use gpui_kit::*;
use ide_gpui::backend::{Backend, Dirs, IDENTITY};
use ide_gpui::tree;
use ide_gpui::workspace::{CloseTab, NextTab, OpenFolder, PrevTab, Quit, Save, SaveAll, Workspace};
use std::path::PathBuf;

fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    // A Finder launch has no shell PATH. Both calls change the environment, so they run before any thread starts.
    let dirs = Dirs::from_env();
    let refresh_shell_path = ide_host::shell_env::inherit_login_shell_path(IDENTITY);
    ide_tools::extend_process_path(&dirs.data);
    if let Some(refresh) = refresh_shell_path {
        refresh();
    }
    let start = std::env::args_os().nth(1).map(PathBuf::from).map(|p| std::path::absolute(&p).unwrap_or(p));
    gpui_kit::application().with_assets(ide_gpui::breakpoints::Assets).run(move |cx| {
        gpui_kit::init(cx);
        if let Err(e) = Backend::init(cx, dirs) {
            eprintln!("cannot start the backend: {e}");
            cx.quit();
            return;
        }
        cx.bind_keys([
            KeyBinding::new("cmd-s", Save, Some("Workspace")),
            KeyBinding::new("cmd-alt-s", SaveAll, Some("Workspace")),
            KeyBinding::new("cmd-w", CloseTab, Some("Workspace")),
            KeyBinding::new("cmd-shift-]", NextTab, Some("Workspace")),
            KeyBinding::new("cmd-shift-[", PrevTab, Some("Workspace")),
            KeyBinding::new("cmd-o", OpenFolder, Some("Workspace")),
            KeyBinding::new("cmd-q", Quit, Some("Workspace")),
            KeyBinding::new("enter", tree::Open, Some("Tree")),
            KeyBinding::new("f2", tree::Rename, Some("Tree")),
            KeyBinding::new("cmd-backspace", tree::Delete, Some("Tree")),
            KeyBinding::new("delete", tree::Delete, Some("Tree")),
            KeyBinding::new("up", tree::Up, Some("Tree")),
            KeyBinding::new("down", tree::Down, Some("Tree")),
        ]);
        ide_gpui::lsp::bind_keys(cx);
        cx.set_menus([
            Menu { name: "OpenIDEA".into(), items: vec![MenuItem::action("Quit", Quit)], disabled: false },
            Menu {
                name: "File".into(),
                items: vec![
                    MenuItem::action("Open Folder\u{2026}", OpenFolder),
                    MenuItem::action("Save", Save),
                    MenuItem::action("Save All", SaveAll),
                    MenuItem::action("Close Tab", CloseTab),
                ],
                disabled: false,
            },
        ]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workspace::new(start, window, cx))
        })
        .expect("open the window");
        cx.activate(true);
    });
}
