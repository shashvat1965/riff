//! Cover-art cache: downloads on tokio, decodes once, and extracts an
//! tint colour for the gradient headers (the way Spotify tints pages).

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
        let (fetch_url, tilt) = split_tilt(url);
        let url_owned = fetch_url.to_string();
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
            tokio::task::spawn_blocking(move || decode(&bytes, cap, tilt)).await?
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
/// Asks for a copy turned by some degrees, with rounded corners and a clear
/// background (the Browse tiles' tilted art): `tilt_url(url, 25.)`. gpui
/// can't rotate an image as it draws, so the pixels are turned once here.
pub fn tilt_url(url: &str, degrees: f32) -> String {
    format!("{url}#tilt={degrees}")
}

fn split_tilt(url: &str) -> (&str, Option<f32>) {
    match url.rsplit_once("#tilt=") {
        Some((base, deg)) => (base, deg.parse().ok()),
        None => (url, None),
    }
}

/// `src` turned clockwise by `deg`, on a transparent canvas just big enough,
/// corners rounded a little first. Bilinear, on premultiplied alpha so the
/// edges don't darken.
fn tilted(src: &image::RgbaImage, deg: f32) -> image::RgbaImage {
    let (w, h) = (src.width() as f32, src.height() as f32);
    let radius = w.min(h) * 0.04;
    let (sin, cos) = deg.to_radians().sin_cos();
    let nw = (w * cos.abs() + h * sin.abs()).ceil() as u32;
    let nh = (w * sin.abs() + h * cos.abs()).ceil() as u32;
    let mut out = image::RgbaImage::new(nw, nh);
    // Premultiplied source pixel, transparent outside and in the corners.
    let px = |x: i64, y: i64| -> [f32; 4] {
        if x < 0 || y < 0 || x >= src.width() as i64 || y >= src.height() as i64 {
            return [0.; 4];
        }
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let cx = fx.clamp(radius, w - radius);
        let cy = fy.clamp(radius, h - radius);
        let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
        let corner = (radius + 0.5 - d).clamp(0., 1.);
        let p = src.get_pixel(x as u32, y as u32).0;
        let a = p[3] as f32 / 255. * corner;
        [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, a]
    };
    let (ox, oy) = (nw as f32 / 2., nh as f32 / 2.);
    for y in 0..nh {
        for x in 0..nw {
            let (dx, dy) = (x as f32 + 0.5 - ox, y as f32 + 0.5 - oy);
            let sx = cos * dx + sin * dy + w / 2. - 0.5;
            let sy = -sin * dx + cos * dy + h / 2. - 0.5;
            let (x0, y0) = (sx.floor(), sy.floor());
            let (tx, ty) = (sx - x0, sy - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let mut acc = [0f32; 4];
            for (xx, yy, wgt) in [
                (x0, y0, (1. - tx) * (1. - ty)),
                (x0 + 1, y0, tx * (1. - ty)),
                (x0, y0 + 1, (1. - tx) * ty),
                (x0 + 1, y0 + 1, tx * ty),
            ] {
                let p = px(xx, yy);
                for i in 0..4 {
                    acc[i] += p[i] * wgt;
                }
            }
            let a = acc[3];
            if a > 0.001 {
                out.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        (acc[0] / a).round().clamp(0., 255.) as u8,
                        (acc[1] / a).round().clamp(0., 255.) as u8,
                        (acc[2] / a).round().clamp(0., 255.) as u8,
                        (a * 255.).round() as u8,
                    ]),
                );
            }
        }
    }
    out
}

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
fn decode(bytes: &[u8], cap: u32, tilt: Option<f32>) -> anyhow::Result<(RenderImage, Hsla)> {
    let img = image::load_from_memory(bytes)?;
    let img = if img.width().max(img.height()) > cap { img.resize(cap, cap, image::imageops::FilterType::Triangle) } else { img };
    let color = average_color(&img);
    let mut data = img.into_rgba8();
    if let Some(deg) = tilt {
        data = tilted(&data, deg);
    }
    for p in data.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    // Drawn in one window and freed via `Window::drop_image` (see `sweep`),
    // so the GPU copy is enough once uploaded.
    Ok((RenderImage::new(smallvec::smallvec![image::Frame::new(data)]).release_after_upload(), color))
}

