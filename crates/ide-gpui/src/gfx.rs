use gpui_kit::Window;
use std::sync::OnceLock;
use std::time::Duration;

/// The graphics switches, read from the environment once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub drawables: usize,
    pub trim: bool,
    /// How long the caret blinks after the last input; `None` blinks for ever.
    pub caret_idle: Option<Duration>,
}

impl Default for Config {
    fn default() -> Self {
        Self { drawables: 2, trim: true, caret_idle: Some(Duration::from_secs(10)) }
    }
}

impl Config {
    pub fn parse(get: impl Fn(&str) -> Option<String>) -> Self {
        let mut config = Self::default();
        if get("OPENIDEA_GPUI_DRAWABLES").as_deref() == Some("3") {
            config.drawables = 3;
        }
        if get("OPENIDEA_GPUI_TRIM").as_deref() == Some("0") {
            config.trim = false;
        }
        if let Some(secs) = get("OPENIDEA_GPUI_CARET_IDLE").and_then(|v| v.trim().parse::<f64>().ok())
            && secs.is_finite()
            && secs >= 0.0
        {
            config.caret_idle = (secs > 0.0).then(|| Duration::from_secs_f64(secs));
        }
        config
    }
}

pub fn config() -> Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    *CONFIG.get_or_init(|| Config::parse(|name| std::env::var(name).ok()))
}

#[cfg(target_os = "macos")]
mod layer {
    use gpui_kit::Window;
    use objc2::rc::Retained;
    use objc2_app_kit::NSView;
    use objc2_quartz_core::CAMetalLayer;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// The window's Metal layer; `None` on the test platform or when the view's layer is of another kind.
    pub fn of(window: &Window) -> Option<Retained<CAMetalLayer>> {
        let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
            return None;
        };
        // SAFETY: the handle comes from a live window and is used on the main thread, inside the turn that has `window`.
        let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        view.layer()?.downcast::<CAMetalLayer>().ok()
    }

    pub fn set_drawables(window: &Window, count: usize) {
        if let Some(layer) = of(window) {
            layer.setMaximumDrawableCount(count);
        }
    }
}

#[cfg(target_os = "macos")]
pub use layer::of as layer;

/// Two drawables are enough for a window that is drawn on demand.
pub fn set_drawables(window: &Window) {
    #[cfg(target_os = "macos")]
    layer::set_drawables(window, config().drawables);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_is_parsed() {
        let get = |pairs: &'static [(&str, &str)]| {
            Config::parse(move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string()))
        };
        assert_eq!(get(&[]), Config::default());
        assert_eq!(get(&[("OPENIDEA_GPUI_DRAWABLES", "3")]).drawables, 3);
        assert_eq!(get(&[("OPENIDEA_GPUI_DRAWABLES", "4")]).drawables, 2);
        assert_eq!(get(&[("OPENIDEA_GPUI_DRAWABLES", "1")]).drawables, 2);
        assert!(!get(&[("OPENIDEA_GPUI_TRIM", "0")]).trim);
        assert!(get(&[("OPENIDEA_GPUI_TRIM", "1")]).trim);
        assert_eq!(get(&[("OPENIDEA_GPUI_CARET_IDLE", "0")]).caret_idle, None);
        assert_eq!(get(&[("OPENIDEA_GPUI_CARET_IDLE", "3")]).caret_idle, Some(Duration::from_secs(3)));
        assert_eq!(get(&[("OPENIDEA_GPUI_CARET_IDLE", "x")]).caret_idle, Config::default().caret_idle);
    }
}
