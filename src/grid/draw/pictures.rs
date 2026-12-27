//! The pictures among the rows of a page, as they are drawn.
use crate::gpu::cells::{Canvas, Pixels, Quad};
use crate::graphics::Context;
use crate::grid::lines::pictures::Pictures;
use crate::grid::{Album, Image, image_of};
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Have `canvas` draw `pictures` from the next picture on, and no others: those
/// that are in `album`. `cell` is the size of those that it draws.
pub(super) fn place(canvas: &mut Canvas, context: &Context, cell: [u32; 2], pictures: &Pictures, album: &Album) {
    // The sizes are for the cells that the terminal has where it is.
    let scaled = |sides: [u32; 2]| {
        [0, 1].map(|i| match pictures.cell[i] {
            0 => sides[i] as f32,
            theirs => (u64::from(sides[i]) * u64::from(cell[i])).div_ceil(theirs.into()) as u32 as f32,
        })
    };
    // The pixels of each number that a program gave.
    let mut images: Vec<(u32, u64, &Arc<Image>)> = Vec::new();
    let mut quads = Vec::new();
    let mut drawn = Vec::new();
    for placed in &pictures.placed {
        let Some((pixels, image)) = image_of(album, placed).filter(|(_, image)| image.has(placed.source)) else { continue };
        if let Err(error) = context.fits(image.size) {
            if !image.refused.swap(true, Ordering::Relaxed) {
                crate::error_log::error("pane", "A picture cannot be drawn at its size", &error);
            }
            continue;
        }
        let known = images.iter().find(|(number, ..)| *number == placed.image).map(|(_, pixels, _)| *pixels);
        let pixels = known.unwrap_or_else(|| {
            images.push((placed.image, pixels, image));
            pixels
        });
        quads.push(Quad {
            cell: placed.cell.map(|at| at as f32),
            offset: scaled(placed.offset),
            size: scaled(placed.size),
            source: placed.source.map(|sides| sides.map(|side| side as f32)),
        });
        drawn.push((placed.layer, pixels));
    }
    canvas.place(&quads, drawn, |number| {
        let (.., image) = images.iter().find(|(_, pixels, _)| *pixels == number).expect("the pixels of a picture that is drawn");
        Pixels { size: image.size, rgba: &image.rgba }
    });
}