/// The tint for a cover, from a 32px thumbnail (see `cover_color`).
fn average_color(img: &image::DynamicImage) -> Hsla {
    let small = img.thumbnail(32, 32).to_rgb8();
    let px: Vec<[u8; 3]> = small.pixels().map(|p| p.0).collect();
    cover_color(&px)
}

const HUE_BINS: usize = 24;

/// Spotify's way of tinting a page from its cover: rather than averaging
/// (which turns most covers into grey-green mud), find the hues that cover a
/// fair share of the image, take the most vivid of them, and then normalise
/// it into a band that keeps white text readable. Covers with no real colour
/// (black, white, grey) keep a muted tone of their average.
pub fn cover_color(px: &[[u8; 3]]) -> Hsla {
    let fallback = Hsla { h: 0.0, s: 0.0, l: 0.33, a: 1.0 };
    if px.is_empty() {
        return fallback;
    }
    let hsl: Vec<Hsla> = px
        .iter()
        .map(|p| Rgba { r: p[0] as f32 / 255., g: p[1] as f32 / 255., b: p[2] as f32 / 255., a: 1. }.into())
        .collect();
    let chroma = |p: &[u8; 3]| (p.iter().max().unwrap() - p.iter().min().unwrap()) as f32 / 255.;

    // Hue histogram of the coloured pixels, weighted by how colourful each is.
    let mut count = [0f32; HUE_BINS];
    let mut weight = [0f32; HUE_BINS];
    for (p, c) in px.iter().zip(&hsl) {
        let ch = chroma(p);
        if ch < 0.12 {
            continue;
        }
        let bin = ((c.h * HUE_BINS as f32) as usize).min(HUE_BINS - 1);
        count[bin] += 1.;
        weight[bin] += ch;
    }
    let n = px.len() as f32;
    // Neighbouring bins together, so a hue sitting on a bin edge isn't split.
    let window = |a: &[f32; HUE_BINS], i: usize| a[(i + HUE_BINS - 1) % HUE_BINS] + a[i] + a[(i + 1) % HUE_BINS];
    let best = (0..HUE_BINS)
        .filter(|&i| window(&count, i) / n >= MIN_SHARE)
        // Share times mean chroma, so a big field of colour beats a small
        // vivid accent, and a vivid hue beats an equally big dull one.
        .max_by(|&a, &b| window(&weight, a).total_cmp(&window(&weight, b)));

    let Some(bin) = best else {
        return muted(px);
    };
    let in_window = |h: f32| {
        let b = ((h * HUE_BINS as f32) as usize).min(HUE_BINS - 1);
        let d = (b + HUE_BINS - bin) % HUE_BINS;
        d <= 1 || d == HUE_BINS - 1
    };
    let (mut r, mut g, mut b, mut k) = (0f32, 0f32, 0f32, 0f32);
    for (p, c) in px.iter().zip(&hsl) {
        let ch = chroma(p);
        if ch >= 0.12 && in_window(c.h) {
            r += p[0] as f32 * ch;
            g += p[1] as f32 * ch;
            b += p[2] as f32 * ch;
            k += ch;
        }
    }
    let mut c: Hsla = Rgba { r: r / k / 255., g: g / k / 255., b: b / k / 255., a: 1. }.into();
    // Spotify's tints read more saturated than the cover's own pixels when
    // the hue fills the cover, and quieter when it is only a patch on a
    // mostly grey one. The lightness band keeps white text readable.
    let dominance = ((window(&count, bin) / n - MIN_SHARE) / 0.15).clamp(0.15, 1.);
    c.s = (c.s * 1.3 * dominance).clamp(0.12, 0.9);
    c.l = c.l.clamp(0.30, 0.40);
    c
}

/// A hue has to fill this much of the cover to tint the page.
const MIN_SHARE: f32 = 0.06;

