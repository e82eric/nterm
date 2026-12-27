//! The pictures that a grid draws among its rows: those that programs show in a
//! terminal elsewhere, as its daemon sends them. A terminal's own are drawn
//! with the same code of Ghostty's.
use super::{Renderer, lines, native, native_error};
use lines::pictures::{Pictures, Placed};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The most pixels a picture has: as many as a terminal takes.
const LARGEST: u64 = 10_000 * 10_000;

/// A picture's pixels, which are never others.
pub(crate) struct Image {
    /// Its program's number for it.
    image: u32,
    /// In pixels.
    pub(super) size: [u32; 2],
    /// Four bytes a pixel. The colors are not multiplied by the alpha.
    pub(super) rgba: Vec<u8>,
    /// It was said that it cannot be drawn.
    pub(super) refused: AtomicBool,
}

/// The pictures there are, by what `Placed` calls their pixels.
pub(crate) type Album = HashMap<u64, Arc<Image>>;

impl Image {
    /// Picture `image`, sent as this file: a PNG.
    pub(crate) fn unpack(image: u32, file: &[u8]) -> Result<Self, String> {
        let wrong = |error: png::DecodingError| error.to_string();
        let mut reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().map_err(wrong)?;
        // Asked before there is memory for it.
        let (width, height) = reader.info().size();
        if u64::from(width) * u64::from(height) > LARGEST {
            return Err(format!("a picture of {width}x{height}"));
        }
        let mut pixels = vec![0; reader.output_buffer_size().ok_or("a picture too large")?];
        let info = reader.next_frame(&mut pixels).map_err(wrong)?;
        let rgba = match info.color_type {
            png::ColorType::Rgba => pixels,
            png::ColorType::Rgb => pixels.as_chunks().0.iter().flat_map(|[red, green, blue]| [*red, *green, *blue, 255]).collect(),
            png::ColorType::GrayscaleAlpha => pixels.as_chunks().0.iter().flat_map(|[grey, alpha]| [*grey, *grey, *grey, *alpha]).collect(),
            png::ColorType::Grayscale => pixels.iter().flat_map(|grey| [*grey, *grey, *grey, 255]).collect(),
            png::ColorType::Indexed => return Err("a picture with a palette".into()),
        };
        let size = [info.width, info.height];
        if rgba.len() as u64 != 4 * u64::from(size[0]) * u64::from(size[1]) {
            return Err("a picture that is not of eight bits a channel".into());
        }
        Ok(Self { image, size, rgba, refused: AtomicBool::new(false) })
    }

    /// Its program's number for it.
    pub(crate) fn number(&self) -> u32 {
        self.image
    }

    pub(super) fn has(&self, [at, size]: [[u32; 2]; 2]) -> bool {
        [0, 1].iter().all(|i| at[*i].checked_add(size[*i]).is_some_and(|end| end <= self.size[*i]))
    }
}

/// Whether one of `pictures` is drawn with other pixels from `now` than from
/// `before`.
pub(crate) fn completes(now: &Album, before: &Album, pictures: &Pictures) -> bool {
    let drawn = |album, placed| image_of(album, placed).map(|(pixels, _)| pixels);
    pictures.placed.iter().any(|placed| drawn(now, placed).is_some_and(|now| drawn(before, placed) != Some(now)))
}

/// The pixels of a picture. Until those that it has now have come, they are the
/// last there are of it.
pub(crate) fn image_of<'a>(album: &'a Album, placed: &Placed) -> Option<(u64, &'a Arc<Image>)> {
    let now = album.get(&placed.pixels).map(|image| (placed.pixels, image));
    now.or_else(|| {
        let others = album.iter().filter(|(_, image)| image.image == placed.image);
        others.max_by_key(|(pixels, _)| **pixels).map(|(pixels, image)| (*pixels, image))
    })
}

impl Renderer {
    /// Draw `pictures` from the next frame on, and no others: those that are in
    /// `album`.
    pub(super) fn place(&mut self, pictures: &Pictures, album: &Album) -> Result<(), String> {
        let mut images: Vec<native::Image> = Vec::new();
        let mut placements = Vec::new();
        // The sizes are for the cells that the terminal has where it is.
        let scaled = |[x, y]: [u32; 2]| {
            let side = |value: u32, i: usize| match pictures.cell[i] {
                0 => value,
                theirs => (u64::from(value) * u64::from(self.cell[i])).div_ceil(theirs.into()) as u32,
            };
            [side(x, 0), side(y, 1)]
        };
        for placed in &pictures.placed {
            let Some((pixels, image)) = image_of(album, placed).filter(|(_, image)| image.has(placed.source)) else { continue };
            if let Err(error) = self.context.fits(image.size) {
                if !image.refused.swap(true, Ordering::Relaxed) {
                    crate::error_log::error("pane", "A picture is too large to be drawn", &error);
                }
                continue;
            }
            let id = placed.image.into();
            if images.iter().all(|other| other.id != id) {
                images.push(native::Image {
                    id,
                    generation: pixels,
                    rgba: image.rgba.as_ptr(),
                    rgba_len: image.rgba.len(),
                    width: image.size[0],
                    height: image.size[1],
                });
            }
            placements.push(native::Placement {
                image: id,
                cell: placed.cell,
                offset: scaled(placed.offset),
                size: scaled(placed.size),
                source: placed.source,
                layer: placed.layer as u8,
            });
        }
        let taken = unsafe {
            native::ghostty_grid_set_images(self.raw, images.as_ptr(), images.len(), placements.as_ptr(), placements.len())
        };
        if taken { Ok(()) } else { Err(native_error("take the pictures of a grid")) }
    }
}
