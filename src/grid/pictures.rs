//! The files that a daemon sends the pictures of programs as.
use super::Image;

/// The most pixels a picture has: as many as a terminal takes.
const LARGEST: u64 = 10_000 * 10_000;

/// Picture `image`, sent as this file: a PNG.
pub(crate) fn unpack(image: u32, file: &[u8]) -> Result<Image, String> {
    let wrong = |error: png::DecodingError| error.to_string();
    let mut reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().map_err(wrong)?;
    // Asked before there is memory for it.
    let (width, height) = reader.info().size();
    if u64::from(width) * u64::from(height) > LARGEST {
        return Err(format!("a picture of {width}x{height}"));
    }
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("a picture too large")?];
    let info = reader.next_frame(&mut pixels).map_err(wrong)?;
    // Of any but eight bits a channel there are more or fewer bytes than it has pixels.
    let rgba = match info.color_type {
        png::ColorType::Rgba => pixels,
        png::ColorType::Rgb => pixels.as_chunks().0.iter().flat_map(|[red, green, blue]| [*red, *green, *blue, 255]).collect(),
        png::ColorType::GrayscaleAlpha => pixels.as_chunks().0.iter().flat_map(|[grey, alpha]| [*grey, *grey, *grey, *alpha]).collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|grey| [*grey, *grey, *grey, 255]).collect(),
        png::ColorType::Indexed => return Err("a picture with a palette".into()),
    };
    Image::new(image, [info.width, info.height], rgba)
}
