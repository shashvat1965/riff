//! UI test scripts: drive the hidden shot-mode window with real input events.
//!
//! `RIFF_SHOT=<dir>/x.png RIFF_SCRIPT=<file>` runs one step per line, then
//! quits. Coordinates are window points (the screenshot is 2x). Steps:
//!
//!   click X Y [count]   move + mouse down/up (count 2 = double click)
//!   rclick X Y          right click
//!   move X Y            hover
//!   drag X1 Y1 X2 Y2    press, move, release
//!   scroll X Y DY       wheel scroll by DY pixels (negative = down)
//!   key KEYSTROKE       e.g. space, escape, cmd-k, enter
//!   type TEXT           text into the focused text field (IME path)
//!   wait MS
//!   shot NAME           screenshot to <dir>/NAME.png
//!   state               log the playback state (control-socket JSON)
//!   route ROUTE         navigate: home | liked | search[:QUERY] | playlist:ID | album:ID | artist:ID
//!   filter LABEL        pick a search chip by its label (Songs, Podcasts & Shows, ...)
//!   # comment

use std::path::PathBuf;
use std::time::Duration;

use gpui::{AsyncWindowContext, EntityInputHandler as _, Focusable as _, Keystroke, MouseButton, WeakEntity, point, px};

use super::Root;

pub fn script_path() -> Option<PathBuf> {
    std::env::var_os("RIFF_SCRIPT").map(PathBuf::from)
}

fn pt(x: &str, y: &str) -> Option<gpui::Point<gpui::Pixels>> {
    Some(point(px(x.parse().ok()?), px(y.parse().ok()?)))
}

use crate::shot::{MouseKind, input_target, send_mouse};

async fn mouse(cx: &mut AsyncWindowContext, kind: MouseKind, p: gpui::Point<gpui::Pixels>, count: i64) {
    let (x, y) = (f32::from(p.x) as f64, f32::from(p.y) as f64);
    // Capture the target inside gpui, deliver outside it (see InputTarget).
    let target = cx.update(|window, _| input_target(window)).ok().and_then(|r| r.ok());
    match target {
        Some(t) => {
            if let Err(e) = send_mouse(t, kind, x, y, count) {
                log::warn!("script: mouse {kind:?}: {e:#}");
            }
        }
        None => log::warn!("script: no input target"),
    }
    // Let the frame that reacts to the event render.
    cx.background_executor().timer(Duration::from_millis(70)).await;
    if std::env::var_os("RIFF_SCRIPT_DEBUG").is_some() {
        let _ = cx.update(|window, _| {
            log::info!("script: {kind:?} at ({x},{y}) -> gpui mouse_position {:?}", window.mouse_position());
        });
    }
}

async fn click(cx: &mut AsyncWindowContext, p: gpui::Point<gpui::Pixels>, button: MouseButton, count: usize) {
    mouse(cx, MouseKind::Move, p, 0).await;
    for n in 1..=count as i64 {
        let (down, up) = if button == MouseButton::Right {
            (MouseKind::RightDown, MouseKind::RightUp)
        } else {
            (MouseKind::LeftDown, MouseKind::LeftUp)
        };
        mouse(cx, down, p, n).await;
        mouse(cx, up, p, n).await;
    }
}

