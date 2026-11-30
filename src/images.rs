//! Cover-art cache: downloads on tokio, decodes once, and extracts an
//! average color for the gradient headers (the way Spotify tints pages).

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Context, Hsla, Image, ImageFormat, Rgba};

use crate::api::Api;
use crate::rt;

enum Entry {
    Loading,
    Ready(Arc<Image>, Hsla),
    Failed,
}

pub struct Images {
    api: Api,
    entries: HashMap<String, Entry>,
    inflight: usize,
    done: usize,
}

impl Images {
    pub fn new(api: Api) -> Self {
        Self { api, entries: HashMap::new(), inflight: 0, done: 0 }
    }

    /// Returns the image if loaded; otherwise starts loading and returns None.
    pub fn get(&mut self, url: &str, cx: &mut Context<Self>) -> Option<Arc<Image>> {
        match self.entries.get(url) {
            Some(Entry::Ready(img, _)) => return Some(img.clone()),
            Some(_) => return None,
            None => {}
        }
        self.entries.insert(url.to_string(), Entry::Loading);
        self.inflight += 1;
        let api = self.api.clone();
        let key = url.to_string();
        let fetch = rt::run(async move {
            let bytes = match disk_read(&key).await {
                Some(b) => {
                    crate::mark("first image from disk cache");
                    b
                }
                None => {
                    // Cap concurrent downloads so cover art doesn't starve API calls.
                    let _permit = download_slots().acquire().await?;
                    let b = api.image_bytes(&key).await?;
                    disk_write(&key, &b);
                    b
                }
            };
            // Color extraction decodes the image: keep it off the UI thread.
            let color = tokio::task::spawn_blocking(move || {
                let c = average_color(&bytes);
                (bytes, c)
            })
            .await?;
            anyhow::Ok((color.0, color.1))
        });
        let key = url.to_string();
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                let entry = match result {
                    Ok((bytes, color)) => {
                        let format = sniff(&bytes);
                        Entry::Ready(Arc::new(Image::from_bytes(format, bytes)), color)
                    }
                    Err(err) => {
                        log::debug!("image {key}: {err:#}");
                        Entry::Failed
                    }
                };
                this.entries.insert(key, entry);
                this.done += 1;
                this.inflight -= 1;
                crate::mark(&format!("image #{} shown", this.done));
                if this.inflight == 0 {
                    crate::mark(&format!("images idle ({} loaded)", this.done));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }

    pub fn color(&self, url: &str) -> Option<Hsla> {
        match self.entries.get(url) {
            Some(Entry::Ready(_, c)) => Some(*c),
            _ => None,
        }
    }
}

fn download_slots() -> &'static tokio::sync::Semaphore {
    static S: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    S.get_or_init(|| tokio::sync::Semaphore::new(8))
}

fn cache_path(url: &str) -> Option<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(url.as_bytes());
    let name: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    Some(dirs::cache_dir()?.join("riff").join("img").join(name))
}

async fn disk_read(url: &str) -> Option<Vec<u8>> {
    if std::env::var_os("RIFF_NO_SNAPSHOT").is_some() {
        return None; // true cold start: ignore the image cache too
    }
    let path = cache_path(url)?;
    tokio::fs::read(path).await.ok().filter(|b| !b.is_empty())
}

fn disk_write(url: &str, bytes: &[u8]) {
    let Some(path) = cache_path(url) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

fn sniff(bytes: &[u8]) -> ImageFormat {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        ImageFormat::Png
    } else if bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else {
        ImageFormat::Jpeg
    }
}

/// Average color of a downscaled image, pushed toward a saturated, mid-dark
/// tone so white text stays readable on top of it.
fn average_color(bytes: &[u8]) -> Hsla {
    let fallback = Hsla { h: 0.0, s: 0.0, l: 0.33, a: 1.0 };
    let Ok(img) = image::load_from_memory(bytes) else { return fallback };
    let small = img.thumbnail(24, 24).to_rgb8();
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for p in small.pixels() {
        r += p[0] as u64;
        g += p[1] as u64;
        b += p[2] as u64;
        n += 1;
    }
    if n == 0 {
        return fallback;
    }
    let rgba = Rgba {
        r: r as f32 / n as f32 / 255.0,
        g: g as f32 / n as f32 / 255.0,
        b: b as f32 / n as f32 / 255.0,
        a: 1.0,
    };
    let mut hsla: Hsla = rgba.into();
    hsla.s = (hsla.s * 1.3).min(0.75);
    hsla.l = hsla.l.clamp(0.22, 0.42);
    hsla
}