/// For covers without a real colour: their average, kept quiet.
fn muted(px: &[[u8; 3]]) -> Hsla {
    let n = px.len() as f32;
    let sum = px.iter().fold([0f32; 3], |a, p| [a[0] + p[0] as f32, a[1] + p[1] as f32, a[2] + p[2] as f32]);
    let mut c: Hsla = Rgba { r: sum[0] / n / 255., g: sum[1] / n / 255., b: sum[2] / n / 255., a: 1. }.into();
    c.s = c.s.min(0.3);
    c.l = c.l.clamp(0.25, 0.40);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilt_turns_on_a_clear_canvas() {
        let src = image::RgbaImage::from_pixel(100, 100, image::Rgba([200, 10, 10, 255]));
        let out = tilted(&src, 25.);
        assert!(out.width() > 125 && out.width() < 135, "{}", out.width());
        assert_eq!(out.get_pixel(out.width() / 2, out.height() / 2).0, [200, 10, 10, 255]);
        assert_eq!(out.get_pixel(0, 0).0[3], 0);
        assert_eq!(split_tilt(&tilt_url("https://x/y", 25.)), ("https://x/y", Some(25.)));
        assert_eq!(split_tilt("https://x/y"), ("https://x/y", None));
    }

    fn rgb(h: f32, s: f32, l: f32) -> [u8; 3] {
        let c = Rgba::from(Hsla { h: h / 360., s, l, a: 1. });
        [(c.r * 255.).round() as u8, (c.g * 255.).round() as u8, (c.b * 255.).round() as u8]
    }

    fn cover(parts: &[([u8; 3], usize)]) -> Vec<[u8; 3]> {
        parts.iter().flat_map(|&(p, n)| std::iter::repeat_n(p, n)).collect()
    }

    fn hue_deg(c: Hsla) -> f32 {
        c.h * 360.
    }

    #[test]
    fn a_big_field_of_colour_beats_a_small_vivid_accent() {
        // The New Abnormal: mostly muted teal, with orange and yellow bits.
        let px = cover(&[(rgb(188., 0.45, 0.45), 600), (rgb(30., 0.95, 0.5), 150), ([20, 20, 20], 274)]);
        let c = cover_color(&px);
        assert!((hue_deg(c) - 188.).abs() < 6., "{}", hue_deg(c));
    }

    #[test]
    fn a_vivid_hue_beats_an_equally_big_dull_one() {
        let px = cover(&[(rgb(0., 0.9, 0.45), 300), (rgb(120., 0.15, 0.5), 300), ([240, 240, 240], 424)]);
        assert!(hue_deg(cover_color(&px)).min(360. - hue_deg(cover_color(&px))) < 6.);
    }

    #[test]
    fn reds_either_side_of_zero_stay_together() {
        let px = cover(&[(rgb(355., 0.8, 0.45), 200), (rgb(5., 0.8, 0.45), 200), (rgb(220., 0.5, 0.45), 300)]);
        let h = hue_deg(cover_color(&px));
        assert!(h < 8. || h > 352., "{h}");
    }

    #[test]
    fn a_rare_hue_does_not_tint_the_page() {
        // 2% red on a grey cover: below the share threshold, so it stays muted.
        let px = cover(&[(rgb(0., 1., 0.5), 20), ([90, 90, 100], 1004)]);
        let c = cover_color(&px);
        assert!(c.s <= 0.3, "{c:?}");
    }

    #[test]
    fn tints_land_in_the_readable_band() {
        for px in [
            cover(&[(rgb(220., 0.9, 0.08), 1024)]), // near-black navy
            cover(&[(rgb(60., 0.9, 0.85), 1024)]),  // pale yellow
            cover(&[([250, 250, 250], 1024)]),      // white
            cover(&[([0, 0, 0], 1024)]),            // black
        ] {
            let c = cover_color(&px);
            assert!((0.25..=0.40).contains(&c.l) && c.s <= 0.9, "{c:?}");
        }
        assert_eq!(cover_color(&[]).s, 0.);
    }
}
