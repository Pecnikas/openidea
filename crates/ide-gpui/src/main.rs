use gpui_kit::*;
use ide_gpui::backend::{Backend, Dirs, IDENTITY};
use ide_gpui::tree;
use ide_gpui::workspace::{CloseTab, NewWindow, NextTab, OpenFolder, PrevTab, Quit, Save, SaveAll, Workspace};
use std::path::PathBuf;

fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    // A Finder launch has no shell PATH. Both calls change the environment, so they run before any thread starts.
    ide_gpui::signals::restore_defaults();
    let dirs = Dirs::from_env();
    let refresh_shell_path = ide_host::shell_env::inherit_login_shell_path(IDENTITY);
    ide_tools::extend_process_path(&dirs.data);
    if let Some(refresh) = refresh_shell_path {
        refresh();
    }
    let args: Vec<PathBuf> =
        std::env::args_os().skip(1).map(PathBuf::from).map(|p| std::path::absolute(&p).unwrap_or(p)).collect();
    gpui_kit::application().with_assets(ide_gpui::icons::Assets).run(move |cx| {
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
            KeyBinding::new("cmd-shift-n", NewWindow, Some("Workspace")),
            KeyBinding::new("cmd-q", Quit, Some("Workspace")),
            KeyBinding::new("enter", tree::Open, Some("Tree")),
            KeyBinding::new("f2", tree::Rename, Some("Tree")),
            KeyBinding::new("cmd-backspace", tree::Delete, Some("Tree")),
            KeyBinding::new("delete", tree::Delete, Some("Tree")),
            KeyBinding::new("up", tree::Up, Some("Tree")),
            KeyBinding::new("down", tree::Down, Some("Tree")),
        ]);
        ide_gpui::theme::init(cx);
        ide_gpui::lsp::bind_keys(cx);
        let core = Backend::core(cx);
        let ended = ide_gpui::signals::on_terminate(move || {
            futures::executor::block_on(core.shutdown(ide_gpui::backend::SHUTDOWN_LIMIT));
            std::process::exit(143);
        });
        if let Err(e) = ended {
            tracing::warn!("cannot handle SIGTERM: {e}");
        }
        ide_gpui::menus::bind_keys(cx);
        cx.set_menus(ide_gpui::menus::menus());
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                Workspace::shutdown_and_quit(cx);
            }
        })
        .detach();
        ide_gpui::commands::open_arguments(args, cx);
        if let Some(file) = std::env::var_os(ide_gpui::commands::ENV_COMMANDS).map(PathBuf::from) {
            ide_gpui::commands::watch(file, cx);
        }
        cx.activate(true);
    });
}
