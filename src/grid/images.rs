//! What a grid draws besides its rows: images, each in as many places as it
//! is wanted. A terminal draws the images of its programs with the same code.
use super::native;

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
