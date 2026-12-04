//! Cover-art cache: downloads on tokio, decodes once, and extracts an
//! average color for the gradient headers (the way Spotify tints pages).

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Context, Hsla, RenderImage, Rgba};

use crate::api::Api;
use crate::rt;

enum Entry {
    Loading,
    /// Image, the render generation and time it was last drawn, and when it
    /// finished loading (to fade it in).
    Ready(Arc<RenderImage>, u64, std::time::Instant, std::time::Instant),
    Failed,
}

pub struct Images {
    api: Api,
    /// Keyed by `"{cap}:{url}"`: one decode per on-screen size bucket.
    entries: HashMap<String, Entry>,
    /// Dominant colour per URL, whatever size it was decoded at.
    colors: HashMap<String, Hsla>,
    inflight: usize,
    /// Bumped once per window render; see `sweep`.
    generation: u64,
    done: usize,
}

impl Images {
    pub fn new(api: Api) -> Self {
        Self { api, entries: HashMap::new(), colors: HashMap::new(), inflight: 0, done: 0, generation: 0 }
    }

    /// Returns the image if loaded; otherwise starts loading and returns None.
    /// The image at `url`, decoded at about twice `size_pt` (Retina) so a
    /// 40 pt track row never holds a 640 px cover in memory. Only the decoded
    /// pixels are kept; the compressed bytes live on disk.
    pub fn get(&mut self, url: &str, size_pt: f32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        self.get_faded(url, size_pt, cx).map(|(img, _)| img)
    }

    /// The image and how long ago it finished loading. While a bigger copy
    /// loads, a smaller one already in memory stands in (as if long loaded),
    /// so a cover never blanks back to its placeholder.
    pub fn get_faded(
        &mut self,
        url: &str,
        size_pt: f32,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<RenderImage>, std::time::Duration)> {
        let cap = size_bucket(size_pt);
        let key = format!("{cap}:{url}");
        let generation = self.generation;
        match self.entries.get_mut(&key) {
            Some(Entry::Ready(img, used, at, loaded)) => {
                *used = generation;
                *at = std::time::Instant::now();
                return Some((img.clone(), loaded.elapsed()));
            }
            Some(Entry::Loading) => return self.stand_in(url),
            Some(Entry::Failed) => return None,
            None => {}
        }
        self.entries.insert(key.clone(), Entry::Loading);
        self.inflight += 1;
        let api = self.api.clone();
        let url_owned = url.to_string();
        let fetch = rt::run(async move {
            let bytes = match disk_read(&url_owned).await {
                Some(b) => {
                    crate::mark("first image from disk cache");
                    b
                }
                None => {
                    let _permit = download_slots().acquire().await?;
                    let b = api.image_bytes(&url_owned).await?;
                    disk_write(&url_owned, &b);
                    b
                }
            };
            // A few decodes at a time: each full-size cover briefly needs a
            // couple of MB, and ninety at once spiked memory past 250 MB.
            let _slot = decode_slots().acquire().await?;
            tokio::task::spawn_blocking(move || decode(&bytes, cap)).await?
        });
        let url_key = url.to_string();
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                let entry = match result {
                    Ok((image, color)) => {
                        this.colors.insert(url_key, color);
                        let now = std::time::Instant::now();
                        Entry::Ready(Arc::new(image), this.generation, now, now)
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
        self.stand_in(url)
    }

    /// Any already-decoded size of `url`.
    fn stand_in(&self, url: &str) -> Option<(Arc<RenderImage>, std::time::Duration)> {
        self.entries.iter().find_map(|(k, e)| match e {
            Entry::Ready(img, ..) if k.split_once(':').is_some_and(|(_, u)| u == url) => {
                Some((img.clone(), std::time::Duration::from_secs(60)))
            }
            _ => None,
        })
    }

    /// Call once per window render. Every few hundred renders, forget images
    /// not drawn for 300 renders *and* a minute (idle time doesn't count, so
    /// a window left alone never reloads its covers) and return them so the
    /// window can free their GPU textures.
    pub fn sweep(&mut self) -> Vec<Arc<RenderImage>> {
        self.generation += 1;
        if self.generation % 200 != 0 {
            return Vec::new();
        }
        let generation = self.generation;
        let mut out = Vec::new();
        self.entries.retain(|_, e| match e {
            Entry::Ready(img, used, at, _)
                if generation - *used > 300 && at.elapsed() > std::time::Duration::from_secs(60) =>
            {
                out.push(img.clone());
                false
            }
            _ => true,
        });
        if !out.is_empty() {
            log::debug!("images: freed {} unused, {} kept", out.len(), self.entries.len());
        }
        out
    }

    pub fn color(&self, url: &str) -> Option<Hsla> {
        self.colors.get(url).copied()
    }
}

fn decode_slots() -> &'static tokio::sync::Semaphore {
    static S: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    S.get_or_init(|| tokio::sync::Semaphore::new(2))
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

/// Pixel cap (longest side) for an image shown `size_pt` points wide.
fn size_bucket(size_pt: f32) -> u32 {
    match (size_pt * 2.0).ceil() as u32 {
        0..=128 => 128,
        129..=384 => 384,
        385..=640 => 640,
        _ => 1600,
    }
}

/// Decode, shrink to `cap` px on the longest side, and convert to the BGRA
/// frame gpui uploads; also returns the tint colour for page headers.
fn decode(bytes: &[u8], cap: u32) -> anyhow::Result<(RenderImage, Hsla)> {
    let img = image::load_from_memory(bytes)?;
    let img = if img.width().max(img.height()) > cap { img.resize(cap, cap, image::imageops::FilterType::Triangle) } else { img };
    let color = average_color(&img);
    let mut data = img.into_rgba8();
    for p in data.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    // Drawn in one window and freed via `Window::drop_image` (see `sweep`),
    // so the GPU copy is enough once uploaded.
    Ok((RenderImage::new(smallvec::smallvec![image::Frame::new(data)]).release_after_upload(), color))
}

/// Average color of a downscaled image, pushed toward a saturated, mid-dark
/// tone so white text stays readable on top of it.
fn average_color(img: &image::DynamicImage) -> Hsla {
    let fallback = Hsla { h: 0.0, s: 0.0, l: 0.33, a: 1.0 };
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