pub async fn run(this: WeakEntity<Root>, cx: &mut AsyncWindowContext, script: PathBuf, out_dir: PathBuf) {
    let text = match std::fs::read_to_string(&script) {
        Ok(t) => t,
        Err(e) => {
            log::error!("script: read {}: {e}", script.display());
            return;
        }
    };
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let a: Vec<&str> = rest.split_whitespace().collect();
        log::info!("script[{}]: {line}", n + 1);
        match cmd {
            "click" | "rclick" if a.len() >= 2 => {
                let Some(p) = pt(a[0], a[1]) else { continue };
                let count = a.get(2).and_then(|c| c.parse().ok()).unwrap_or(1);
                let b = if cmd == "rclick" { MouseButton::Right } else { MouseButton::Left };
                click(cx, p, b, count).await;
            }
            "move" if a.len() >= 2 => {
                let Some(p) = pt(a[0], a[1]) else { continue };
                mouse(cx, MouseKind::Move, p, 0).await;
            }
            "drag" if a.len() >= 4 => {
                let (Some(p1), Some(p2)) = (pt(a[0], a[1]), pt(a[2], a[3])) else { continue };
                mouse(cx, MouseKind::Move, p1, 0).await;
                mouse(cx, MouseKind::LeftDown, p1, 1).await;
                for i in 1..=8 {
                    let f = i as f32 / 8.0;
                    let p = point(p1.x + (p2.x - p1.x) * f, p1.y + (p2.y - p1.y) * f);
                    mouse(cx, MouseKind::LeftDragged, p, 1).await;
                }
                mouse(cx, MouseKind::LeftUp, p2, 1).await;
            }
            "scroll" if a.len() >= 3 => {
                let (Some(p), Ok(dy)) = (pt(a[0], a[1]), a[2].parse::<f32>()) else { continue };
                mouse(cx, MouseKind::Move, p, 0).await;
                let _ = cx.update(|window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                            position: p,
                            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(dy))),
                            modifiers: Default::default(),
                            touch_phase: gpui::TouchPhase::Moved,
                        }),
                        cx,
                    );
                });
                cx.background_executor().timer(Duration::from_millis(120)).await;
            }
            "key" if !a.is_empty() => match Keystroke::parse(a[0]) {
                Ok(ks) => {
                    let _ = cx.update(|window, cx| window.dispatch_keystroke(ks, cx));
                    cx.background_executor().timer(Duration::from_millis(70)).await;
                }
                Err(e) => log::warn!("script: bad keystroke {}: {e:?}", a[0]),
            },
            "type" => {
                let text = rest.to_string();
                let _ = this.update_in(cx, |root, window, cx| {
                    let input = if root.search_focus.is_focused(window) {
                        Some(root.search_ui.input.clone())
                    } else if root.lib.input.focus_handle(cx).is_focused(window) {
                        Some(root.lib.input.clone())
                    } else if root.settings.client_input.focus_handle(cx).is_focused(window) {
                        Some(root.settings.client_input.clone())
                    } else if root.settings.key_input.focus_handle(cx).is_focused(window) {
                        Some(root.settings.key_input.clone())
                    } else {
                        None
                    };
                    match input {
                        Some(i) => i.update(cx, |i, cx| i.replace_text_in_range(None, &text, window, cx)),
                        None => log::warn!("script: `type` with no text field focused"),
                    }
                });
                cx.background_executor().timer(Duration::from_millis(60)).await;
            }
            "filter" if !a.is_empty() => {
                // A search chip by its label: filter Songs, filter Podcasts & Shows.
                let label = rest.to_string();
                let _ = this.update(cx, |root, cx| {
                    match crate::ui::search::SearchFilter::from_label(&label) {
                        Some(f) => root.search_ui.filter = f,
                        None => log::warn!("script: no search chip {label}"),
                    }
                    cx.notify();
                });
            }
            "route" if !a.is_empty() => {
                // Navigate directly: any route key (home, liked, search, episodes, playlist:ID, show:ID, ...)
                let r = a[0].to_string();
                let _ = this.update_in(cx, |root, window, cx| {
                    let target = super::glue::route_from_key(&r);
                    match target {
                        Some(t) => root.navigate(t, window, cx),
                        None => log::warn!("script: bad route {r}"),
                    }
                });
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            // Show a track as current without touching the engine, paused, or
            // playing if the last word is `+playing` (the clock runs, no audio):
            // fake <track id> <artist id> <position ms> <name...> [+playing]
            "fake" if a.len() >= 4 => {
                let (tid, aid, ms) = (a[0].to_string(), a[1].to_string(), a[2].parse::<u64>().unwrap_or(0));
                let playing = a.last() == Some(&"+playing");
                let name = a[3..a.len() - playing as usize].join(" ");
                let _ = this.update(cx, |root, cx| {
                    let t: Option<crate::api::Track> = serde_json::from_value(serde_json::json!({
                        "id": tid, "uri": format!("spotify:track:{tid}"), "name": name, "duration_ms": 240000,
                        "artists": [{"id": aid, "name": ""}],
                    }))
                    .ok();
                    if let Some(t) = t {
                        root.playback.queue = vec![t];
                        root.playback.order = vec![0];
                        root.playback.pos = Some(0);
                        root.playback.set_position(ms, playing);
                    }
                    cx.notify();
                });
            }
            // Open a view the way its player-bar button does: lyrics | mini | full
            "view" if !a.is_empty() => {
                let v = a[0].to_string();
                let _ = this.update_in(cx, |root, window, cx| match v.as_str() {
                    "lyrics" => root.toggle_lyrics(cx),
                    "mini" => root.toggle_mini(window, cx),
                    // Not native full screen: the window is parked off-screen.
                    "full" => {
                        root.fullscreen = !root.fullscreen;
                        cx.notify();
                    }
                    _ => log::warn!("script: bad view {v}"),
                });
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            "wait" => {
                let ms = a.first().and_then(|v| v.parse().ok()).unwrap_or(500);
                cx.background_executor().timer(Duration::from_millis(ms)).await;
            }
            "shot" => {
                let name = a.first().copied().unwrap_or("shot");
                let path = out_dir.join(format!("{name}.png"));
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let _ = cx.update(|window, _| match crate::shot::capture(window, &path) {
                    Ok(()) => log::info!("script: shot {}", path.display()),
                    Err(e) => log::error!("script: shot failed: {e:#}"),
                });
            }
            "state" => {
                let s = this.update(cx, |root, cx| root.handle_control("state", cx)).unwrap_or_default();
                log::info!("script: state {s}");
            }
            _ => log::warn!("script: bad step: {line}"),
        }
    }
    log::info!("script: done");
}
