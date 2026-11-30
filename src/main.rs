mod api;
mod app;
mod auth;
mod engine;
mod images;
mod media;
mod menus;
mod persist;
mod rt;
mod theme;
mod ui;

use std::borrow::Cow;

use gpui::{
    App, AppContext, Application, AssetSource, Bounds, SharedString, TitlebarOptions,
    WindowBounds, WindowOptions, point, px, size,
};

struct Assets;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        fn icon_bytes(path: &str) -> Option<&'static [u8]> {
            match path {
                $(concat!("icons/", $name, ".svg") => Some(include_bytes!(concat!("../assets/icons/", $name, ".svg"))),)*
                _ => None,
            }
        }
    };
}

icons!(
    "check", "check_circle", "chevron_left", "chevron_right", "clock", "close", "devices", "dots",
    "equalizer", "heart", "heart_filled", "home", "home_filled", "library", "list", "music",
    "next", "now_playing", "pause", "play", "plus", "prev", "queue", "repeat", "repeat_one",
    "search", "shuffle", "user", "verified", "volume", "volume_low", "volume_mute",
);

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(icon_bytes(path).map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("riff=info,librespot=warn"))
        .init();
    // Start tokio before the UI so backend calls never wait on it.
    rt::runtime();

    Application::new().with_assets(Assets).run(|cx: &mut App| {
        ui::text_input::bind_keys(cx);
        menus::init(cx);
        let bounds = Bounds::centered(None, size(px(1400.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Riff".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.), px(24.))),
                }),
                window_min_size: Some(size(px(960.), px(600.))),
                app_id: Some("io.riff.app".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| app::Root::new(window, cx)),
        )
        .expect("open window");
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
