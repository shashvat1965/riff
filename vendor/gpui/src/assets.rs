use crate::{DevicePixels, Pixels, Result, SharedString, Size, size};
use smallvec::SmallVec;

use image::{Delay, Frame};
use std::{
    borrow::Cow,
    fmt,
    hash::Hash,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

/// A source of assets for this app to use.
pub trait AssetSource: 'static + Send + Sync {
    /// Load the given asset from the source path.
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>>;

    /// List the assets at the given path.
    fn list(&self, path: &str) -> Result<Vec<SharedString>>;
}

impl AssetSource for () {
    fn load(&self, _path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(None)
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

/// A unique identifier for the image cache
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ImageId(pub usize);

#[derive(PartialEq, Eq, Hash, Clone)]
pub(crate) struct RenderImageParams {
    pub(crate) image_id: ImageId,
    pub(crate) frame_index: usize,
}

/// A cached and processed image, in BGRA format
///
/// Riff patch: the pixels sit behind a lock so an image built with
/// [`RenderImage::release_after_upload`] can drop its CPU copy once the
/// sprite atlas holds it on the GPU (halving cover-art memory).
pub struct RenderImage {
    /// The ID associated with this image
    pub id: ImageId,
    /// The scale factor of this image on render.
    pub(crate) scale_factor: f32,
    data: parking_lot::Mutex<SmallVec<[Frame; 1]>>,
    sizes: SmallVec<[(u32, u32); 1]>,
    delays: SmallVec<[Delay; 1]>,
    release_after_upload: bool,
}

impl PartialEq for RenderImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for RenderImage {}

impl RenderImage {
    /// Create a new image from the given data.
    pub fn new(data: impl Into<SmallVec<[Frame; 1]>>) -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let data: SmallVec<[Frame; 1]> = data.into();
        Self {
            id: ImageId(NEXT_ID.fetch_add(1, SeqCst)),
            scale_factor: 1.0,
            sizes: data.iter().map(|f| f.buffer().dimensions()).collect(),
            delays: data.iter().map(|f| f.delay()).collect(),
            data: parking_lot::Mutex::new(data),
            release_after_upload: false,
        }
    }

    /// Free the pixel data after its first upload to the GPU. Only for images
    /// drawn in a single window that are freed with `Window::drop_image`.
    pub fn release_after_upload(mut self) -> Self {
        self.release_after_upload = self.sizes.len() == 1;
        self
    }

    /// A copy of one frame's bytes; `None` for a bad index or once released.
    pub fn as_bytes(&self, frame_index: usize) -> Option<Vec<u8>> {
        self.data
            .lock()
            .get(frame_index)
            .map(|frame| frame.buffer().as_raw().clone())
            .filter(|b| !b.is_empty())
    }

    /// Bytes for the atlas upload: moved out (no copy) when released after upload.
    pub(crate) fn upload_bytes(&self, frame_index: usize) -> Option<Vec<u8>> {
        if !self.release_after_upload {
            return self.as_bytes(frame_index);
        }
        let mut data = self.data.lock();
        let frame = data.get_mut(frame_index)?;
        let empty = Frame::new(image::RgbaImage::new(0, 0));
        let taken = std::mem::replace(frame, empty).into_buffer().into_raw();
        (!taken.is_empty()).then_some(taken)
    }

    /// Get the size of this image, in pixels.
    pub fn size(&self, frame_index: usize) -> Size<DevicePixels> {
        let (width, height) = self.sizes[frame_index];
        size(width.into(), height.into())
    }

    /// Get the size of this image, in pixels for display, adjusted for the scale factor.
    pub(crate) fn render_size(&self, frame_index: usize) -> Size<Pixels> {
        self.size(frame_index)
            .map(|v| (v.0 as f32 / self.scale_factor).into())
    }

    /// Get the delay of this frame from the previous
    pub fn delay(&self, frame_index: usize) -> Delay {
        self.delays[frame_index]
    }

    /// Get the number of frames for this image.
    pub fn frame_count(&self) -> usize {
        self.sizes.len()
    }
}

impl fmt::Debug for RenderImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageData")
            .field("id", &self.id)
            .field("size", &self.size(0))
            .finish()
    }
}
