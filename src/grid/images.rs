//! What a grid draws besides its rows: images, each in as many places as it
//! is wanted. A terminal draws the images of its programs with the same code.
use super::native;
use nfm_egui::{Mark, Paint, figure::Picture};
use std::sync::{Arc, Weak};

/// The most bytes a grid keeps on the GPU of pictures that are not in its page
/// but were, so that one that is back is there at once, and the most pictures.
/// Each grid may have as much.
const MOST_KEPT: usize = 64 << 20;
const MOST_PICTURES: usize = 256;

/// The pictures that a grid has on the GPU, those shown last first. Their pixels
/// are npicker's to keep: one that it lets go of is let go of here with the
/// next page.
#[derive(Default)]
pub(super) struct Recent(Vec<Weak<Picture>>);

impl Recent {
    /// The ones to keep beside those of `marks`, which are the next page's.
    pub(super) fn beside(&mut self, marks: &[Mark]) -> Vec<Arc<Picture>> {
        let mut shown: Vec<&Arc<Picture>> = Vec::new();
        for picture in pictures(marks) {
            if !shown.contains(&picture) {
                shown.push(picture);
            }
        }
        let mut bytes = 0;
        // One may have been refused since, here or by another grid.
        let others = self.0.iter().filter_map(Weak::upgrade);
        let others = others.filter(|picture| picture.refused().is_none() && !shown.contains(&picture));
        let others = others.take(MOST_PICTURES).take_while(|picture| {
            bytes += picture.rgba().len();
            bytes <= MOST_KEPT
        });
        let others: Vec<_> = others.collect();
        self.0 = shown.into_iter().chain(&others).map(Arc::downgrade).collect();
        others
    }
}

/// The pictures of `marks`.
pub(super) fn pictures(marks: &[Mark]) -> impl Iterator<Item = &Arc<Picture>> {
    marks.iter().filter_map(|mark| match &mark.paint {
        Paint::Picture(picture) => Some(picture),
        Paint::Color(_) => None,
    })
}

/// The images there are, and where they are drawn, in that order.
#[derive(Clone, Copy, Default)]
pub(crate) struct Images<'a> {
    pub(crate) images: &'a [Image<'a>],
    /// Those of one layer are together, and the lowest layer comes first.
    pub(crate) placements: &'a [Placement],
}

#[derive(Clone, Copy)]
pub(crate) struct Image<'a> {
    pub(crate) id: u64,
    /// Another whenever the pixels of `id` are others, and never 0. One that
    /// stays the same is on the GPU already.
    pub(crate) generation: u64,
    /// In pixels.
    pub(crate) size: [u32; 2],
    /// Four bytes a pixel. The colors are not multiplied by the alpha.
    pub(crate) rgba: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placement {
    /// The `id` of an image.
    pub(crate) image: u64,
    /// The cell it starts in, across and down, which can be outside the grid.
    pub(crate) cell: [i32; 2],
    /// Pixels from that cell's top left.
    pub(crate) offset: [u32; 2],
    /// As large as it is drawn, in pixels.
    pub(crate) size: [u32; 2],
    /// The part of the image that is drawn: its place and its size.
    pub(crate) source: [[u32; 2]; 2],
    pub(crate) layer: Layer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub(crate) enum Layer {
    /// Under the backgrounds of the cells that have one.
    UnderCells = 0,
    /// Over the backgrounds and under the text.
    UnderText = 1,
    OverText = 2,
}

impl Images<'_> {
    /// Refuse what a texture of the device, `limit` along a side at the most,
    /// cannot have. The rest is for Ghostty to refuse.
    pub(super) fn check(&self, limit: u32) -> Result<(), String> {
        match self.images.iter().find(|image| image.size.iter().any(|side| *side > limit)) {
            Some(Image { size: [width, height], .. }) => Err(format!("an image of {width} by {height} pixels is over the limit of {limit}")),
            None => Ok(()),
        }
    }
}

fn image(picture: &Picture) -> Image<'_> {
    Image { id: picture.id(), generation: 1, size: picture.size().map(|side| side as u32), rgba: picture.rgba() }
}

/// Call `take` with the images of what a page has besides its cells, for cells
/// of `cell` pixels, and those of `kept`, which are nowhere on it. A picture that
/// was refused is left out.
pub(super) fn with<R>(marks: &[Mark], kept: &[Arc<Picture>], cell: [u32; 2], take: impl FnOnce(&Images) -> R) -> R {
    /// Numbers from here on are colors. Pictures are counted from 1 up.
    const COLORS: u64 = 1 << 63;
    let number = |mark: &Mark| match &mark.paint {
        Paint::Color(color) => COLORS | u64::from(u32::from_le_bytes(color.to_srgba_unmultiplied())),
        Paint::Picture(picture) => picture.id(),
    };
    let mut colors: Vec<(u64, [u8; 4])> = Vec::new();
    let mut images: Vec<Image> = kept.iter().map(|picture| image(picture)).collect();
    let marks = || marks.iter().filter(|mark| !matches!(&mark.paint, Paint::Picture(picture) if picture.refused().is_some()));
    for mark in marks() {
        let id = number(mark);
        match &mark.paint {
            Paint::Color(color) if colors.iter().all(|(other, _)| *other != id) => colors.push((id, color.to_srgba_unmultiplied())),
            Paint::Picture(picture) if images.iter().all(|other| other.id != id) => {
                images.push(image(picture));
            }
            _ => {}
        }
    }
    images.extend(colors.iter().map(|(id, rgba)| Image { id: *id, generation: 1, size: [1, 1], rgba }));
    let cell = cell.map(|side| side.max(1) as i32);
    let placements = marks().map(|mark| Placement {
        image: number(mark),
        cell: [0, 1].map(|i| mark.at[i].div_euclid(cell[i])),
        offset: [0, 1].map(|i| mark.at[i].rem_euclid(cell[i]) as u32),
        size: mark.size,
        source: [[0, 0], match &mark.paint {
            Paint::Color(_) => [1, 1],
            Paint::Picture(picture) => picture.size().map(|side| side as u32),
        }],
        layer: Layer::UnderText,
    });
    let placements: Vec<Placement> = placements.collect();
    take(&Images { images: &images, placements: &placements })
}

impl From<&Image<'_>> for native::Image {
    fn from(image: &Image) -> Self {
        Self {
            id: image.id,
            generation: image.generation,
            rgba: image.rgba.as_ptr(),
            rgba_len: image.rgba.len(),
            width: image.size[0],
            height: image.size[1],
        }
    }
}

impl From<&Placement> for native::Placement {
    fn from(placement: &Placement) -> Self {
        Self {
            image: placement.image,
            cell: placement.cell,
            offset: placement.offset,
            size: placement.size,
            source: placement.source,
            layer: placement.layer as u8,
        }
    }
}
