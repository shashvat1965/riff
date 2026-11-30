//! App menu bar ("Riff", "Playback") and the actions / key bindings behind it.
//!
//! Playback actions are handled by global listeners that update the root view,
//! so they work from the menu bar regardless of what has focus. `space` is
//! bound only outside the search box (which is a custom text field) via the
//! `Root && !Search` key context.

use gpui::{
    App, KeyBinding, Menu, MenuItem, PromptLevel, SystemMenuType, WeakEntity, actions,
};

use crate::app::Root;

actions!(
    riff,
    [
        About,
        Quit,
        PlayPause,
        NextTrack,
        PreviousTrack,
        VolumeUp,
        VolumeDown,
        ToggleShuffle,
        CycleRepeat,
    ]
);

/// App-wide setup: menus, key bindings, About/Quit. Call once at startup.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("space", PlayPause, Some("Root && !RiffTextInput")),
        KeyBinding::new("cmd-right", NextTrack, None),
        KeyBinding::new("cmd-left", PreviousTrack, None),
        KeyBinding::new("cmd-up", VolumeUp, None),
        KeyBinding::new("cmd-down", VolumeDown, None),
        KeyBinding::new("cmd-s", ToggleShuffle, None),
        KeyBinding::new("cmd-r", CycleRepeat, None),
    ]);

    cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
    cx.on_action(|_: &About, cx: &mut App| {
        let Some(window) = cx.active_window() else { return };
        let _ = window.update(cx, |_, window, cx| {
            let answer = window.prompt(
                PromptLevel::Info,
                "Riff",
                Some(concat!(
                    "Version ",
                    env!("CARGO_PKG_VERSION"),
                    "\nA native Spotify client for macOS."
                )),
                &["OK"],
                cx,
            );
            cx.spawn(async move |_| {
                let _ = answer.await;
            })
            .detach();
        });
    });

    cx.set_menus(vec![
        Menu {
            name: "Riff".into(),
            items: vec![
                MenuItem::action("About Riff", About),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Quit Riff", Quit),
            ],
        },
        Menu {
            name: "Playback".into(),
            items: vec![
                MenuItem::action("Play/Pause", PlayPause),
                MenuItem::action("Next", NextTrack),
                MenuItem::action("Previous", PreviousTrack),
                MenuItem::separator(),
                MenuItem::action("Volume Up", VolumeUp),
                MenuItem::action("Volume Down", VolumeDown),
                MenuItem::separator(),
                MenuItem::action("Shuffle", ToggleShuffle),
                MenuItem::action("Repeat", CycleRepeat),
            ],
        },
    ]);
}

/// Route the playback actions to the root view. Call from `Root::new`.
pub fn bind_root(root: WeakEntity<Root>, cx: &mut App) {
    macro_rules! on {
        ($action:ty, |$this:ident, $cx:ident| $body:expr) => {{
            let root = root.clone();
            cx.on_action(move |_: &$action, app: &mut App| {
                root.update(app, |$this, $cx| $body).ok();
            });
        }};
    }
    on!(PlayPause, |this, cx| this.toggle_play(cx));
    on!(NextTrack, |this, cx| this.next(false, cx));
    on!(PreviousTrack, |this, cx| this.previous(cx));
    on!(VolumeUp, |this, cx| {
        let v = this.playback.volume + 0.1;
        this.set_volume(v, cx)
    });
    on!(VolumeDown, |this, cx| {
        let v = this.playback.volume - 0.1;
        this.set_volume(v, cx)
    });
    on!(ToggleShuffle, |this, cx| this.toggle_shuffle(cx));
    on!(CycleRepeat, |this, cx| this.cycle_repeat(cx));
}
