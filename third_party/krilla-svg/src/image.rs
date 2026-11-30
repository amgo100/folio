use krilla::geom::{Rect, Size};
use krilla::image::Image;
use krilla::paint::FillRule;
use krilla::surface::Surface;
use usvg::ImageKind;

use crate::util::RectExt;
use crate::{group, ProcessContext};

/// Render an image into a surface.
///
/// Returns `None` if the image could not be rendered.
pub(crate) fn render(
    image: &usvg::Image,
    surface: &mut Surface,
    process_context: &mut ProcessContext,
) -> Option<()> {
    if !image.is_visible() {
        return Some(());
    }

    let size = Size::from_wh(image.size().width(), image.size().height()).unwrap();

    match image.kind() {
        ImageKind::JPEG(d) => {
            let image = Image::from_jpeg(d.clone().into(), false).ok()?;
            surface.draw_image(image, size);
        }
        ImageKind::PNG(d) => {
            let image = Image::from_png(d.clone().into(), false).ok()?;
            surface.draw_image(image, size);
        }
        // Folio: the GIF's first frame at its offset on its screen, as Folio's
        // page images show it, not stretched over the screen (#775).
        ImageKind::GIF(d) => {
            let image = Image::from_custom(gif_canvas(d)?, false).ok()?;
            surface.draw_image(image, size);
        }
        ImageKind::WEBP(d) => {
            let image = Image::from_webp(d.clone().into(), false).ok()?;
            surface.draw_image(image, size);
        }
        ImageKind::SVG(t) => {
            let clip_path =
                Rect::from_xywh(0.0, 0.0, t.size().width(), t.size().height())?.to_clip_path();
            surface.push_clip_path(&clip_path, &FillRule::NonZero);
            group::render(t.root(), surface, process_context);
            surface.pop();
        }
    }

    Some(())
}

// Folio: the most pixels a GIF is decoded with, as Folio decodes GIFs.
const MAX_GIF_PIXELS: u64 = 8_192 * 8_192;

// Folio: a GIF's first frame on a canvas the size of the GIF's screen, for
// krilla: its colours and, unless every pixel is opaque, its alpha, as
// krilla splits a GIF itself. It hashes its size with its pixels, as krilla
// tells images apart by their hashes alone (#775).
#[derive(Clone, Hash)]
struct GifCanvas {
    width: u32,
    height: u32,
    rgb: std::sync::Arc<[u8]>,
    alpha: Option<std::sync::Arc<[u8]>>,
}

impl krilla::image::CustomImage for GifCanvas {
    fn color_channel(&self) -> &[u8] {
        &self.rgb
    }

    fn alpha_channel(&self) -> Option<&[u8]> {
        self.alpha.as_deref()
    }

    fn bits_per_component(&self) -> krilla::image::BitsPerComponent {
        krilla::image::BitsPerComponent::Eight
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn icc_profile(&self) -> Option<&[u8]> {
        None
    }

    fn color_space(&self) -> krilla::image::ImageColorspace {
        krilla::image::ImageColorspace::Rgb
    }
}

// Folio: a GIF's first frame placed at its offset on a transparent canvas
// the size of the GIF's screen, as Folio draws GIFs; `None` when it cannot
// be decoded within `MAX_GIF_PIXELS` (#775).
fn gif_canvas(bytes: &[u8]) -> Option<GifCanvas> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Bytes(std::num::NonZeroU64::new(
        MAX_GIF_PIXELS * 4,
    )?));
    let mut decoder = options.read_info(std::io::Cursor::new(bytes)).ok()?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    if u64::from(width) * u64::from(height) > MAX_GIF_PIXELS || width == 0 || height == 0 {
        return None;
    }
    let frame = decoder.read_next_frame().ok()??;
    let (w, h) = (width as usize, height as usize);
    let mut canvas = vec![0; w * h * 4];
    let (fw, fh) = (usize::from(frame.width), usize::from(frame.height));
    let (left, top) = (usize::from(frame.left), usize::from(frame.top));
    for row in 0..fh {
        let y = top + row;
        if y >= h {
            break;
        }
        for col in 0..fw {
            let x = left + col;
            if x >= w {
                break;
            }
            let from = (row * fw + col) * 4;
            let to = (y * w + x) * 4;
            if let (Some(src), Some(dst)) =
                (frame.buffer.get(from..from + 4), canvas.get_mut(to..to + 4))
            {
                dst.copy_from_slice(src);
            }
        }
    }
    let rgb: Vec<u8> = canvas.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let alpha: Vec<u8> = canvas.chunks_exact(4).map(|p| p[3]).collect();
    let opaque = alpha.iter().all(|&a| a == 255);
    Some(GifCanvas {
        width,
        height,
        rgb: rgb.into(),
        alpha: (!opaque).then(|| alpha.into()),
    })
}
